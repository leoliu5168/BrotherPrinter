//! Against the simulated machine, including everything that goes wrong on a home network.
use super::*;
use printer_sim::{Condition, Options, ScanFault, ScanRecords, Sim};
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

fn ports(sim: &Sim) -> Ports {
    Ports { snmp: sim.snmp, raw: sim.raw, scan: sim.scan, http: sim.http }
}

fn request(dpi: u16, color: ScanColor) -> ScanRequest {
    ScanRequest { dpi, color, paper: PaperSize::A4, brightness: 50, contrast: 50, route: ScanRoute::Direct }
}

struct Dir(PathBuf);
impl Dir {
    fn new(name: &str) -> Self {
        let d = std::env::temp_dir().join(format!("bp-net-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Self(d)
    }
    fn files(&self) -> usize {
        std::fs::read_dir(&self.0).unwrap().count()
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn decode(path: &Path) -> (usize, usize, usize, Vec<u8>) {
    let mut d = jpeg_decoder::Decoder::new(std::fs::File::open(path).unwrap());
    let px = d.decode().unwrap();
    let i = d.info().unwrap();
    (i.width.into(), i.height.into(), i.pixel_format.pixel_bytes(), px)
}

#[tokio::test]
async fn status_follows_the_machine() {
    let sim = Sim::start(Options::default()).await;
    let p = ports(&sim);
    let s = fetch_status(sim.ip, p).await;
    assert_eq!(s.state, DeviceState::Ready);
    assert_eq!((s.toner.percent, s.drum.percent, s.page_count), (Some(62), Some(87), Some(1534)));
    assert_eq!(s.firmware.as_deref(), Some("1.08"));
    assert!(s.latency_ms.unwrap() < 200);

    for (condition, state, alert) in [
        (Condition::DeepSleep, DeviceState::Sleeping, None),
        (Condition::Printing, DeviceState::Printing, None),
        (Condition::NoPaper, DeviceState::Attention, Some(AlertCode::NoPaper)),
        (Condition::PaperJam, DeviceState::Attention, Some(AlertCode::PaperJam)),
        (Condition::CoverOpen, DeviceState::Attention, Some(AlertCode::CoverOpen)),
        (Condition::LowToner, DeviceState::Ready, Some(AlertCode::LowToner)),
    ] {
        sim.set(|o| o.condition = condition);
        let s = fetch_status(sim.ip, p).await;
        assert_eq!((s.state, s.alerts.first().map(|a| a.code)), (state, alert), "{condition:?}");
    }

    sim.set(|o| {
        o.condition = Condition::Ready;
        o.reports_percent = false;
    });
    let s = fetch_status(sim.ip, p).await;
    assert_eq!(s.toner, Supply { percent: None, level: SupplyLevel::Ok });
}

#[tokio::test]
async fn status_survives_bad_networks() {
    let sim = Sim::start(Options { snmp_drop_every: 2, snmp_delay: Duration::from_millis(120), ..Options::default() }).await;
    for _ in 0..4 {
        assert_eq!(fetch_status(sim.ip, ports(&sim)).await.state, DeviceState::Ready);
    }
    // Only SNMP v1, where one missing object spoils the whole request.
    sim.set(|o| {
        o.snmp_drop_every = 0;
        o.snmp_delay = Duration::ZERO;
        o.snmp_v1_only = true;
    });
    let s = fetch_status(sim.ip, ports(&sim)).await;
    assert_eq!((s.state, s.toner.percent), (DeviceState::Ready, Some(62)));
    // SNMP switched off but the machine is there.
    sim.set(|o| o.snmp_off = true);
    assert_eq!(fetch_status(sim.ip, ports(&sim)).await.state, DeviceState::Unknown);

    let gone = ports(&sim);
    sim.stop().await;
    let started = Instant::now();
    assert_eq!(fetch_status(Ipv4Addr::LOCALHOST.into(), gone).await.state, DeviceState::Offline);
    assert!(started.elapsed() < Duration::from_millis(3300));
}

#[tokio::test]
async fn waking_up() {
    let sim = Sim::start(Options { condition: Condition::DeepSleep, ..Options::default() }).await;
    let (ctx, mut progress) = JobCtx::new();
    wake(sim.ip, ports(&sim), &ctx).await.unwrap();
    assert_eq!(sim.condition(), Condition::Ready);
    assert_eq!(progress.recv().await.unwrap().phase, JobPhase::Waking);
    tokio::time::sleep(Duration::from_millis(50)).await;
    // Whatever was sent must not contain anything printable.
    for job in sim.jobs() {
        assert_eq!(job, b"\x1b%-12345X\x1b%-12345X");
    }

    // Nothing there: a clear answer, not a long wait. Windows itself takes two seconds to report
    // a closed port.
    let gone = ports(&sim);
    sim.stop().await;
    let started = Instant::now();
    assert_eq!(wake(Ipv4Addr::LOCALHOST.into(), gone, &ctx).await.unwrap_err().code, ErrorCode::Unreachable);
    assert!(started.elapsed() < Duration::from_secs(if cfg!(windows) { 6 } else { 4 }));
}

#[tokio::test]
async fn a_print_port_that_opens_a_little_later_is_not_a_failure() {
    // SNMP answers at once; the print port refuses until the machine is fully up.
    let sim = Sim::start(Options::default()).await;
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut p = ports(&sim);
    let at = l.local_addr().unwrap();
    p.raw = at.port();
    drop(l);
    let late = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let l = tokio::net::TcpListener::bind(at).await.unwrap();
        l.accept().await.map(|_| ())
    });
    let (ctx, _p) = JobCtx::new();
    wake(sim.ip, p, &ctx).await.unwrap();
    late.await.unwrap().unwrap();
}

#[tokio::test]
async fn discovery_reports_early_and_once() {
    let sim = Sim::start(Options { snmp_drop_every: 3, ..Options::default() }).await;
    let p = ports(&sim);
    let plan = || crate::discover::Plan { broadcast: vec![], sweep: vec![Ipv4Addr::LOCALHOST], mdns: false };
    let started = Instant::now();
    let mut events = crate::discover::run(p, plan(), CancellationToken::new());
    let (mut found, mut first, mut done) = (Vec::new(), None, None);
    while let Some(e) = events.recv().await {
        match e {
            DiscoveryEvent::Found { printer } => {
                first.get_or_insert(started.elapsed());
                found.push(printer);
            }
            DiscoveryEvent::Done { count } => done = Some(count),
            DiscoveryEvent::Progress { progress } => assert!((0.0..=1.0).contains(&progress)),
        }
    }
    assert_eq!((found.len(), done), (1, Some(1)));
    assert!(first.unwrap() < Duration::from_millis(700), "{first:?}");
    assert_eq!((found[0].id.as_str(), found[0].model.as_str()), (printer_sim::SERIAL, "DCP-1610W"));
    assert_eq!(found[0].mac.as_deref(), Some("30:05:5C:12:34:56"));

    // A v1-only machine is identified through the second path.
    sim.set(|o| {
        o.snmp_v1_only = true;
        o.snmp_drop_every = 0;
    });
    let mut events = crate::discover::run(p, plan(), CancellationToken::new());
    let hit = async {
        loop {
            if let Some(DiscoveryEvent::Found { printer }) = events.recv().await {
                return printer;
            }
        }
    };
    assert_eq!(tokio::time::timeout(Duration::from_secs(3), hit).await.unwrap().id, printer_sim::SERIAL);

    let cancel = CancellationToken::new();
    let mut events = crate::discover::run(p, plan(), cancel.clone());
    cancel.cancel();
    let started = Instant::now();
    while let Some(e) = events.recv().await {
        assert!(!matches!(e, DiscoveryEvent::Done { .. }));
    }
    assert!(started.elapsed() < Duration::from_millis(300));
}

/// On Windows every "port unreachable" from any computer on the network is an error on our socket.
/// Linux does the same with IP_RECVERR, see review/recverr.c.
#[tokio::test]
async fn many_refusals_do_not_delay_discovery() {
    let ip = Ipv4Addr::new(127, 0, 0, 200);
    let sim = Sim::start(Options { ip: ip.into(), ..Options::default() }).await;
    let sweep = (2..=200).map(|n| Ipv4Addr::new(127, 0, 0, n)).collect();
    let plan = crate::discover::Plan { broadcast: vec![], sweep, mdns: false };
    let started = Instant::now();
    let mut events = crate::discover::run(ports(&sim), plan, CancellationToken::new());
    while let Some(e) = events.recv().await {
        if let DiscoveryEvent::Found { .. } = e {
            println!("found after {:?}", started.elapsed());
            assert!(started.elapsed() < Duration::from_millis(700), "{:?}", started.elapsed());
            return;
        }
    }
    panic!("not found");
}

#[tokio::test]
async fn probe_one_address() {
    let sim = Sim::start(Options::default()).await;
    let p = ports(&sim);
    let hit = probe(sim.ip, p).await.unwrap();
    assert_eq!((hit.id.as_str(), hit.can_scan), (printer_sim::SERIAL, true));
    sim.set(|o| o.snmp_off = true);
    let hit = probe(sim.ip, p).await.unwrap();
    assert_eq!((hit.id.as_str(), hit.can_print, hit.can_scan), ("127.0.0.1", true, true));
    sim.stop().await;
    assert_eq!(probe(Ipv4Addr::LOCALHOST.into(), p).await.unwrap_err().code, ErrorCode::Unreachable);
}

#[tokio::test]
async fn wifi_name_comes_from_the_machine_or_not_at_all() {
    let sim = Sim::start(Options::default()).await;
    let link = printer_wifi(sim.ip, ports(&sim)).await;
    assert_eq!((link.ssid.as_deref(), link.band.as_deref()), (Some(printer_sim::SSID), Some("2.4 GHz")));
    let mut p = ports(&sim);
    p.http = 1;
    let link = printer_wifi(sim.ip, p).await;
    assert_eq!((link.ssid, link.band, link.signal), (None, None, None));
}

#[tokio::test]
async fn scans_in_every_mode_and_record_style() {
    let dir = Dir::new("modes");
    let sim = Sim::start(Options { scan_time: Duration::from_millis(20), ..Options::default() }).await;
    for records in [ScanRecords::JpegLong, ScanRecords::JpegShort, ScanRecords::RawLines, ScanRecords::PackedLines] {
        sim.set(|o| o.records = records);
        for color in [ScanColor::Color, ScanColor::Gray, ScanColor::BlackWhite] {
            let (ctx, mut progress) = JobCtx::new();
            let pages = scan(sim.ip, ports(&sim), &request(100, color), &dir.0, &ctx).await.unwrap();
            let [page] = &pages[..] else { panic!("{} pages", pages.len()) };
            let what = format!("{records:?} {color:?}");
            assert_eq!((page.width, page.height, page.dpi), (816, 1145, 100), "{what}");
            let (w, h, channels, px) = decode(&page.path);
            assert_eq!((w, h), (816, 1145), "{what}");
            assert_eq!(channels, if color == ScanColor::Color { 3 } else { 1 }, "{what}");
            // The red bar sits at 15..45 x 15..25 mm: upright, not mirrored, colours in order.
            let at = |mm_x: usize, mm_y: usize| &px[(mm_y * 1000 / 254 * w + mm_x * 1000 / 254) * channels..][..channels];
            match color {
                ScanColor::Color => {
                    assert!(at(30, 20)[0] > 180 && at(30, 20)[1] < 70 && at(30, 20)[2] < 70, "{what} {:?}", at(30, 20));
                    assert!(at(180, 20).iter().all(|v| *v > 215), "{what}");
                }
                ScanColor::Gray => assert!((60..110).contains(&at(30, 20)[0]) && at(180, 20)[0] > 215, "{what}"),
                ScanColor::BlackWhite => {
                    assert!(at(30, 20)[0] < 20 && at(180, 20)[0] > 250, "{what} {:?} {:?}", at(30, 20), at(180, 20))
                }
            }
            let mut last = -1.0;
            while let Ok(p) = progress.try_recv() {
                if p.phase == JobPhase::Scanning {
                    assert!(p.progress.unwrap() > last);
                    last = p.progress.unwrap();
                }
            }
            assert!(last > 0.3, "{what}: progress ended at {last}");
        }
    }
    // Only finished pages are left behind.
    assert_eq!(dir.files(), 12);
    let start = sim.scan_commands().into_iter().find(|c| c.starts_with('X')).unwrap();
    assert!(start.contains("\nA=0,0,816,1145\n"), "{start}");
}

#[tokio::test]
async fn scan_problems() {
    let dir = Dir::new("faults");
    let sim = Sim::start(Options { scan_time: Duration::from_millis(20), ..Options::default() }).await;
    let run = |fault: ScanFault, color| {
        sim.set(|o| o.scan_fault = fault);
        let (sim, dir) = (&sim, &dir);
        async move {
            let (ctx, _p) = JobCtx::new();
            scan(sim.ip, ports(sim), &request(100, color), &dir.0, &ctx).await
        }
    };
    use ErrorCode::*;
    assert_eq!(run(ScanFault::Busy, ScanColor::Color).await.unwrap_err().code, Busy);
    assert_eq!(run(ScanFault::DisconnectMidway, ScanColor::Color).await.unwrap_err().code, ConnectionLost);
    let e = run(ScanFault::GarbageRecord, ScanColor::Color).await.unwrap_err();
    assert_eq!(e.code, Protocol);
    assert!(e.detail.contains("64 07 00"), "no bytes to work with: {}", e.detail);
    assert_eq!(dir.files(), 0, "leftovers");

    // Recoverable: refused twice, grey unreadable, end marker missing.
    let fresh =
        Sim::start(Options { scan_fault: ScanFault::Refuse(2), scan_time: Duration::from_millis(20), ..Options::default() })
            .await;
    let (ctx, _p) = JobCtx::new();
    scan(fresh.ip, ports(&fresh), &request(100, ScanColor::Color), &dir.0, &ctx).await.unwrap();
    let page = run(ScanFault::GreyUnreadable, ScanColor::Gray).await.unwrap().remove(0);
    assert_eq!(decode(&page.path).2, 1);
    let page = run(ScanFault::NoEndMarker, ScanColor::Color).await.unwrap().remove(0);
    assert!(std::fs::read(&page.path).unwrap().ends_with(&[0xFF, 0xD9]));
    decode(&page.path);

    let gone = ports(&fresh);
    fresh.stop().await;
    let e = scan(Ipv4Addr::LOCALHOST.into(), gone, &request(100, ScanColor::Color), &dir.0, &ctx).await.unwrap_err();
    assert_eq!(e.code, Unreachable);
}

/// A scanner that says exactly this: a reply to `ESC I`, a reply to `ESC X`, then hangs up.
async fn scripted(info: Vec<u8>, data: Vec<u8>) -> (Ports, tokio::task::JoinHandle<()>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let scan = l.local_addr().unwrap().port();
    let task = tokio::spawn(async move {
        loop {
            let (mut s, _) = l.accept().await.unwrap();
            s.write_all(b"+OK 200\r\n").await.unwrap();
            for reply in [&info, &data] {
                while matches!(s.read_u8().await, Ok(b) if b != 0x80) {}
                s.write_all(reply).await.unwrap();
            }
        }
    });
    (Ports { snmp: 1, raw: 1, scan, http: 1 }, task)
}

fn info_reply() -> Vec<u8> {
    let text = "100,100,2,213,838,295,1161,";
    [&(text.len() as u16).to_le_bytes()[..], text.as_bytes()].concat()
}

async fn scan_scripted(name: &str, info: Vec<u8>, data: Vec<u8>) -> Result<Vec<ScannedPage>> {
    let dir = Dir::new(name);
    let (p, task) = scripted(info, data).await;
    let (ctx, _p) = JobCtx::new();
    let result = scan(Ipv4Addr::LOCALHOST.into(), p, &request(100, ScanColor::Color), &dir.0, &ctx).await;
    task.abort();
    result
}

#[tokio::test]
async fn whatever_the_scanner_said_is_in_the_error() {
    // Framing we misread: the parser waits for data that never comes.
    let e = scan_scripted("odd1", info_reply(), vec![0x64, 0x12, 0x34, 0xAB, 0xCD, 0xEF]).await.unwrap_err();
    assert!(e.detail.contains("64 12 34 ab cd ef"), "{e}");
    // An answer to ESC I in another format, and one that is only a status byte.
    let e = scan_scripted("odd2", b"R=100,100 W=816".to_vec(), vec![]).await.unwrap_err();
    assert!(e.detail.contains("52 3d 31 30 30 2c 31 30 30 20 57 3d 38 31 36"), "{e}");
    let e = scan_scripted("odd3", vec![0xC3], vec![]).await.unwrap_err();
    assert!(e.detail.contains("c3"), "{e}");
}

#[tokio::test]
async fn a_complete_page_counts_even_without_the_final_byte() {
    let mut jpeg = Vec::new();
    jpeg_encoder::Encoder::new(&mut jpeg, 80).encode(&vec![200; 64 * 64 * 3], 64, 64, jpeg_encoder::ColorType::Rgb).unwrap();
    let mut data = vec![0x64, 7, 0, 1, 0, 0x84, 0, 0, 0, 0];
    data.extend((jpeg.len() as u16).to_le_bytes());
    data.extend(&jpeg);
    data.extend([0x82, 7, 0, 1, 0, 0x84, 0, 0, 0, 0]);
    let pages = scan_scripted("no80", info_reply(), data).await.unwrap();
    assert_eq!((pages[0].width, pages[0].height), (64, 64));
}

#[tokio::test]
async fn cancelling_a_scan() {
    let dir = Dir::new("cancel");
    let sim = Sim::start(Options { scan_time: Duration::from_secs(20), ..Options::default() }).await;
    for fault in [ScanFault::None, ScanFault::Silent] {
        sim.set(|o| o.scan_fault = fault);
        let (ctx, _progress) = JobCtx::new();
        let cancel = ctx.cancel.clone();
        let (ip, p, out) = (sim.ip, ports(&sim), dir.0.clone());
        let job = tokio::spawn(async move { scan(ip, p, &request(150, ScanColor::Color), &out, &ctx).await });
        tokio::time::sleep(Duration::from_millis(1200)).await;
        let at = Instant::now();
        cancel.cancel();
        assert_eq!(job.await.unwrap().unwrap_err().code, ErrorCode::Cancelled);
        assert!(at.elapsed() < Duration::from_millis(300), "{:?}", at.elapsed());
        assert_eq!(dir.files(), 0);
    }
}

async fn collect(saved: Option<Printer>, p: Ports) -> (Vec<CheckResult>, Duration) {
    let (tx, mut rx) = mpsc::channel(64);
    let started = Instant::now();
    let run = network_checks(saved, Some(Ipv4Addr::LOCALHOST.into()), p, tx, CancellationToken::new());
    let gather = async {
        let mut all = Vec::new();
        while let Some(c) = rx.recv().await {
            all.push(c);
        }
        all
    };
    let ((), all) = tokio::join!(run, gather);
    (all, started.elapsed())
}

fn outcome(all: &[CheckResult], id: CheckId) -> (CheckOutcome, Option<FixId>) {
    let c = all.iter().rev().find(|c| c.id == id).expect("check missing");
    (c.outcome, c.fix)
}

#[tokio::test]
async fn troubleshooting() {
    use CheckOutcome::*;
    let sim = Sim::start(Options::default()).await;
    let p = ports(&sim);
    let printer = probe(sim.ip, p).await.unwrap();
    let (all, _) = collect(Some(printer.clone()), p).await;
    for id in [
        CheckId::HostNetwork,
        CheckId::SameSubnet,
        CheckId::PrinterReachable,
        CheckId::AddressChanged,
        CheckId::DeviceState,
        CheckId::PrintPort,
        CheckId::ScanPort,
    ] {
        assert_eq!(outcome(&all, id), (Pass, None), "{id:?}");
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(sim.jobs().is_empty(), "checking must not send print data");

    sim.set(|o| {
        o.condition = Condition::DeepSleep;
        o.scan_fault = ScanFault::Busy;
    });
    let (all, _) = collect(Some(printer.clone()), p).await;
    assert_eq!(outcome(&all, CheckId::ScanPort), (Warn, None));

    sim.set(|o| o.condition = Condition::NoPaper);
    let (all, _) = collect(Some(printer.clone()), p).await;
    assert_eq!(outcome(&all, CheckId::DeviceState), (Fail, None));

    // Another Brother machine took over the address.
    sim.set(|o| o.serial = "X99999Z9N999999".into());
    let (all, _) = collect(Some(printer.clone()), p).await;
    assert_eq!(outcome(&all, CheckId::AddressChanged), (Fail, Some(FixId::Rediscover)));

    sim.stop().await;
    let (all, took) = collect(Some(printer), p).await;
    assert_eq!(outcome(&all, CheckId::PrinterReachable), (Fail, Some(FixId::Rediscover)));
    assert_eq!(outcome(&all, CheckId::PrintPort).0, Skipped);
    assert!(took < Duration::from_secs(8), "{took:?}");
    let (all, _) = collect(None, p).await;
    assert_eq!(outcome(&all, CheckId::PrinterReachable).0, Skipped);
}

#[tokio::test]
async fn a_moved_printer_is_found_again() {
    let sim = Sim::start(Options::default()).await;
    let p = ports(&sim);
    let mut printer = probe(sim.ip, p).await.unwrap();
    // 127.0.0.77 is ours too, but nothing listens there.
    printer.ip = Ipv4Addr::new(127, 0, 0, 77).into();
    let (all, _) = collect(Some(printer), p).await;
    let c = all.iter().rev().find(|c| c.id == CheckId::AddressChanged).unwrap();
    assert_eq!((c.outcome, c.fix), (CheckOutcome::Fail, Some(FixId::Rediscover)));
    assert_eq!(c.detail.as_deref(), Some("127.0.0.77 \u{2192} 127.0.0.1"));
}

#[tokio::test]
async fn the_report_is_useful_and_discreet() {
    let sim = Sim::start(Options::default()).await;
    let steps = std::sync::Mutex::new(Vec::new());
    let text = capture_report(sim.ip, ports(&sim), Some(printer_sim::SSID), |part| steps.lock().unwrap().push(part)).await;
    let steps = steps.into_inner().unwrap();
    assert!(steps.windows(2).all(|w| w[0] < w[1]) && steps.last() == Some(&1.0), "{steps:?}");
    assert!(text.contains("DCP-1610W") && text.contains("CGRAY 300,300: greeting \"+OK 200\", reply "), "{text}");
    assert!(!text.contains(printer_sim::SERIAL) && text.contains("***0042"));
    assert!(!text.contains(printer_sim::SSID));
}

/// 40 x 20, black left half, grey corner top left.
fn page(dir: &Dir, orientation: Option<u8>) -> ScannedPage {
    let px: Vec<u8> = (0..800)
        .map(|i| (i % 40, i / 40))
        .map(|(x, y)| {
            if x < 8 && y < 8 {
                128
            } else if x < 20 {
                0
            } else {
                255
            }
        })
        .collect();
    let mut jpeg = Vec::new();
    jpeg_encoder::Encoder::new(&mut jpeg, 95).encode(&px, 40, 20, jpeg_encoder::ColorType::Luma).unwrap();
    if let Some(o) = orientation {
        let mut tag = b"\xFF\xE1\x00\x22Exif\0\0MM\0\x2A\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".to_vec();
        tag.extend([o, 0, 0, 0, 0, 0, 0]);
        jpeg.splice(2..2, tag);
    }
    let id = format!("p{}", orientation.unwrap_or(0));
    let path = dir.0.join(format!("{id}.jpg"));
    std::fs::write(&path, jpeg).unwrap();
    let turned = matches!(orientation, Some(6 | 8));
    ScannedPage { id, path, width: if turned { 20 } else { 40 }, height: if turned { 40 } else { 20 }, dpi: 72, bytes: 1 }
}

#[tokio::test]
async fn exports_honour_rotation() {
    let dir = Dir::new("export");
    let near = |v: u8, want: u8| v.abs_diff(want) < 26;
    // Where the grey corner and the black half end up: (orientation, corner, inside black, inside white)
    let cases = [
        (None, (3, 3), (12, 12), (30, 10)),
        (Some(6), (16, 3), (10, 14), (10, 30)),
        (Some(3), (36, 16), (28, 5), (8, 10)),
        (Some(8), (3, 36), (10, 25), (10, 8)),
    ];
    for (o, corner, black, white) in cases {
        let p = page(&dir, o);
        let png_path = dir.0.join("out.png");
        export_pages(std::slice::from_ref(&p), ExportFormat::Png, &png_path).await.unwrap();
        let mut reader = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&png_path).unwrap())).read_info().unwrap();
        let mut px = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut px).unwrap();
        assert_eq!((info.width, info.height), (p.width, p.height));
        let from_png = |(x, y): (usize, usize)| px[y * info.width as usize + x];
        assert!(near(from_png(corner), 128) && near(from_png(black), 0) && near(from_png(white), 255), "png {o:?}");

