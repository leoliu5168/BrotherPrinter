//! Behaviour of the engine itself; the protocol crates are covered with the simulator in `tests/`.
use super::*;
use std::sync::atomic::{AtomicU32, Ordering};

struct Rig {
    engine: Engine,
    events: mpsc::UnboundedReceiver<Event>,
    dir: PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn rig() -> Rig {
    static N: AtomicU32 = AtomicU32::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("bp-engine-rig-{}-{n}", std::process::id()));
    let (engine, events) =
        Engine::new(EngineConfig { cache_dir: dir.join("cache"), config_dir: dir.join("config"), ports: Ports::default() });
    Rig { engine, events, dir }
}

impl Rig {
    async fn job_events_until_final(&mut self, id: &str) -> Vec<JobUpdate> {
        let mut seen = Vec::new();
        loop {
            let event = tokio::time::timeout(Duration::from_secs(10), self.events.recv()).await;
            if let Event::Job(u) = event.expect("job never finished").expect("engine gone") {
                if u.id == id {
                    let last = u.phase.is_final();
                    seen.push(u);
                    if last {
                        return seen;
                    }
                }
            }
        }
    }

    fn start<F, Fut>(&self, work: F) -> String
    where
        F: FnOnce(Arc<Inner>, jobs::Job) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<()>> + Send + 'static,
    {
        jobs::spawn(&self.engine.inner, JobKind::Print, "t".into(), work)
    }
}

#[tokio::test]
async fn jobs_run_one_at_a_time_in_order() {
    let mut rig = rig();
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut last = String::new();
    for n in 0..5 {
        let log = log.clone();
        last = rig.start(move |_, _| async move {
            lock(&log).push((n, "start"));
            tokio::time::sleep(Duration::from_millis(5)).await;
            lock(&log).push((n, "end"));
            Ok(())
        });
    }
    rig.job_events_until_final(&last).await;
    let want: Vec<_> = (0..5).flat_map(|n| [(n, "start"), (n, "end")]).collect();
    assert_eq!(*lock(&log), want);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_order_holds_with_several_threads_too() {
    let mut rig = rig();
    for round in 0..300 {
        let log = Arc::new(Mutex::new(Vec::new()));
        let ids: Vec<String> = (0..4)
            .map(|n| {
                let log = log.clone();
                rig.start(move |_, _| async move {
                    lock(&log).push(n);
                    Ok(())
                })
            })
            .collect();
        for _ in &ids {
            loop {
                if let Some(Event::Job(u)) = rig.events.recv().await {
                    if u.phase.is_final() {
                        break;
                    }
                }
            }
        }
        assert_eq!(*lock(&log), [0, 1, 2, 3], "round {round}");
    }
}

#[tokio::test]
async fn progress_is_forwarded_clamped_and_always_before_the_final_state() {
    let mut rig = rig();
    let id = rig.start(|_, job| async move {
        for i in 0..50 {
            job.ctx.report(JobPhase::Sending, Some(i as f32 / 25.0), Some(1), Some(2));
        }
        // A protocol crate must not be able to end the job by itself.
        job.ctx.report(JobPhase::Done, None, None, None);
        Ok(())
    });
    let seen = rig.job_events_until_final(&id).await;
    assert_eq!(seen.first().unwrap().phase, JobPhase::Queued);
    assert_eq!(seen.iter().filter(|u| u.phase == JobPhase::Sending).count(), 50);
    assert_eq!(seen.iter().filter(|u| u.phase == JobPhase::Done).count(), 1);
    assert!(seen.iter().all(|u| u.progress.is_none_or(|p| (0.0..=1.0).contains(&p))));
}

#[tokio::test]
async fn cancel_ends_running_and_queued_jobs_quickly() {
    let mut rig = rig();
    let running = rig.start(|_, job| async move {
        job.ctx.cancel.cancelled().await;
        Err(AppError::cancelled())
    });
    let queued = rig.start(|_, _| async { panic!("must never start") });
    let at = Instant::now();
    rig.engine.cancel_job(&queued);
    assert_eq!(rig.job_events_until_final(&queued).await.last().unwrap().phase, JobPhase::Cancelled);
    rig.engine.cancel_job(&running);
    assert_eq!(rig.job_events_until_final(&running).await.last().unwrap().phase, JobPhase::Cancelled);
    assert!(at.elapsed() < Duration::from_millis(300), "{:?}", at.elapsed());
}

#[tokio::test]
async fn work_that_ignores_cancel_is_aborted_and_frees_the_machine() {
    let mut rig = rig();
    let stuck = rig.start(|_, _| std::future::pending());
    tokio::task::yield_now().await;
    rig.engine.cancel_job(&stuck);
    assert_eq!(rig.job_events_until_final(&stuck).await.last().unwrap().phase, JobPhase::Cancelled);
    let next = rig.start(|_, _| async { Ok(()) });
    assert_eq!(rig.job_events_until_final(&next).await.last().unwrap().phase, JobPhase::Done);
}

#[tokio::test]
async fn a_crashing_job_fails_alone() {
    let mut rig = rig();
    let bad = rig.start(|_, _| async { panic!("boom") });
    let last = rig.job_events_until_final(&bad).await.pop().unwrap();
    assert_eq!(last.phase, JobPhase::Failed);
    assert_eq!(last.error.unwrap().code, ErrorCode::Internal);
    let next = rig.start(|_, _| async { Ok(()) });
    assert_eq!(rig.job_events_until_final(&next).await.last().unwrap().phase, JobPhase::Done);
}

#[tokio::test]
async fn work_without_a_printer_is_refused_at_once() {
    let rig = rig();
    let request = ScanRequest {
        dpi: 300,
        color: ScanColor::Gray,
        paper: PaperSize::A4,
        brightness: 50,
        contrast: 50,
        route: ScanRoute::Auto,
    };
    assert_eq!(rig.engine.start_scan(request).unwrap_err().code, ErrorCode::Unreachable);
}

#[tokio::test]
async fn settings_survive_a_restart_and_a_damaged_file() {
    let rig = rig();
    let config = rig.dir.join("config");
    rig.engine.save_settings(Settings { theme: Theme::Dark, ..Settings::default() }).unwrap();
    assert_eq!(SettingsStore::load(&config).get().theme, Theme::Dark);

    std::fs::write(config.join("settings.json"), b"{\"theme\": \"da").unwrap();
    assert_eq!(SettingsStore::load(&config).get().theme, Theme::System);
    assert!(config.join("settings.json.bad").exists());

    // Unknown and missing fields from another version are not damage.
    std::fs::write(config.join("settings.json"), br#"{"theme":"light","future":1}"#).unwrap();
    assert_eq!(SettingsStore::load(&config).get().theme, Theme::Light);
}

#[tokio::test]
async fn dropping_the_last_handle_stops_the_background_work() {
    let mut rig = rig();
    let second = rig.engine.clone();
    let shutdown = rig.engine.inner.shutdown.clone();
    let (engine, _) =
        Engine::new(EngineConfig { cache_dir: rig.dir.join("c2"), config_dir: rig.dir.join("d2"), ports: Ports::default() });
    rig.engine = engine;
    assert!(!shutdown.is_cancelled());
    drop(second);
    assert!(shutdown.is_cancelled());
}
