use crate::{lock, Event, Inner};
use bp_types::*;
use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

/// After a cancel the protocol code gets this long to leave the machine in a sane state.
const CANCEL_GRACE: Duration = Duration::from_secs(3);

#[derive(Default)]
pub struct Jobs {
    next: AtomicU64,
    active: Mutex<HashMap<String, CancellationToken>>,
}

impl Jobs {
    pub fn cancel(&self, id: &str) {
        if let Some(token) = lock(&self.active).get(id) {
            token.cancel();
        }
    }

    pub fn any_active(&self) -> bool {
        !lock(&self.active).is_empty()
    }
}

pub struct Job {
    pub id: String,
    pub ctx: JobCtx,
    scanned: Arc<Mutex<Vec<ScannedPage>>>,
}

impl Job {
    pub fn scanned(&self, pages: Vec<ScannedPage>) {
        lock(&self.scanned).extend(pages);
    }
}

/// Queue a job that uses the machine. Runs one at a time, in the order they were started.
pub fn spawn<F, Fut>(inner: &Arc<Inner>, kind: JobKind, title: String, work: F) -> String
where
    F: FnOnce(Arc<Inner>, Job) -> Fut + Send + 'static,
    Fut: Future<Output = Result<()>> + Send + 'static,
{
    start(inner, kind, title, true, work)
}

/// A job that does not touch the machine and therefore does not queue.
pub fn spawn_detached<F, Fut>(inner: &Arc<Inner>, kind: JobKind, title: String, work: F) -> String
where
    F: FnOnce(Arc<Inner>, Job) -> Fut + Send + 'static,
    Fut: Future<Output = Result<()>> + Send + 'static,
{
    start(inner, kind, title, false, work)
}

fn start<F, Fut>(inner: &Arc<Inner>, kind: JobKind, title: String, exclusive: bool, work: F) -> String
where
    F: FnOnce(Arc<Inner>, Job) -> Fut + Send + 'static,
    Fut: Future<Output = Result<()>> + Send + 'static,
{
    let id = format!("job-{}", inner.jobs.next.fetch_add(1, Ordering::Relaxed) + 1);
    let (ctx, mut progress) = JobCtx::new();
    let cancel = ctx.cancel.clone();
    lock(&inner.jobs.active).insert(id.clone(), cancel.clone());

    let scanned = Arc::new(Mutex::new(Vec::new()));
    let job = Job { id: id.clone(), ctx, scanned: scanned.clone() };
    let started = Instant::now();
    let mut update = JobUpdate {
        id: id.clone(),
        kind,
        title,
        phase: JobPhase::Queued,
        progress: None,
        page: None,
        pages: None,
        error: None,
        scanned: Vec::new(),
        elapsed_ms: 0,
    };
    inner.emit(Event::Job(update.clone()));
    // The poller may be in the middle of a long pause: from now on it asks every two seconds.
    inner.poll_now.notify_one();

    // Take the place in the queue now: the tasks below may start in any order.
    let mut turn = exclusive.then(|| Box::pin(inner.device.clone().acquire_owned()));
    let mut permit = None;
    if let Some(turn) = &mut turn {
        if let Poll::Ready(p) = turn.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            permit = Some(p);
        }
    }

    let engine = inner.clone();
    inner.rt.spawn(async move {
        // The work runs as its own task so that a panic in it still ends the job properly.
        let worker_engine = engine.clone();
        let worker_cancel = cancel.clone();
        let mut worker = tokio::spawn(async move {
            let _permit = match (permit, turn) {
                (None, Some(turn)) => tokio::select! {
                    permit = turn => Some(permit),
                    _ = worker_cancel.cancelled() => return Err(AppError::cancelled()),
                },
                (permit, _) => permit,
            };
            work(worker_engine.clone(), job).await
        });

        let give_up = async {
            cancel.cancelled().await;
            tokio::time::sleep(CANCEL_GRACE).await;
        };
        tokio::pin!(give_up);

        let result = loop {
            tokio::select! {
                // Progress first, so that nothing is reported after the final state.
                biased;
                Some(p) = progress.recv() => {
                    // A finishing phase belongs to us, not to the protocol crates.
                    if !p.phase.is_final() && !cancel.is_cancelled() {
                        update.phase = p.phase;
                        update.progress = p.progress.map(|v| v.clamp(0.0, 1.0));
                        update.page = p.page;
                        update.pages = p.pages;
                        update.elapsed_ms = started.elapsed().as_millis() as u64;
                        engine.emit(Event::Job(update.clone()));
                    }
                }
                joined = &mut worker => break match joined {
                    Ok(result) => result,
                    Err(e) => Err(AppError::new(ErrorCode::Internal, format!("job crashed: {e}"))),
                },
                _ = &mut give_up => {
                    worker.abort();
                    break Err(AppError::cancelled());
                }
            }
        };

        lock(&engine.jobs.active).remove(&update.id);
        update.elapsed_ms = started.elapsed().as_millis() as u64;
        update.scanned = std::mem::take(&mut lock(&scanned));
        match result {
            Ok(()) => {
                update.phase = JobPhase::Done;
                update.progress = Some(1.0);
            }
            Err(e) if e.code == ErrorCode::Cancelled || cancel.is_cancelled() => {
                update.phase = JobPhase::Cancelled;
                update.progress = None;
            }
            Err(e) => {
                tracing::warn!(job = %update.id, "failed: {e}");
                update.phase = JobPhase::Failed;
                update.error = Some(e);
            }
        }
        engine.emit(Event::Job(update));
        engine.poll_now.notify_one();
    });
    id
}