        let pdf = dir.0.join("out.pdf");
        export_pages(&[p.clone(), p.clone()], ExportFormat::Pdf, &pdf).await.unwrap();
        // An unrelated PDF reader judges ours, where one is installed.
        let base = dir.0.join("page");
        let Ok(run) = std::process::Command::new("pdftoppm").args(["-r", "72", "-gray"]).arg(&pdf).arg(&base).output() else {
            continue;
        };
        assert!(run.status.success() && run.stderr.is_empty(), "{}", String::from_utf8_lossy(&run.stderr));
        let pgm = std::fs::read(dir.0.join("page-2.pgm")).unwrap();
        let head = format!("P5\n{} {}\n255\n", p.width, p.height);
        assert!(pgm.starts_with(head.as_bytes()), "{o:?}: {}", String::from_utf8_lossy(&pgm[..15]));
        let from_pdf = |(x, y): (usize, usize)| pgm[head.len() + y * p.width as usize + x];
        assert!(near(from_pdf(corner), 128) && near(from_pdf(black), 0) && near(from_pdf(white), 255), "pdf {o:?}");
    }
    let both = [page(&dir, None), page(&dir, Some(6))];
    let written = export_pages(&both, ExportFormat::Jpg, &dir.0.join("掃描.jpg")).await.unwrap();
    assert_eq!(written, [dir.0.join("掃描-1.jpg"), dir.0.join("掃描-2.jpg")]);
    let e = export_pages(&both, ExportFormat::Pdf, &dir.0.join("no/such/folder.pdf")).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::FileAccess);
}

