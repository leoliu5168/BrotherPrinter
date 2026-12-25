//! The whole engine against the simulated printer: what the app does, minus the window.
use bp_engine::{Engine, EngineConfig, Event};
use bp_net::Ports;
use bp_types::*;
use printer_sim::{Condition, Options, ScanFault, Sim};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedReceiver;

struct App {
    sim: Sim,
    engine: Engine,
    events: UnboundedReceiver<Event>,
    dir: PathBuf,
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn app(name: &str, options: Options) -> App {
    let sim = Sim::start(options).await;
    let dir = std::env::temp_dir().join(format!("bp-app-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let ports = Ports { snmp: sim.snmp, raw: sim.raw, scan: sim.scan, http: sim.http };
    let (engine, events) = Engine::new(EngineConfig { cache_dir: dir.join("cache"), config_dir: dir.join("config"), ports });
    let printer = engine.probe_printer(sim.ip).await.unwrap();
    engine.select_printer(printer).unwrap();
    App { sim, engine, events, dir }
}

impl App {
    async fn next<T>(&mut self, limit: Duration, mut pick: impl FnMut(Event) -> Option<T>) -> T {
        let wait = async {
            loop {
                if let Some(v) = pick(self.events.recv().await.expect("engine gone")) {
                    return v;
                }
            }
        };
        tokio::time::timeout(limit, wait).await.expect("no such event in time")
    }
    async fn status(&mut self, want: DeviceState) {
        self.next(Duration::from_secs(5), |e| matches!(e, Event::Status(s) if s.state == want).then_some(())).await
    }
    async fn finish(&mut self, job: &str) -> (JobUpdate, Vec<JobPhase>) {
        let mut phases = Vec::new();
        let last = self
            .next(Duration::from_secs(40), |e| match e {
                Event::Job(u) if u.id == job => {
                    if phases.last() != Some(&u.phase) {
                        phases.push(u.phase);
                    }
                    u.phase.is_final().then_some(u)
                }
                _ => None,
            })
            .await;
        (last, phases)
    }
    fn image(&self) -> PathBuf {
        let path = self.dir.join("相片.jpg");
        let px: Vec<u8> = (0..600 * 800).map(|i| (i % 600 / 3) as u8).collect();
        jpeg_encoder::Encoder::new_file(&path, 85).unwrap().encode(&px, 600, 800, jpeg_encoder::ColorType::Luma).unwrap();
        path
    }
    fn print_request(&self) -> PrintRequest {
        PrintRequest { path: self.image(), title: "相片".into(), options: print_options() }
    }
}

fn print_options() -> PrintOptions {
    PrintOptions {
        paper: PaperSize::A4,
        quality: PrintQuality::Normal,
        copies: 1,
        fit: FitMode::Fit,
        pages: vec![],
        turned: false,
        darkness: 0,
    }
}

fn scan_request() -> ScanRequest {
    ScanRequest { dpi: 100, color: ScanColor::Color, paper: PaperSize::A4, brightness: 50, contrast: 50, route: ScanRoute::Auto }
}

/// Print data only, without the empty wake-up jobs.
fn printed(sim: &Sim) -> Vec<Vec<u8>> {
    sim.jobs().into_iter().filter(|j| j.windows(7).any(|w| w == b"\x1b*b1030")).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn load_preview_print() {
    let mut app = app("print", Options::default()).await;
    let info = app.engine.document_info(&app.image(), None).await.unwrap();
    assert_eq!((info.pages, info.kind, info.title.as_str()), (1, DocumentKind::Image, "相片.jpg"));
    let png = app.engine.document_preview(&info.path, 1, 300).await.unwrap();
    assert!(png.starts_with(b"\x89PNG"));

    let at = Instant::now();
    let id = app.engine.start_print(app.print_request()).unwrap();
    assert!(at.elapsed() < Duration::from_millis(50));
    let (last, _) = app.finish(&id).await;
    assert_eq!((last.phase, last.error.map(|e| e.detail)), (JobPhase::Done, None));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(printed(&app.sim).len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_converted_copy_that_was_cleaned_away_is_made_again() {
    let app = app("cleaned", Options::default()).await;
    let path = app.dir.join("筆記.txt");
    std::fs::write(&path, "內容").unwrap();
    let info = app.engine.document_info(&path, None).await.unwrap();
    // Android empties the cache folder of an app in the background when space runs out.
    std::fs::remove_file(&info.path).unwrap();
    let again = app.engine.document_info(&path, None).await.unwrap();
    assert_eq!(again.pages, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sleeping_printer_wakes_up_first() {
    let mut app = app("sleep", Options { condition: Condition::DeepSleep, ..Options::default() }).await;
    app.status(DeviceState::Sleeping).await;
    let id = app.engine.start_print(app.print_request()).unwrap();
    let (last, phases) = app.finish(&id).await;
    assert_eq!(last.phase, JobPhase::Done);
    assert!(phases.contains(&JobPhase::Waking), "{phases:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn trouble_during_a_job_is_seen_at_once() {
    let mut app = app("trouble", Options::default()).await;
    app.status(DeviceState::Ready).await;
    // Let the poller settle into its long pause.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    app.sim.set(|o| o.condition = Condition::NoPaper);
    let id = app.engine.start_print(app.print_request()).unwrap();
    let at = Instant::now();
    app.next(Duration::from_secs(30), |e| matches!(e, Event::Status(s) if s.state == DeviceState::Attention).then_some(())).await;
    assert!(at.elapsed() < Duration::from_secs(4), "told after {:?}", at.elapsed());
    app.engine.cancel_job(&id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opening_a_document_wakes_the_printer_in_the_background() {
    let mut app = app("prewake", Options { condition: Condition::DeepSleep, ..Options::default() }).await;
    app.status(DeviceState::Sleeping).await;
    app.engine.document_info(&app.image(), None).await.unwrap();
    app.status(DeviceState::Ready).await;
    assert!(printed(&app.sim).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_arrange_export_print() {
    let mut app = app("scan", Options { scan_time: Duration::from_millis(50), ..Options::default() }).await;
    let mut ids = Vec::new();
    for _ in 0..2 {
        let id = app.engine.start_scan(scan_request()).unwrap();
        let (last, phases) = app.finish(&id).await;
        assert_eq!((last.phase, last.scanned.len()), (JobPhase::Done, 1), "{:?}", last.error);
        assert!(phases.contains(&JobPhase::Scanning));
        ids.push(last.scanned[0].id.clone());
    }
    let before = app.engine.page_image(&ids[0], 200).await.unwrap();
    let turned = app.engine.rotate_page(&ids[0]).await.unwrap();
    assert!(turned.width > turned.height);
    assert_ne!(app.engine.page_image(&ids[0], 200).await.unwrap(), before);

    let pdf = app.dir.join("掃描.pdf");
    assert_eq!(app.engine.export_scan(&ids, ExportFormat::Pdf, &pdf).await.unwrap(), pdf);
    let info = app.engine.document_info(&pdf, None).await.unwrap();
    assert_eq!((info.pages, info.kind), (2, DocumentKind::Pdf));

    let id = app.engine.print_scanned(ids.clone(), print_options()).unwrap();
    assert_eq!(app.finish(&id).await.0.phase, JobPhase::Done);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let pages = printed(&app.sim)[0].windows(8).filter(|w| *w == b"\x1b*b1030m").count();
    assert_eq!(pages, 2);

    app.engine.delete_page(&ids[0]).unwrap();
    assert!(app.engine.page_image(&ids[0], 100).await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_quick_turns_are_half_a_turn() {
    let mut app = app("turns", Options { scan_time: Duration::from_millis(20), ..Options::default() }).await;
    let id = app.engine.start_scan(scan_request()).unwrap();
    let page = app.finish(&id).await.0.scanned.remove(0);
    let upright = app.engine.page_image(&page.id, 120).await.unwrap();
    for round in 0..20 {
        // Twice a double click: a full turn.
        for _ in 0..2 {
            let (a, b) = tokio::join!(
                tokio::spawn({
                    let (e, id) = (app.engine.clone(), page.id.clone());
                    async move { e.rotate_page(&id).await }
                }),
                tokio::spawn({
                    let (e, id) = (app.engine.clone(), page.id.clone());
                    async move { e.rotate_page(&id).await }
                })
            );
            a.unwrap().unwrap();
            b.unwrap().unwrap();
        }
        assert!(app.engine.page_image(&page.id, 120).await.unwrap() == upright, "round {round}: a turn was lost");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn copying() {
    let mut app = app("copy", Options { scan_time: Duration::from_millis(50), ..Options::default() }).await;
    let request = CopyRequest {
        copies: 3,
        paper: PaperSize::A4,
        quality: PrintQuality::Normal,
        darkness: 0,
        zoom_percent: 100,
        card: None,
        upside_down: [false; 2],
        side: CopySide::Single,
        turned: false,
    };
    let id = app.engine.start_copy(request).unwrap();
    let (last, phases) = app.finish(&id).await;
    assert_eq!(last.phase, JobPhase::Done, "{:?}", last.error);
    assert!(phases.contains(&JobPhase::Scanning) && phases.contains(&JobPhase::Sending), "{phases:?}");
    tokio::time::sleep(Duration::from_millis(100)).await;
    let jobs = printed(&app.sim);
    // Three pages, not one that the machine repeats: that could not be stopped.
    assert_eq!(jobs[0].windows(6).filter(|w| *w == b"1030M\x0c").count(), 3);
    // The scan is not kept.
    let left = std::fs::read_dir(app.dir.join("cache/scans")).unwrap().count();
    assert_eq!(left, 0);
}

/// The machine takes in dozens of pages at once. What is in there cannot be taken back, so there must
/// never be more than a few, and a job is done when its paper is there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_print_stays_a_few_pages_ahead_of_the_paper() {
    let options = Options { page_time: Duration::from_millis(150), ..Options::default() };
    let mut app = app("ahead", options).await;
    let print = PrintRequest { options: PrintOptions { copies: 12, ..print_options() }, ..app.print_request() };
    let pages = 12 * app.engine.document_info(&print.path, None).await.unwrap().pages;
    let id = app.engine.start_print(print.clone()).unwrap();
    let (last, _) = app.finish(&id).await;
    assert_eq!(last.phase, JobPhase::Done, "{:?}", last.error);
    assert_eq!(app.sim.printed(), pages, "done before the paper was there");
    assert!(app.sim.most_held() <= 3, "{} pages waited in the machine", app.sim.most_held());

    // Closing the app in the middle: a few sheets more, then silence, and nothing half sent.
    let before = app.sim.printed();
    app.engine.start_print(print).unwrap();
    while app.sim.printed() < before + 2 {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let at = app.sim.printed();
    assert_eq!(app.engine.running_jobs().len(), 1);
    app.engine.end_jobs(|_| false, Duration::from_secs(4)).await;
    assert!(!app.engine.is_busy());
    tokio::time::sleep(Duration::from_millis(900)).await;
    let more = app.sim.printed() - at;
    assert!(more <= 4, "{more} pages came out after the app was closed");
    assert!(printed(&app.sim).pop().unwrap().ends_with(b"\x1b%-12345X\n"));
}

/// Nobody promises that the counter moves. It costs some time once, and then never again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_counter_that_stands_still_stops_nothing() {
    let app = app("deaf", Options { counts: false, ..Options::default() }).await;
    let print = PrintRequest { options: PrintOptions { copies: 8, ..print_options() }, ..app.print_request() };
    for quick in [false, true] {
        let started = std::time::Instant::now();
        let id = app.engine.start_print(print.clone()).unwrap();
        loop {
            if !app.engine.running_jobs().iter().any(|j| j.id == id) {
                break;
            }
            assert!(started.elapsed() < Duration::from_secs(30), "still waiting");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(!quick || started.elapsed() < Duration::from_secs(4), "{:?}", started.elapsed());
    }
    assert_eq!(printed(&app.sim).len(), 2);
}

/// The first answer comes before the page of the app listens. When it does, it must not have to wait for
/// the next one, which is up to 45 seconds away.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_that_opens_late_hears_the_state_at_once() {
    let mut app = app("late", Options::default()).await;
    let ready = |e| matches!(e, Event::Status(s) if s.state == DeviceState::Ready).then_some(());
    app.engine.set_visible(true);
    app.engine.refresh_status();
    app.next(Duration::from_secs(10), ready).await;
    app.sim.set(|o| o.snmp_delay = Duration::from_secs(2));
    app.engine.repeat_status();
    app.next(Duration::from_millis(500), ready).await;
}

/// An identity card: both sides on one page without putting any paper back, or exactly behind each
/// other, or only one side.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn copying_a_card() {
    let mut app = app("card", Options::default()).await;
    let step = |card, side, turned| CopyRequest {
        copies: 1,
        paper: PaperSize::A4,
        quality: PrintQuality::Normal,
        darkness: 0,
        zoom_percent: 100,
        card: Some(card),
        upside_down: [false; 2],
        side,
        turned,
    };
    for (request, glass, jobs) in [
        (step(CardCopy::OnePage, CopySide::Front, false), 0, 0),
        (step(CardCopy::OnePage, CopySide::Back, false), 1, 0),
        (step(CardCopy::OnePage, CopySide::Print, false), 2, 1),
        (step(CardCopy::BothSides, CopySide::Front, false), 0, 1),
        (step(CardCopy::BothSides, CopySide::Back, false), 1, 1),
        (step(CardCopy::BothSides, CopySide::Print, true), 2, 2),
        (step(CardCopy::BothSides, CopySide::Finish, false), 1, 3),
        (step(CardCopy::OneSide, CopySide::Single, false), 0, 4),
    ] {
        app.sim.set(|o| o.glass = glass);
        let id = app.engine.start_copy(request.clone()).unwrap();
        let (last, _) = app.finish(&id).await;
        assert_eq!(last.phase, JobPhase::Done, "{request:?} {:?}", last.error);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(printed(&app.sim).len(), jobs, "{request:?}");
        // Both can be looked at before anything is printed.
        if request.side == CopySide::Back {
            let [front, back] = [CopySide::Front, CopySide::Back].map(|s| app.engine.card_preview(s));
            assert_ne!(front.await.unwrap(), back.await.unwrap());
        }
    }
    // Only the corner of the glass is scanned, and nothing is kept.
    assert!(app.sim.scan_commands().iter().filter(|c| c.starts_with('X')).all(|c| c.contains("R=600,600")));
    assert_eq!(std::fs::read_dir(app.dir.join("cache/scans")).unwrap().count(), 0);
    // The front that was kept is what finishes, not what lies on the glass by then.
    let jobs = printed(&app.sim);
    assert!(jobs[2] == jobs[3], "the front of both sides differs from the front alone");
}

/// What comes out of a copy is the page on the glass, whatever was printed or stopped before it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_is_never_an_earlier_print() {
    let mut app = app("not-old", Options { scan_time: Duration::from_millis(50), ..Options::default() }).await;
    let copy = CopyRequest {
        copies: 1,
        paper: PaperSize::A4,
        quality: PrintQuality::Normal,
        darkness: 0,
        zoom_percent: 100,
        card: None,
        upside_down: [false; 2],
        side: CopySide::Single,
        turned: false,
    };
    async fn put_out(app: &mut App, request: CopyRequest) -> Vec<u8> {
        let id = app.engine.start_copy(request).unwrap();
        let last = app.finish(&id).await.0;
        assert_eq!(last.phase, JobPhase::Done, "{:?}", last.error);
        tokio::time::sleep(Duration::from_millis(100)).await;
        printed(&app.sim).pop().unwrap_or_default()
    }
    // How a copy of each of three originals looks.
    let mut looks = Vec::new();
    for glass in 0..3 {
        app.sim.set(|o| o.glass = glass);
        looks.push(put_out(&mut app, copy.clone()).await);
    }
    assert!(looks[0] != looks[1] && looks[1] != looks[2] && looks[0] != looks[2]);

    // Print something, change to copying, put something new on the glass: that comes out.
    for (glass, stop) in [(1, false), (2, true), (0, true), (2, false)] {
        let id = app.engine.start_print(app.print_request()).unwrap();
        if stop {
            app.engine.cancel_job(&id);
        }
        let expected = if stop { JobPhase::Cancelled } else { JobPhase::Done };
        assert_eq!(app.finish(&id).await.0.phase, expected);
        app.sim.set(|o| o.glass = glass);
        let got = put_out(&mut app, copy.clone()).await;
        assert!(got == looks[usize::from(glass)], "original {glass} after a print (stopped: {stop}) came out as something else");
    }

    // The same without waiting for the print to end: the copy takes over.
    let id = app.engine.start_print(app.print_request()).unwrap();
    app.engine.cancel_job(&id);
    app.sim.set(|o| o.glass = 1);
    assert!(put_out(&mut app, copy.clone()).await == looks[1]);

    // Both sides: an abandoned front of before is not used, the new one is.
    let side = |side, turned| CopyRequest { side, turned, ..copy.clone() };
    app.sim.set(|o| o.glass = 0);
    put_out(&mut app, side(CopySide::Front, false)).await;
    app.sim.set(|o| o.glass = 2);
    put_out(&mut app, side(CopySide::Front, false)).await;
    app.sim.set(|o| o.glass = 1);
    assert!(put_out(&mut app, side(CopySide::Back, false)).await == looks[1]);
    assert!(put_out(&mut app, side(CopySide::Finish, false)).await == looks[2]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn copying_both_sides_in_three_steps() {
    let mut app = app("sides", Options { scan_time: Duration::from_millis(50), ..Options::default() }).await;
    let step = |side, turned| CopyRequest {
        copies: 1,
        paper: PaperSize::A4,
        quality: PrintQuality::Normal,
        darkness: 0,
        zoom_percent: 100,
        card: None,
        upside_down: [false; 2],
        side,
        turned,
    };
    let scans = |app: &App| app.sim.scan_commands().iter().filter(|c| c.starts_with('X')).count();
    // Without a front there is nothing to finish.
    let id = app.engine.start_copy(step(CopySide::Finish, false)).unwrap();
    assert_eq!(app.finish(&id).await.0.phase, JobPhase::Failed);
    for (side, turned, scanned, jobs) in
        [(CopySide::Front, false, 1, 0), (CopySide::Back, true, 2, 1), (CopySide::Finish, false, 2, 2)]
    {
        let id = app.engine.start_copy(step(side, turned)).unwrap();
        let (last, _) = app.finish(&id).await;
        assert_eq!(last.phase, JobPhase::Done, "{side:?} {:?}", last.error);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!((scans(&app), printed(&app.sim).len()), (scanned, jobs), "{side:?}");
    }
    assert_eq!(std::fs::read_dir(app.dir.join("cache/scans")).unwrap().count(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_busy_scanner_says_so() {
    let mut app = app("busy", Options { scan_fault: ScanFault::Busy, ..Options::default() }).await;
    let id = app.engine.start_scan(scan_request()).unwrap();
    let (last, _) = app.finish(&id).await;
    assert_eq!((last.phase, last.error.unwrap().code), (JobPhase::Failed, ErrorCode::Busy));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_printer_that_takes_no_connection_is_busy_not_off() {
    let mut app = app("refusing", Options::default()).await;
    // Somebody else's job holds the only print connection; everything else answers.
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let ports = Ports { snmp: app.sim.snmp, raw: free, scan: app.sim.scan, http: app.sim.http };
    let config = EngineConfig { cache_dir: app.dir.join("cache2"), config_dir: app.dir.join("config"), ports };
    (app.engine, app.events) = Engine::new(config);
    app.engine.set_visible(false);
    app.engine.select_printer(app.engine.settings().printer.unwrap()).unwrap();
    let id = app.engine.start_print(app.print_request()).unwrap();
    assert_eq!(app.finish(&id).await.0.error.unwrap().code, ErrorCode::Busy);
    // The same when it is known to be on, and is therefore not woken up first.
    app.engine.set_visible(true);
    app.engine.refresh_status();
    app.next(Duration::from_secs(10), |e| matches!(e, Event::Status(s) if s.state == DeviceState::Ready).then_some(())).await;
    let id = app.engine.start_print(app.print_request()).unwrap();
    assert_eq!(app.finish(&id).await.0.error.unwrap().code, ErrorCode::Busy);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_printer_with_a_new_address_is_followed() {
    let mut app = app("moved", Options::default()).await;
    // Pretend that it was saved under an address where nothing answers now.
    let mut stale = app.engine.settings().printer.unwrap();
    stale.ip = [127, 0, 0, 77].into();
    app.engine.select_printer(stale).unwrap();
    let id = app.engine.start_print(app.print_request()).unwrap();
    let (last, _) = app.finish(&id).await;
    assert_eq!(last.phase, JobPhase::Done, "{:?}", last.error);
    assert_eq!(app.engine.settings().printer.unwrap().ip, app.sim.ip);
}

/// Needs an address that swallows everything, as a home network does with one that is not in use:
/// iptables -A INPUT -d 127.0.0.88 -j DROP; SILENT_IP=127.0.0.88 cargo test silent
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_address_is_found_while_the_old_one_is_silent() {
    let Some(silent) = std::env::var("SILENT_IP").ok().and_then(|v| v.parse().ok()) else { return };
    let mut app = app("silent", Options::default()).await;
    let mut stale = app.engine.settings().printer.unwrap();
    stale.ip = silent;
    app.engine.select_printer(stale).unwrap();
    let at = Instant::now();
    let id = app.engine.start_print(app.print_request()).unwrap();
    let (last, _) = app.finish(&id).await;
    assert_eq!(last.phase, JobPhase::Done, "{:?}", last.error);
    assert!(at.elapsed() < Duration::from_secs(8), "{:?}", at.elapsed());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saving_the_theme_does_not_bring_back_an_old_address() {
    let mut app = app("theme", Options::default()).await;
    let mut stale = app.engine.settings().printer.unwrap();
    stale.ip = [127, 0, 0, 77].into();
    app.engine.select_printer(stale).unwrap();
    // The window read the settings now and keeps its copy.
    let mut window = app.engine.settings();
    let id = app.engine.start_print(app.print_request()).unwrap();
    assert_eq!(app.finish(&id).await.0.phase, JobPhase::Done);
    assert_eq!(app.engine.settings().printer.unwrap().ip, app.sim.ip);
    window.theme = Theme::Dark;
    app.engine.save_settings(window).unwrap();
    let now = app.engine.settings();
    assert_eq!((now.theme, now.printer.unwrap().ip), (Theme::Dark, app.sim.ip));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hidden_means_silent() {
    let mut app = app("hidden", Options { condition: Condition::Printing, ..Options::default() }).await;
    app.status(DeviceState::Printing).await;
    app.engine.set_visible(false);
    tokio::time::sleep(Duration::from_millis(3300)).await;
    let quiet = app.sim.snmp_requests();
    tokio::time::sleep(Duration::from_millis(3300)).await;
    assert_eq!(app.sim.snmp_requests(), quiet);
    app.engine.set_visible(true);
    app.status(DeviceState::Printing).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn diagnostics_end_with_done_and_the_report_is_written() {
    let mut app = app("checks", Options::default()).await;
    app.engine.start_diagnostics();
    let mut outcomes = std::collections::HashMap::new();
    app.next(Duration::from_secs(10), |e| match e {
        Event::Check(c) => {
            outcomes.insert(c.id, c.outcome);
            None
        }
        Event::ChecksDone => Some(()),
        _ => None,
    })
    .await;
    assert_eq!(outcomes[&CheckId::PrintPort], CheckOutcome::Pass);
    assert!(outcomes.values().all(|o| *o != CheckOutcome::Running));
    let report = app.engine.export_report(&app.dir.join("report.txt")).await.unwrap();
    let text = std::fs::read_to_string(report).unwrap();
    assert!(text.contains("DCP-1610W") && !text.contains(printer_sim::SERIAL));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_protected_pdf_needs_its_password_once() {
    let mut app = app("locked", Options::default()).await;
    let locked = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../bp-print/tests/data/locked-aes256.pdf");
    let code = |r: Result<DocumentInfo>| r.unwrap_err().code;
    assert_eq!(code(app.engine.document_info(&locked, None).await), ErrorCode::PasswordProtected);
    assert_eq!(code(app.engine.document_info(&locked, Some("wrong")).await), ErrorCode::PasswordProtected);
    assert!(app.engine.document_preview(&locked, 1, 100).await.is_err());
    assert_eq!(app.engine.document_info(&locked, Some("secret-123")).await.unwrap().pages, 2);
    // From here on previews, printing and opening it again work without asking.
    app.engine.document_preview(&locked, 1, 100).await.unwrap();
    assert_eq!(app.engine.document_info(&locked, None).await.unwrap().pages, 2);
    let request = PrintRequest { path: locked, title: "t".into(), options: print_options() };
    let id = app.engine.start_print(request).unwrap();
    assert_eq!(app.finish(&id).await.0.phase, JobPhase::Done);
}
