//! Keeps the promises made to the caller while a thread may be stuck inside Office: the answer
//! arrives in time, and an Office that we started and that hangs is ended.
use bp_types::*;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

pub struct Limits {
    /// Until Office has answered its first calls.
    pub start: Duration,
    /// Until there is a PDF.
    pub total: Duration,
    /// For closing Office once nobody waits for it.
    pub grace: Duration,
}

struct State<P> {
    /// Gone once the caller has its answer.
    caller: Option<oneshot::Sender<Result<()>>>,
    /// The caller gave up; do not start anything new.
    stopped: bool,
    ready: bool,
    finished: bool,
    /// What to end when it hangs.
    process: Option<P>,
}

/// Shared by the caller, the thread that talks to Office, and the one that supervises it.
pub struct Watch<P> {
    state: Mutex<State<P>>,
    changed: Condvar,
}

impl<P> Watch<P> {
    pub fn new(caller: oneshot::Sender<Result<()>>) -> Arc<Self> {
        let state = State { caller: Some(caller), stopped: false, ready: false, finished: false, process: None };
        Arc::new(Self { state: Mutex::new(state), changed: Condvar::new() })
    }

    fn lock(&self) -> MutexGuard<'_, State<P>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn update<T>(&self, change: impl FnOnce(&mut State<P>) -> T) -> T {
        let result = change(&mut self.lock());
        self.changed.notify_all();
        result
    }

    pub fn check(&self) -> Result<()> {
        if self.lock().stopped {
            Err(AppError::cancelled())
        } else {
            Ok(())
        }
    }

    pub fn is_ready(&self) -> bool {
        self.lock().ready
    }

    pub fn set_ready(&self) {
        self.update(|s| s.ready = true);
    }

    pub fn set_process(&self, process: Option<P>) {
        self.update(|s| s.process = process);
    }

    pub fn take_process(&self) -> Option<P> {
        self.update(|s| s.process.take())
    }

    pub fn with_process<T>(&self, look: impl FnOnce(&P) -> T) -> Option<T> {
        self.lock().process.as_ref().map(look)
    }

    /// Runs `publish` and reports success, unless the caller has given up in the meantime.
    pub fn deliver(&self, publish: impl FnOnce() -> Result<()>) -> Result<()> {
        self.update(|s| {
            if s.stopped {
                return Err(AppError::cancelled());
            }
            publish()?;
            s.caller.take().map(|c| c.send(Ok(())));
            Ok(())
        })
    }

    /// Only the first answer counts.
    pub fn fail(&self, error: AppError) {
        self.update(|s| s.caller.take().map(|c| c.send(Err(error))));
    }

    pub fn finish(&self) {
        self.update(|s| s.finished = true);
    }

    /// Dropping the result tells the threads that nobody waits any more. Dropping, because the
    /// caller's future may itself be dropped at any await.
    pub fn stop_on_drop(self: &Arc<Self>) -> StopOnDrop<P> {
        StopOnDrop(self.clone())
    }

    /// Runs next to the working thread until that one is finished or has nothing left to hang on.
    pub fn supervise(&self, limits: &Limits, end: impl FnOnce(P)) {
        let begun = Instant::now();
        let mut state = self.lock();
        while !state.finished && !state.stopped && state.caller.is_some() {
            let limit = if state.ready { limits.total } else { limits.start };
            match limit.checked_sub(begun.elapsed()).filter(|left| !left.is_zero()) {
                Some(left) => state = self.wait(state, left),
                None => {
                    state.stopped = true;
                    let late = AppError::new(ErrorCode::Timeout, format!("Office took longer than {} s", limit.as_secs()));
                    state.caller.take().map(|c| c.send(Err(late)));
                }
            }
        }
        let closing = Instant::now();
        while !state.finished {
            match limits.grace.checked_sub(closing.elapsed()).filter(|left| !left.is_zero()) {
                Some(left) => state = self.wait(state, left),
                None => {
                    let process = state.process.take();
                    drop(state);
                    process.map(end);
                    return;
                }
            }
        }
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State<P>>, left: Duration) -> MutexGuard<'a, State<P>> {
        self.changed.wait_timeout(state, left).unwrap_or_else(PoisonError::into_inner).0
    }
}