#[tokio::test]
async fn the_highest_resolution_is_what_the_machine_can_do() {
    let dir = Dir::new("dpi");
    let sim = Sim::start(Options { scan_time: Duration::from_millis(20), ..Options::default() }).await;
    let small = |dpi, color| ScanRequest { paper: PaperSize::A6, ..request(dpi, color) };
    let (ctx, _p) = JobCtx::new();
    // (what the scanner offers, what is asked for, in which mode, what comes out)
    for (offers, asked, color, dpi) in [
        ((1200, 1200), 1200, ScanColor::Gray, 1200),
        ((600, 1200), 1200, ScanColor::Gray, 600),
        ((600, 600), 1200, ScanColor::Gray, 600),
        // Declines above 600 by hanging up.
        ((0, 0), 1200, ScanColor::Gray, 600),
        // Text needs the whole page in memory.
        ((1200, 1200), 1200, ScanColor::BlackWhite, 600),
        ((600, 1200), 200, ScanColor::Color, 200),
    ] {
        sim.set(|o| o.optical = offers);
        let page = scan(sim.ip, ports(&sim), &small(asked, color), &dir.0, &ctx).await.unwrap().remove(0);
        assert_eq!(page.dpi, dpi, "{offers:?} {asked} {color:?}");
        assert_eq!((page.width, page.height), (1050 * u32::from(dpi) / 254 / 16 * 16, 1480 * u32::from(dpi) / 254));
    }
}

