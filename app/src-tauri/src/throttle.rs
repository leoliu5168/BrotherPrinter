//! Progress at a pace the page can use.
use bp_types::*;
use std::collections::HashMap;
use std::time::Duration;
use tokio::time::Instant;

/// Twenty progress steps a second look smooth; more only keep the page from its work.
const STEP: Duration = Duration::from_millis(50);

/// Lets at most one progress step per job through every `STEP`. A new phase, a scanned page and
/// the end pass at once; of the steps in between the latest is kept and sent when its time comes.
#[derive(Default)]
pub struct Throttle {
    jobs: HashMap<String, Sent>,
}

struct Sent {
    at: Instant,
    phase: JobPhase,
    scanned: usize,
    held: Option<JobUpdate>,
}

impl Throttle {
    pub fn offer(&mut self, job: JobUpdate, now: Instant) -> Option<JobUpdate> {
        if job.phase.is_final() {
            self.jobs.remove(&job.id);
            return Some(job);
        }
        if let Some(sent) = self.jobs.get_mut(&job.id) {
            let same = sent.phase == job.phase && sent.scanned == job.scanned.len();
            if same && now < sent.at + STEP {
                sent.held = Some(job);
                return None;
            }
        }
        let sent = Sent { at: now, phase: job.phase, scanned: job.scanned.len(), held: None };
        self.jobs.insert(job.id.clone(), sent);
        Some(job)
    }

    /// When a held step has to go out, if there is one.
    pub fn next_due(&self) -> Option<Instant> {
        self.jobs.values().filter(|s| s.held.is_some()).map(|s| s.at + STEP).min()
    }

    pub fn take_due(&mut self, now: Instant) -> Vec<JobUpdate> {
        let due = self.jobs.values_mut().filter(|s| now >= s.at + STEP);
        due.filter_map(|s| {
            let job = s.held.take()?;
            s.at = now;
            Some(job)
        })
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(id: &str, phase: JobPhase, progress: f32) -> JobUpdate {
        JobUpdate {
            id: id.into(),
            kind: JobKind::Print,
            title: String::new(),
            phase,
            progress: Some(progress),
            page: None,
            pages: None,
            error: None,
            scanned: Vec::new(),
            elapsed_ms: 0,
        }
    }

    fn page() -> ScannedPage {
        ScannedPage { id: "p".into(), path: "p.jpg".into(), width: 1, height: 1, dpi: 300, bytes: 1 }
    }

    #[test]
    fn a_flood_becomes_twenty_a_second_and_ends_with_the_latest() {
        let mut throttle = Throttle::default();
        let start = Instant::now();
        let mut sent = Vec::new();
        for ms in 0..1000u64 {
            let now = start + Duration::from_millis(ms);
            if throttle.next_due().is_some_and(|due| due <= now) {
                sent.extend(throttle.take_due(now));
            }
            sent.extend(throttle.offer(job("a", JobPhase::Sending, ms as f32), now));
        }
        assert!((18..=21).contains(&sent.len()), "{}", sent.len());
        assert!(sent.windows(2).all(|w| w[0].progress < w[1].progress));

        // Nothing follows: the last step still arrives, once.
        let due = throttle.next_due().unwrap();
        assert!(throttle.take_due(due - Duration::from_millis(1)).is_empty());
        assert_eq!(throttle.take_due(due)[0].progress, Some(999.0));
        assert!(throttle.next_due().is_none());
    }

    #[test]
    fn phases_pages_and_the_end_pass_at_once() {
        let mut throttle = Throttle::default();
        let now = Instant::now();
        assert!(throttle.offer(job("a", JobPhase::Queued, 0.0), now).is_some());
        assert!(throttle.offer(job("a", JobPhase::Scanning, 0.0), now).is_some());
        assert!(throttle.offer(job("a", JobPhase::Scanning, 0.5), now).is_none());
        let mut with_page = job("a", JobPhase::Scanning, 0.6);
        with_page.scanned.push(page());
        assert_eq!(throttle.offer(with_page, now).unwrap().scanned.len(), 1);
        assert!(throttle.offer(job("a", JobPhase::Done, 1.0), now).is_some());
        assert!(throttle.jobs.is_empty());
    }

    #[test]
    fn a_held_step_never_follows_what_replaced_it() {
        let mut throttle = Throttle::default();
        let now = Instant::now();
        let later = now + STEP * 2;
        for next in [JobPhase::Sending, JobPhase::Failed] {
            throttle.offer(job("a", JobPhase::Rendering, 0.0), now);
            throttle.offer(job("a", JobPhase::Rendering, 0.9), now);
            assert!(throttle.offer(job("a", next, 0.0), now).is_some());
            assert!(throttle.take_due(later).is_empty());
        }
    }

    #[test]
    fn jobs_do_not_slow_each_other_down() {
        let mut throttle = Throttle::default();
        let now = Instant::now();
        assert!(throttle.offer(job("a", JobPhase::Sending, 0.1), now).is_some());
        assert!(throttle.offer(job("b", JobPhase::Sending, 0.1), now).is_some());
    }
}
