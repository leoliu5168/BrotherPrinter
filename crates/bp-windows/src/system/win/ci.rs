//! Tests that change Windows: they create a port and queues, restart the spooler and delete
//! everything again. For a disposable CI machine with admin rights and no printer.
//!
//! They cannot run by accident: each is `#[ignore]`d, and refuses to start unless the environment
//! says both that this is a CI machine and that changing it is wanted.
//!
//! ```text
//! set SWIFTPRINT_SYSTEM_TESTS=change-this-machine      (GITHUB_ACTIONS=true is set by GitHub)
//! cargo test -p bp-windows -- --ignored --test-threads=1 system
//! ```
use super::super::inf::Arch;
use super::super::model::{Link, Model, Queue, DEFAULT_MODEL};
use super::super::task::{Note, Report, Setup, Source, Task};
use super::*;
use bp_types::*;
use std::net::Ipv4Addr;
use tokio::sync::mpsc;

/// Comes with every Windows and prints nothing anywhere.
const DRIVER: &str = "Generic / Text Only";
pub const PORT: &str = "SwiftPrint-CITEST";
const NEW_PORT: &str = "SwiftPrint-CITEST2";
/// Addresses reserved for documentation: no machine ever answers there.
pub const OLD: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 10);
pub const NEW: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 20);