/// The bytes a DCP-1610W with firmware Y2302031002 sent on 2026-12-25, taken from a user's report.
const REAL_300: &[u8] = b"\x00\x1d\x00300,300,2,209,2480,291,3437,\x00";
const REAL_600: &[u8] = b"\x00\x1d\x00600,600,2,209,4960,291,6874,\x00";

#[tokio::test]
async fn the_real_machines_answer_is_understood() {
    let mut jpeg = Vec::new();
    jpeg_encoder::Encoder::new(&mut jpeg, 80).encode(&vec![200; 64 * 64 * 3], 64, 64, jpeg_encoder::ColorType::Rgb).unwrap();
    let mut data = vec![0x64, 7, 0, 1, 0, 0x84, 0, 0, 0, 0];
    data.extend((jpeg.len() as u16).to_le_bytes());
    data.extend(&jpeg);
    data.extend([0x82, 7, 0, 1, 0, 0x84, 0, 0, 0, 0, 0x80]);
    for (reply, dpi) in [(REAL_300, 300), (REAL_600, 600)] {
        let pages = scan_scripted("real", reply.to_vec(), data.clone()).await.unwrap();
        assert_eq!((pages[0].dpi, pages[0].width, pages[0].height), (dpi, 64, 64));
    }
    // The same without the status byte, as older machines send it.
    assert_eq!(scan_scripted("older", REAL_300[1..].to_vec(), data).await.unwrap()[0].dpi, 300);
}