pub struct StopOnDrop<P>(Arc<Watch<P>>);

impl<P> Drop for StopOnDrop<P> {
    fn drop(&mut self) {
        self.0.update(|s| s.stopped = true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread::{sleep, spawn};

    const MS: Duration = Duration::from_millis(1);

    fn limits(start: u32, total: u32, grace: u32) -> Limits {
        Limits { start: MS * start, total: MS * total, grace: MS * grace }
    }

    type Running = (Arc<Watch<u32>>, oneshot::Receiver<Result<()>>, std::thread::JoinHandle<Option<u32>>);

    /// The supervising thread returns the process it ended.
    fn watched(limits: Limits) -> Running {
        let (tx, rx) = oneshot::channel();
        let watch = Watch::new(tx);
        let supervised = watch.clone();
        let supervisor = spawn(move || {
            let mut ended = None;
            supervised.supervise(&limits, |p| ended = Some(p));
            ended
        });
        (watch, rx, supervisor)
    }

    #[test]
    fn a_normal_run_ends_nothing() {
        let (watch, rx, supervisor) = watched(limits(2000, 2000, 2000));
        watch.set_process(Some(7));
        watch.set_ready();
        watch.deliver(|| Ok(())).unwrap();
        assert!(rx.blocking_recv().unwrap().is_ok());
        watch.finish();
        assert_eq!(supervisor.join().unwrap(), None);
    }

    #[test]
    fn a_hung_start_is_answered_and_ended() {
        let begun = Instant::now();
        let (watch, rx, supervisor) = watched(limits(60, 5000, 60));
        watch.set_process(Some(7));
        assert_eq!(rx.blocking_recv().unwrap().unwrap_err().code, ErrorCode::Timeout);
        assert_eq!(supervisor.join().unwrap(), Some(7));
        assert!(begun.elapsed() < MS * 2000, "{:?}", begun.elapsed());
        // Whatever Office still manages to produce is not for this caller any more.
        let late = watch.deliver(|| panic!("published after the timeout"));
        assert_eq!(late.unwrap_err().code, ErrorCode::Cancelled);
    }

    #[test]
    fn an_office_that_answers_gets_the_longer_limit() {
        let begun = Instant::now();
        let (watch, rx, supervisor) = watched(limits(50, 400, 20));
        watch.set_ready();
        assert_eq!(rx.blocking_recv().unwrap().unwrap_err().code, ErrorCode::Timeout);
        assert!(begun.elapsed() >= MS * 400);
        assert_eq!(supervisor.join().unwrap(), None);
    }

    #[test]
    fn after_a_cancellation_office_may_still_close_in_peace() {
        let (watch, _rx, supervisor) = watched(limits(5000, 5000, 2000));
        watch.set_process(Some(7));
        drop(watch.stop_on_drop());
        assert_eq!(watch.check().unwrap_err().code, ErrorCode::Cancelled);
        sleep(MS * 50);
        watch.finish();
        assert_eq!(supervisor.join().unwrap(), None);
    }

    #[test]
    fn an_office_that_does_not_close_is_ended() {
        let (watch, rx, supervisor) = watched(limits(5000, 5000, 60));
        watch.set_process(Some(7));
        watch.deliver(|| Ok(())).unwrap();
        assert!(rx.blocking_recv().unwrap().is_ok());
        assert_eq!(supervisor.join().unwrap(), Some(7));
    }

    #[test]
    fn a_failure_after_success_changes_nothing() {
        let (watch, rx, _supervisor) = watched(limits(5000, 5000, 5000));
        watch.deliver(|| Ok(())).unwrap();
        watch.fail(AppError::cancelled());
        watch.finish();
        assert!(rx.blocking_recv().unwrap().is_ok());
    }
}