/// Deletes what a test made, also when it fails half-way.
pub struct Cleanup(&'static str);

impl Cleanup {
    pub fn start(queue: &'static str) -> Self {
        let on = |name: &str, value: &str| std::env::var(name).is_ok_and(|v| v == value);
        assert!(
            on("GITHUB_ACTIONS", "true") && on("SWIFTPRINT_SYSTEM_TESTS", "change-this-machine"),
            "refused: this test changes the printers of the PC it runs on and is for CI machines only"
        );
        assert!(trust::is_elevated(), "needs admin rights");
        let cleanup = Self(queue);
        cleanup.run();
        cleanup
    }
    fn run(&self) {
        let _ = spooler::purge(self.0);
        let _ = spooler::delete_queue(self.0);
        for port in [PORT, NEW_PORT, "IP_192.0.2.10"] {
            let _ = spooler::delete_port(port);
        }
        // A CI machine has no Brother driver of its own, so one that is there comes from a test.
        while let Ok(Some((_, name))) = driver::installed(&model()) {
            let inf = spooler::driver_inf(&name, arch()).ok().flatten();
            if !remove_driver(&name, inf.as_deref()) {
                break;
            }
        }
    }
}

/// The spooler lets go of a driver some time after its last queue.
fn remove_driver(name: &str, inf: Option<&Path>) -> bool {
    let mut last = None;
    for _ in 0..30 {
        match spooler::delete_driver(name, inf, arch()) {
            Ok(()) => return true,
            Err(e) => last = Some(e),
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    println!("{name} stays: {last:?}");
    false
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        self.run();
    }
}

pub fn model() -> Model {
    Model::of_printer(DEFAULT_MODEL)
}

pub fn text_driver() -> spooler::DriverInfo {
    let find = || spooler::drivers(arch()).unwrap().into_iter().find(|d| d.name == DRIVER);
    find().unwrap_or_else(|| {
        spooler::install_driver(None, DRIVER, arch()).expect("install the text driver that comes with Windows");
        find().expect("driver is listed after installing it")
    })
}

pub fn get(queue: &str) -> Queue {
    spooler::queue(queue).unwrap().expect("queue exists")
}

pub fn tcp(ip: Ipv4Addr) -> Link {
    Link::Tcp { host: ip.to_string(), port: 9100, snmp: false }
}

pub fn printer(ip: Ipv4Addr) -> Printer {
    Printer {
        id: "citest".into(),
        name: "Brother DCP-1610W".into(),
        model: "DCP-1610W".into(),
        ip: ip.into(),
        mac: Some("CI:TE:ST".into()),
        serial: None,
        can_print: true,
        can_scan: true,
        source: DiscoverySource::Manual,
    }
}

/// Puts a document into the queue without printing it anywhere.
fn add_job(queue: &str) {
    use windows::core::PWSTR;
    use windows::Win32::Graphics::Printing::*;
    let (name, title, kind) = (Wide::new(queue), Wide::new("SwiftPrint CI"), Wide::new("RAW"));
    let mut handle = PRINTER_HANDLE::default();
    unsafe {
        OpenPrinterW(name.ptr(), &mut handle, None).unwrap();
        let info = DOC_INFO_1W { pDocName: title.as_pwstr(), pOutputFile: PWSTR::null(), pDatatype: kind.as_pwstr() };
        assert_ne!(StartDocPrinterW(handle, 1, &info), 0);
        let mut written = 0;
        assert!(WritePrinter(handle, b"test".as_ptr().cast(), 4, &mut written).as_bool());
        assert!(EndDocPrinter(handle).as_bool());
        ClosePrinter(handle).unwrap();
    }
}

#[test]
#[ignore = "changes the printers of this PC; for CI only"]
fn system_port_queue_repair_and_jobs() {
    const QUEUE: &str = "SwiftPrint CI Test";
    let _cleanup = Cleanup::start(QUEUE);
    let driver = text_driver();

    // A port and a queue on the old address.
    spooler::set_tcp_port(PORT, OLD).unwrap();
    spooler::add_queue(QUEUE, PORT, &driver).unwrap();
    let queue = get(QUEUE);
    assert_eq!((queue.link.clone(), queue.driver.as_str()), (tcp(OLD), DRIVER));
    assert!(queue.is_wired_to(OLD) && !queue.is_wired_to(NEW) && queue.accepts_jobs());
    // The registry and the port monitor tell the same.
    assert_eq!(spooler::ask_monitor(PORT).unwrap(), queue.link);

    // The printer has moved: the port follows, name and port stay.
    repair::reconnect(&queue, &model(), NEW, NEW_PORT).unwrap();
    let queue = get(QUEUE);
    assert_eq!((queue.link.clone(), queue.port.as_str()), (tcp(NEW), PORT));
    // Doing it again changes nothing and is no error.
    repair::reconnect(&queue, &model(), NEW, NEW_PORT).unwrap();

    // "Use printer offline" and "Pause" are both taken back.
    spooler::set_work_offline(QUEUE).unwrap();
    spooler::pause(QUEUE).unwrap();
    let off = get(QUEUE);
    assert!(off.work_offline && off.paused() && !off.accepts_jobs());
    // Jobs wait in the paused queue and are cleared by the elevated operation.
    add_job(QUEUE);
    add_job(QUEUE);
    assert_eq!(spooler::jobs(QUEUE).unwrap().len(), 2);
    repair::clear_jobs(QUEUE).unwrap();
    assert!(spooler::jobs(QUEUE).unwrap().is_empty());
    // One's own jobs can also be deleted one by one, without managing the printer.
    add_job(QUEUE);
    let jobs = spooler::jobs(QUEUE).unwrap();
    assert!(jobs[0].age_secs < 600, "job age is counted in UTC: {jobs:?}");
    spooler::delete_jobs(QUEUE, &jobs).unwrap();
    repair::reconnect(&off, &model(), NEW, NEW_PORT).unwrap();
    assert!(get(QUEUE).accepts_jobs());

    // A port called after another address is replaced instead of changed.
    spooler::set_tcp_port("IP_192.0.2.10", OLD).unwrap();
    spooler::rewire(QUEUE, "IP_192.0.2.10", None).unwrap();
    repair::reconnect(&get(QUEUE), &model(), NEW, NEW_PORT).unwrap();
    assert_eq!((get(QUEUE).port.as_str(), get(QUEUE).link), (NEW_PORT, tcp(NEW)));
}

#[test]
#[ignore = "changes the printers of this PC; for CI only"]
fn system_elevated_side_refuses_foreign_queues() {
    const QUEUE: &str = "SwiftPrint CI Foreign";
    let _cleanup = Cleanup::start(QUEUE);
    spooler::set_tcp_port(PORT, OLD).unwrap();
    spooler::add_queue(QUEUE, PORT, &text_driver()).unwrap();
    let mut quiet = |_: Report| Ok(());
    let queue = String::from(QUEUE);
    // Not a Brother driver: no matter what the caller claims, the queue is left alone.
    let port = NEW_PORT.to_string();
    let reconnect = Task::Reconnect { queue: queue.clone(), model: model(), ip: OLD, port };
    let clear = Task::ClearQueue { queue, model: model(), ip: OLD };
    for task in [reconnect, clear] {
        assert_eq!(repair::perform(&task, &mut quiet).unwrap_err().code, ErrorCode::Internal);
    }
    assert_eq!(get(QUEUE).link, tcp(OLD));
}

#[test]
#[ignore = "changes the printers of this PC; for CI only"]
fn system_spooler_restart_and_checks() {
    const QUEUE: &str = "SwiftPrint CI Checks";
    let _cleanup = Cleanup::start(QUEUE);
    let mut quiet = |_: Report| Ok(());
    repair::perform(&Task::RestartSpooler, &mut quiet).unwrap();
    assert!(service::is_running().unwrap());

    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let check = || {
        let (tx, mut rx) = mpsc::channel(32);
        let start = std::time::Instant::now();
        runtime.block_on(system_checks(Some(printer(NEW)), tx, CancellationToken::new()));
        assert!(start.elapsed() < Duration::from_millis(3500), "took {:?}", start.elapsed());
        let mut results = std::collections::HashMap::new();
        while let Ok(result) = rx.try_recv() {
            results.insert(result.id, result);
        }
        assert_eq!(results.len(), 5);
        assert!(results.values().all(|r| r.outcome != CheckOutcome::Running));
        results
    };
    // A CI machine has neither the driver nor the queue nor a scanner.
    let results = check();
    assert_eq!(results[&CheckId::Spooler].outcome, CheckOutcome::Pass, "{results:?}");
    assert_eq!(results[&CheckId::Driver].fix, Some(FixId::RunSetup));
    assert_eq!(results[&CheckId::Queue].fix, Some(FixId::RunSetup));
    assert_eq!(results[&CheckId::ScannerDriver].outcome, CheckOutcome::Warn);

    // The public way to repair it, from "stopped" to "running".
    service::restart(|| {
        let results = check();
        assert_eq!(results[&CheckId::Spooler].fix, Some(FixId::RestartSpooler), "{results:?}");
        assert_eq!(results[&CheckId::Queue].outcome, CheckOutcome::Skipped);
        Ok(())
    })
    .unwrap();
    runtime.block_on(apply_fix(FixId::RestartSpooler, None)).unwrap();
    assert!(service::is_running().unwrap());
}

#[test]
#[ignore = "changes the printers of this PC; for CI only"]
fn system_elevated_side_refuses_bad_drivers() {
    let _cleanup = Cleanup::start("Brother DCP-1610W");
    // Setup must not get past the driver, and must not leave a port or queue behind.
    let mut seen = Vec::new();
    let mut tell = |report: Report| {
        seen.push(report);
        Ok(())
    };
    let setup = |source| {
        Task::Setup(Setup {
            model: model(),
            ip: NEW,
            name: "Brother DCP-1610W".into(),
            port: NEW_PORT.into(),
            driver: "Brother DCP-1610W series".into(),
            source,
            scanner: None,
        })
    };
    assert_eq!(repair::perform(&setup(Source::Installed), &mut tell).unwrap_err().code, ErrorCode::DriverMissing);
    let steps = [CheckOutcome::Running, CheckOutcome::Fail].map(|o| Report::Step(SetupStepId::InstallDriver, o, Note::None));
    assert_eq!(seen, steps);

    // An INF that claims to be Brother's but carries no trusted signature is refused.
    let folder = TempDir::new().unwrap();
    let inf = folder.0.join("fake.inf");
    std::fs::write(&inf, super::super::inf::tests::SAMPLE).unwrap();
    std::fs::write(folder.0.join("BRPRM14A.CAT"), b"not a catalog").unwrap();
    let source = Source::Package(inf.to_str().unwrap().into());
    let refused = repair::perform(&setup(source), &mut |_| Ok(())).unwrap_err();
    if arch() == Arch::X64 {
        assert_eq!(refused.code, ErrorCode::CorruptFile, "{refused}");
    }
    assert!(spooler::queue("Brother DCP-1610W").unwrap().is_none());
    assert!(spooler::drivers(arch()).unwrap().iter().all(|d| !d.name.contains("DCP-1610W")));
}

#[test]
#[ignore = "needs the signed catalogs of a full Windows; for CI only"]
fn system_trusts_windows_own_catalogs() {
    let folder = system_dir().join("CatRoot").join("{F750E6C3-38EE-11D1-85E5-00C04FC295EE}");
    let catalogs = std::fs::read_dir(folder).unwrap().flatten().map(|e| e.path());
    let mut catalogs: Vec<_> = catalogs.filter(|p| super::super::package::has_extension(p, "cat")).collect();
    // In the biggest ones the middle of the file is surely part of the signed list.
    catalogs.sort_by_key(|p| std::cmp::Reverse(p.metadata().map_or(0, |m| m.len())));
    catalogs.truncate(3);
    assert!(!catalogs.is_empty());
    let copy = TempDir::new().unwrap();
    for catalog in catalogs {
        trust::require_driver_catalog(&catalog).unwrap();
        // One changed byte in the signed list and it is worth nothing.
        let mut bytes = std::fs::read(&catalog).unwrap();
        let middle = bytes.len() / 2;
        bytes[middle] ^= 1;
        let changed = copy.0.join("changed.cat");
        std::fs::write(&changed, bytes).unwrap();
        assert!(trust::require_driver_catalog(&changed).is_err(), "{}", catalog.display());
    }
}

#[test]
#[ignore = "reads the printer drivers of a full Windows; for CI only"]
fn system_reads_windows_own_infs() {
    let folder = windows_dir().join("INF");
    let (mut printers, mut text_only) = (0, None);
    for entry in std::fs::read_dir(&folder).unwrap().flatten() {
        if super::super::package::has_extension(&entry.path(), "inf") {
            let inf = super::super::inf::Inf::parse(&super::super::inf::decode(&std::fs::read(entry.path()).unwrap()));
            if inf.is_printer() {
                printers += 1;
                let models = inf.models(this_windows());
                println!("{}: {} models", entry.file_name().display(), models.len());
                for model in models.iter().filter(|m| m.contains("Brother")) {
                    println!("  {model}");
                }
                text_only = text_only.or_else(|| models.iter().any(|m| m == DRIVER).then(|| entry.path()));
            }
        }
    }
    assert!(printers > 0);
    let stored = repair::driver_store_path(&text_only.expect("an INF with the text driver")).unwrap();
    // Windows writes the same folder as "System32" here and as "system32" there.
    let lower = |path: &Path| path.to_string_lossy().to_ascii_lowercase();
    let store = lower(&system_dir().join("DriverStore"));
    assert!(stored.is_file() && lower(&stored).starts_with(&store), "{}", stored.display());
}

// These only read, so they run with the ordinary tests on any Windows.

#[test]
fn signatures_tell_microsoft_from_nobody() {
    let signed = windows_dir().join("System32").join("drivers").join("etc").join("hosts");
    let file = trust::lock(&signed).unwrap();
    assert_eq!(trust::signer(&signed, &file).unwrap_err().code, ErrorCode::CorruptFile);
    assert!(trust::require_brother(&signed, &file).is_err());
}

/// A cabinet with uncompressed files, as small as the format allows.
fn cabinet(files: &[(&str, &[u8])]) -> Vec<u8> {
    let (mut entries, mut data) = (Vec::new(), Vec::new());
    for (name, body) in files {
        entries.extend((body.len() as u32).to_le_bytes());
        entries.extend((data.len() as u32).to_le_bytes());
        // Folder 0, 10 April 2014, midnight, no attributes.
        for field in [0u16, 34 << 9 | 4 << 5 | 10, 0, 0] {
            entries.extend(field.to_le_bytes());
        }
        entries.extend(name.as_bytes());
        entries.push(0);
        data.extend_from_slice(body);
    }
    let first_file = 36 + 8;
    let first_data = first_file + entries.len();
    let mut cab = b"MSCF\0\0\0\0".to_vec();
    for field in [(first_data + 8 + data.len()) as u32, 0, first_file as u32, 0] {
        cab.extend(field.to_le_bytes());
    }
    for field in [0x0103u16, 1, files.len() as u16, 0, 0, 0] {
        cab.extend(field.to_le_bytes());
    }
    cab.extend((first_data as u32).to_le_bytes());
    cab.extend([1, 0, 0, 0]);
    cab.extend(entries);
    // One block without a checksum.
    cab.extend([0; 4]);
    cab.extend((data.len() as u16).to_le_bytes());
    cab.extend((data.len() as u16).to_le_bytes());
    cab.extend(data);
    cab
}

#[test]
fn a_driver_comes_out_of_a_cabinet_inside_an_exe() {
    use super::super::package::tests::exe_with;
    let folder = TempDir::new().unwrap();
    let cab = cabinet(&[
        ("setup.exe", b"never touched"),
        ("32_64\\BRPRM14A.INF", super::super::inf::tests::SAMPLE.as_bytes()),
        ("32_64\\BRPRM14A.CAT", b"catalog"),
        ("..\\outside.inf", super::super::inf::tests::SAMPLE.as_bytes()),
    ]);
    let exe = folder.0.join("package.exe");
    std::fs::write(&exe, exe_with(&cab, b"signature")).unwrap();
    let dest = folder.0.join("out");
    std::fs::create_dir(&dest).unwrap();
    let mut file = trust::lock(&exe).unwrap();
    // Locked means locked: nobody can replace what is being looked at.
    assert!(std::fs::write(&exe, b"other").is_err() && std::fs::remove_file(&exe).is_err());
    let found = driver::unpack_exe(&mut file, &dest, &driver::Need::printer(&model())).unwrap();
    if arch() == Arch::X64 {
        let found = found.expect("the INF for this machine");
        assert_eq!(found.driver, "Brother DCP-1610W series");
        assert!(found.catalog.is_some() && found.inf.starts_with(dest.join("driver")));
        assert!(super::super::task::is_local_inf(found.inf.to_str().unwrap()));
    }
    assert!(!dest.join("driver").join("setup.exe").exists() && !folder.0.join("outside.inf").exists());
    // And the unsigned file itself would never have got this far.
    assert_eq!(trust::require_brother(&exe, &file).unwrap_err().code, ErrorCode::CorruptFile);
}

#[test]
fn a_hanging_call_is_given_up() {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let slow = || {
        std::thread::sleep(Duration::from_secs(2));
        Ok(())
    };
    let start = std::time::Instant::now();
    let error = runtime.block_on(capped(Duration::from_millis(50), slow)).unwrap_err();
    assert_eq!(error.code, ErrorCode::Timeout);
    assert_eq!(within(Duration::from_millis(50), slow).unwrap_err().code, ErrorCode::Timeout);
    assert!(start.elapsed() < Duration::from_secs(1));
    assert_eq!(within(Duration::from_secs(1), || Ok(7)).unwrap(), 7);
}

#[test]
fn a_finished_download_is_noticed_and_a_growing_one_is_not() {
    use std::io::Write;
    let folder = TempDir::new().unwrap();
    let (tx, mut rx) = mpsc::channel(4);
    let stop = std::sync::Arc::new(downloads::event().unwrap());
    let (dir, stopped) = (folder.0.clone(), stop.clone());
    let watcher = std::thread::spawn(move || downloads::watch(&dir, &stopped, &tx));
    std::thread::sleep(Duration::from_millis(300));

    // As a browser does it: another name while loading, then the real one. A .zip needs no signature.
    let part = folder.0.join("DCP-1610W-inst.zip.crdownload");
    let mut file = std::fs::File::create(&part).unwrap();
    file.write_all(&vec![0; 3 << 20]).unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert!(rx.try_recv().is_err());
    drop(file);
    let done = folder.0.join("DCP-1610W-inst.zip");
    std::fs::rename(&part, &done).unwrap();
    // An unsigned program with the right name is not Brother's.
    std::fs::write(folder.0.join("DCP-1610W-inst.exe"), vec![0; 3 << 20]).unwrap();
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(rx.try_recv().unwrap(), done);
    assert!(rx.try_recv().is_err());

    unsafe { windows::Win32::System::Threading::SetEvent(stop.0) }.unwrap();
    watcher.join().unwrap().unwrap();
}