#[tokio::test]
async fn the_machine_says_why_it_does_not_scan() {
    let real = || REAL_300.to_vec();
    for (info, data, code) in [
        (vec![0xC5], vec![], ErrorCode::Busy),
        (vec![0xC7], vec![], ErrorCode::CoverOpen),
        (real(), vec![0xC4], ErrorCode::CoverOpen),
        (real(), vec![0xC5], ErrorCode::Busy),
        // The stop key at the machine.
        (real(), vec![0x86], ErrorCode::Cancelled),
        (real(), vec![0xC3], ErrorCode::Protocol),
    ] {
        assert_eq!(scan_scripted("says", info, data.clone()).await.unwrap_err().code, code, "{data:02x?}");
    }
}

#[tokio::test]
async fn both_kinds_of_machine_scan() {
    let dir = Dir::new("kinds");
    let sim = Sim::start(Options { scan_time: Duration::from_millis(20), ..Options::default() }).await;
    let (ctx, _p) = JobCtx::new();
    for info_status in [true, false] {
        sim.set(|o| o.info_status = info_status);
        let page = scan(sim.ip, ports(&sim), &request(300, ScanColor::Color), &dir.0, &ctx).await.unwrap().remove(0);
        assert_eq!((page.dpi, page.width, page.height), (300, 2480, 3437));
    }
}

#[tokio::test]
async fn a_small_pdf_is_much_smaller_and_keeps_paper_size_and_turn() {
    let dir = Dir::new("small");
    // A page with grain, as a scan has it, turned by its tag.
    let (w, h) = (1240u32, 1754u32);
    let mut seed = 7u32;
    let pixels: Vec<u8> = (0..w * h * 3)
        .map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            190 + (seed >> 27) as u8
        })
        .collect();
    let mut jpeg = Vec::new();
    jpeg_encoder::Encoder::new(&mut jpeg, 88).encode(&pixels, w as u16, h as u16, jpeg_encoder::ColorType::Rgb).unwrap();
    let path = dir.0.join("page.jpg");
    std::fs::write(&path, &jpeg).unwrap();
    let page = ScannedPage { id: "p".into(), path, width: w, height: h, dpi: 600, bytes: jpeg.len() as u64 };
    let mut boxes = Vec::new();
    let mut sizes = Vec::new();
    for format in [ExportFormat::Pdf, ExportFormat::PdfSmall] {
        let dest = dir.0.join(format!("{format:?}.pdf"));
        export_pages(&[page.clone(), page.clone()], format, &dest).await.unwrap();
        let data = std::fs::read(&dest).unwrap();
        let text = String::from_utf8_lossy(&data);
        let from = text.find("/MediaBox").unwrap();
        boxes.push(text[from..from + 40].to_string());
        assert!(text.contains("/Count 2"));
        if format == ExportFormat::PdfSmall {
            assert!(text.contains("/Width 310/Height 439"), "150 dpi");
        }
        sizes.push(data.len());
    }
    assert_eq!(boxes[0], boxes[1]);
    assert!(sizes[1] * 8 < sizes[0], "{sizes:?}");
}
