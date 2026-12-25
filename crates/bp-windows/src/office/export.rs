//! From a document to a PDF: finding Office, the threads, and the private copy it works on.
use super::app::{self, App};
use super::process::Suspect;
use super::watch::{Limits, Watch};
use super::{copy_name, is_encrypted, plain_path, program_path, Program};
use crate::com::{on_thread, registry_text, Apartment};
use bp_types::*;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;
use tokio::sync::oneshot;
use windows::core::{GUID, HSTRING};
use windows::Win32::System::Com::{CLSIDFromString, CoCreateInstance, IDispatch, CLSCTX_LOCAL_SERVER};
use windows::Win32::System::Registry::{HKEY_CLASSES_ROOT, REG_ROUTINE_FLAGS, RRF_SUBKEY_WOW6432KEY, RRF_SUBKEY_WOW6464KEY};

const LIMITS: Limits = Limits { start: Duration::from_secs(30), total: Duration::from_secs(60), grace: Duration::from_secs(10) };

/// An Office that cannot be used, for example because it was never activated, would cost every
/// document its start-up time. After this many points in a row it is left alone until the next
/// start of the app. A failed start counts double.
const GIVE_UP: u32 = 4;
static FAILURES: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];

pub fn available(kind: DocumentKind) -> bool {
    Program::for_kind(kind).is_some_and(|p| class_of(p).is_some() && FAILURES[p as usize].load(Ordering::Relaxed) < GIVE_UP)
}

/// The COM class of an installed program.
fn class_of(program: Program) -> Option<GUID> {
    static FOUND: [OnceLock<Option<GUID>>; 3] = [const { OnceLock::new() }; 3];
    *FOUND[program as usize].get_or_init(|| {
        let class = registry_text(HKEY_CLASSES_ROOT, &format!(r"{}\CLSID", program.prog_id()), None, REG_ROUTINE_FLAGS(0))?;
        // Office may be a 32-bit one.
        let installed = [RRF_SUBKEY_WOW6464KEY, RRF_SUBKEY_WOW6432KEY].into_iter().any(|view| {
            registry_text(HKEY_CLASSES_ROOT, &format!(r"CLSID\{class}\LocalServer32"), None, view)
                .map(|command| program_path(&command))
                .is_some_and(|path| path.file_name().is_some_and(|n| n.eq_ignore_ascii_case(program.exe())) && path.is_file())
        });
        // SAFETY: only parses the text.
        installed.then(|| unsafe { CLSIDFromString(&HSTRING::from(class)) }.ok()).flatten()
    })
}

struct Job {
    program: Program,
    source: PathBuf,
    out: PathBuf,
}

pub async fn run(src: &Path, kind: DocumentKind, out_pdf: &Path, cancel: CancellationToken) -> Result<()> {
    let found = Program::for_kind(kind).and_then(|p| Some((p, class_of(p)?)));
    let Some((program, class)) = found else {
        return Err(AppError::new(ErrorCode::NotSupportedHere, "Microsoft Office is not installed"));
    };
    // SAFETY: called on the working thread, with COM initialised.
    let create = move || unsafe { CoCreateInstance(&class, None, CLSCTX_LOCAL_SERVER) };
    let job = Job { program, source: src.to_path_buf(), out: out_pdf.to_path_buf() };
    let (result, was_ready) = run_with(job, create, cancel).await;
    let failures = &FAILURES[program as usize];
    match &result {
        Ok(()) => failures.store(0, Ordering::Relaxed),
        Err(e) if matches!(e.code, ErrorCode::Cancelled | ErrorCode::PasswordProtected | ErrorCode::FileAccess) => {}
        // The user's own PowerPoint is showing a dialog; that says nothing about the next time.
        Err(e) if e.code == ErrorCode::Busy && program == Program::PowerPoint => {}
        Err(_) => _ = failures.fetch_add(if was_ready { 1 } else { 2 }, Ordering::Relaxed),
    }
    result
}

/// Also tells whether Office got as far as answering calls.
async fn run_with(
    job: Job,
    create: impl FnOnce() -> windows::core::Result<IDispatch> + Send + 'static,
    cancel: CancellationToken,
) -> (Result<()>, bool) {
    let (answer, result) = oneshot::channel();
    let watch = Watch::new(answer);
    let _stop = watch.stop_on_drop();
    let program = job.program;

    let working = watch.clone();
    let threads = on_thread("office", move || {
        if let Err(e) = convert(&job, create, &working) {
            working.fail(e);
        }
        // Not reached after a panic: then the supervisor cleans up when time is over.
        working.finish();
    })
    .and_then(|_| {
        let supervising = watch.clone();
        on_thread("office-supervisor", move || supervising.supervise(&LIMITS, |suspect: Suspect| suspect.end(program.exe())))
    });
    if let Err(e) = threads {
        return (Err(e), false);
    }
    let result = tokio::select! {
        r = result => r.unwrap_or_else(|_| Err(AppError::new(ErrorCode::Internal, "the Office thread died"))),
        _ = cancel.cancelled() => Err(AppError::cancelled()),
    };
    (result, watch.is_ready())
}

/// Runs on its own thread, and goes on closing Office after the caller has its answer.
fn convert(job: &Job, create: impl FnOnce() -> windows::core::Result<IDispatch>, watch: &Watch<Suspect>) -> Result<()> {
    // One start at a time keeps it clear which process belongs to whom. PowerPoint only runs once,
    // so there the next document waits until this one is completely done.
    static STARTING: [Mutex<()>; 3] = [const { Mutex::new(()) }; 3];
    let mut turn = Some(STARTING[job.program as usize].lock().unwrap_or_else(PoisonError::into_inner));
    watch.check()?;

    let folder = Folder::create(&job.out)?;
    let source = folder.path.join(copy_name(&job.source, job.program));
    let pdf = folder.path.join("out.pdf");
    // A copy: Office never locks the user's file, leaves no lock file next to it, and never meets a
    // document that is already open. It keeps the mark of the web, so that Office applies the
    // user's own rules for downloaded files; a refusal ends up in the built-in converter.
    fs::copy(&job.source, &source).map_err(|e| file_error("cannot copy the document", &e))?;
    let _ = make_writable(&source);
    let encrypted = is_protected(&source).map_err(|e| file_error("cannot read the document", &e))?;
    let protected = || AppError::new(ErrorCode::PasswordProtected, "encrypted Office document");
    // Excel tells better itself: some encrypted workbooks open without a password.
    if encrypted && job.program != Program::Excel {
        return Err(protected());
    }

    let check = || watch.check();
    let calls = app::calls(&check);
    let result = {
        let _com = Apartment::enter()?;
        let app = App::start(job.program, create, &calls, watch)?;
        if job.program != Program::PowerPoint {
            turn.take();
        }
        let result = app
            .prepare()
            .inspect(|()| watch.set_ready())
            .and_then(|()| {
                app.export(&source, &pdf).map_err(|e| if encrypted && e.code != ErrorCode::Cancelled { protected() } else { e })
            })
            .and_then(|()| watch.deliver(|| publish(&pdf, &job.out)));
        if let Err(e) = &result {
            watch.fail(e.clone());
        }
        app.finish(&folder.name, watch);
        result
        // All references to Office are gone before COM is.
    };
    // Longer than the grace period: by then the process has quit or the supervisor has decided.
    if let Some(process) = watch.with_process(|p| if let Suspect::Started(s) = p { s.waiter() } else { None }).flatten() {
        process.wait(LIMITS.grace + Duration::from_secs(5));
    }
    result
}

fn publish(pdf: &Path, out: &Path) -> Result<()> {
    let mut head = [0; 5];
    fs::File::open(pdf)
        .and_then(|mut f| f.read_exact(&mut head))
        .map_err(|e| AppError::new(ErrorCode::Internal, format!("Office wrote no PDF: {e}")))?;
    if &head != b"%PDF-" {
        return Err(AppError::new(ErrorCode::Internal, "Office wrote something other than a PDF"));
    }
    fs::rename(pdf, out).map_err(|e| file_error("cannot store the PDF", &e))
}

fn is_protected(path: &Path) -> std::io::Result<bool> {
    let mut file = fs::File::open(path)?;
    let mut data = Vec::new();
    // Only the old container format is worth reading as a whole.
    (&mut file).take(8).read_to_end(&mut data)?;
    if data.starts_with(&[0xD0, 0xCF, 0x11, 0xE0]) {
        file.take(256 << 20).read_to_end(&mut data)?;
    }
    Ok(is_encrypted(&data))
}

/// The copy inherits "read-only", with which it could not be deleted.
#[allow(clippy::permissions_set_readonly_false)] // Windows only: this clears one attribute.
fn make_writable(path: &Path) -> std::io::Result<()> {
    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_readonly(false);
    fs::set_permissions(path, permissions)
}

fn file_error(what: &str, e: &std::io::Error) -> AppError {
    AppError::new(ErrorCode::FileAccess, format!("{what}: {e}"))
}

/// A folder of our own next to the result, removed when dropped.
struct Folder {
    path: PathBuf,
    /// Unique, to recognise our documents by.
    name: String,
}

impl Folder {
    fn create(out: &Path) -> Result<Self> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!("office-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let parent = std::path::absolute(out).map_err(|e| file_error("bad output path", &e))?;
        let path = plain_path(parent.parent().unwrap_or(&parent)).join(&name);
        fs::create_dir_all(&path).map_err(|e| file_error("cannot create a working folder", &e))?;
        Ok(Self { path, name })
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        // Office or a virus scanner may hold a file for a moment longer.
        for _ in 0..10 {
            if fs::remove_dir_all(&self.path).is_ok() || !self.path.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::fake::Fake;
    use super::*;
    use std::sync::Arc;
    use std::time::Instant;

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
    }

    fn office_processes() -> usize {
        let ours = [Program::Word, Program::PowerPoint, Program::Excel].map(Program::exe);
        super::super::process::list().iter().filter(|p| ours.contains(&p.exe.as_str())).count()
    }

    #[test]
    #[ignore = "needs Windows; run by the Windows CI job"]
    fn asking_for_office_is_fast() {
        let begun = Instant::now();
        let first = [DocumentKind::Word, DocumentKind::PowerPoint, DocumentKind::Excel].map(available);
        // Reads the registry three times; the allowance is for a cold disk.
        assert!(begun.elapsed() < Duration::from_millis(50), "{:?}", begun.elapsed());
        let begun = Instant::now();
        assert_eq!([DocumentKind::Word, DocumentKind::PowerPoint, DocumentKind::Excel].map(available), first);
        assert!(begun.elapsed() < Duration::from_millis(1));
        println!("Word, PowerPoint, Excel installed: {first:?}");
    }

    /// Without Office this checks the refusal, with Office a real export.
    #[test]
    #[ignore = "needs Windows; run by the Windows CI job"]
    fn exports_with_office_or_says_that_there_is_none() {
        let dir = std::env::temp_dir().join(format!("bp-office-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let before = office_processes();
        let samples = [
            (DocumentKind::Word, "測試 [1].rtf", r"{\rtf1\ansi Hello from Word\par}"),
            (DocumentKind::Excel, "測試 [1].csv", "a,b\r\n1,2\r\n"),
        ];
        for (kind, name, content) in samples {
            let (source, out) = (dir.join(name), dir.join("result.pdf"));
            fs::write(&source, content).unwrap();
            let begun = Instant::now();
            let result = runtime().block_on(run(&source, kind, &out, CancellationToken::new()));
            if available(kind) {
                result.unwrap();
                println!("{kind:?}: {:?}", begun.elapsed());
                assert!(fs::read(&out).unwrap().starts_with(b"%PDF-"));
                fs::remove_file(&out).unwrap();
            } else {
                assert_eq!(result.unwrap_err().code, ErrorCode::NotSupportedHere);
                assert!(begun.elapsed() < Duration::from_millis(200));
            }
            assert_eq!(fs::read_to_string(&source).unwrap(), content);
        }
        let begun = Instant::now();
        while office_processes() > before && begun.elapsed() < Duration::from_secs(15) {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(office_processes(), before, "an Office was left behind");
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A folder with a document in it.
    struct Desk(PathBuf);

    impl Desk {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("bp-office-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            fs::write(path.join("季報 [2].docx"), b"PK\x03\x04 content").unwrap();
            Self(path)
        }
        fn job(&self, program: Program) -> Job {
            Job { program, source: self.0.join("季報 [2].docx"), out: self.0.join("out.pdf") }
        }
        /// File names, once the working folder is gone.
        fn files(&self) -> Vec<String> {
            let list = || {
                let mut names: Vec<_> =
                    fs::read_dir(&self.0).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
                names.sort();
                names
            };
            let begun = Instant::now();
            while list().iter().any(|n| n.starts_with("office-")) && begun.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(20));
            }
            list()
        }
    }

    impl Drop for Desk {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn export(desk: &Desk, program: Program, office: &Arc<Fake>) -> Result<()> {
        let office = office.clone();
        let result =
            runtime().block_on(run_with(desk.job(program), move || Ok(office.application()), CancellationToken::new())).0;
        desk.files();
        result
    }

    #[test]
    #[ignore = "needs Windows; run by the Windows CI job"]
    fn word_opens_a_protected_copy_and_closes_again() {
        let desk = Desk::new("word");
        let office = Fake::new();
        office.set("UpdateLinksAtOpen", -1);
        export(&desk, Program::Word, &office).unwrap();
        assert_eq!(desk.files(), ["out.pdf", "季報 [2].docx"]);
        assert!(fs::read(desk.0.join("out.pdf")).unwrap().starts_with(b"%PDF-"));

        let log = office.log();
        let at = |what: &str| log.iter().position(|l| l.starts_with(what)).unwrap_or_else(|| panic!("no {what} in {log:#?}"));
        let open = &log[at("Open")];
        for argument in ["ReadOnly=-1", "AddToRecentFiles=0", "ConfirmConversions=0", "Visible=0", "PasswordDocument=Velvet"] {
            assert!(open.contains(argument), "{open}");
        }
        assert!(open.contains(r"\office-") && open.contains(r"\季報 _2_.docx"), "{open}");
        // Before the document: no macros, no questions, no links. The user's option returns.
        assert!(at("AutomationSecurity=3") < at("Open") && at("DisplayAlerts=0") < at("Open"));
        assert!(at("UpdateLinksAtOpen=0") < at("Open") && at("Open") < at("UpdateLinksAtOpen=-1"));
        assert!(log[at("ExportAsFixedFormat")].contains("ExportFormat=17"));
        assert!(at("ExportAsFixedFormat") < at("Close SaveChanges=0"));
        assert_eq!(log.last().unwrap(), "Quit SaveChanges=0");
        assert!(!log.iter().any(|l| l.starts_with("Visible=")));
    }

    #[test]
    #[ignore = "needs Windows; run by the Windows CI job"]
    fn excel_and_powerpoint_export_in_their_own_way() {
        let desk = Desk::new("others");
        let office = Fake::new();
        export(&desk, Program::Excel, &office).unwrap();
        let log = office.log().join("\n");
        for part in
            ["UpdateLinks=0", "ReadOnly=-1", "AddToMru=0", "\nExportAsFixedFormat Type=0", "\nClose SaveChanges=0", "\nQuit"]
        {
            assert!(log.contains(part), "no {part} in {log}");
        }
        let office = Fake::new();
        export(&desk, Program::PowerPoint, &office).unwrap();
        let log = office.log().join("\n");
        for part in ["DisplayAlerts=1", "WithWindow=0", "\nSaveAs", "FileFormat=32", "\nSaved=-1\nClose", "\nQuit"] {
            assert!(log.contains(part), "no {part} in {log}");
        }
    }

    #[test]
    #[ignore = "needs Windows; run by the Windows CI job"]
    fn waits_for_a_busy_office() {
        let desk = Desk::new("busy");
        let office = Fake::new();
        office.reject_next(5);
        export(&desk, Program::Word, &office).unwrap();
        assert_eq!(office.log().last().unwrap(), "Quit SaveChanges=0");
    }

    #[test]
    #[ignore = "needs Windows; run by the Windows CI job"]
    fn a_failure_still_closes_office() {
        let desk = Desk::new("failure");
        for method in ["AutomationSecurity", "Open", "ExportAsFixedFormat"] {
            let office = Fake::new();
            office.fail(method);
            let error = export(&desk, Program::Word, &office).unwrap_err();
            assert_eq!(error.code, ErrorCode::Internal);
            assert!(error.detail.contains(&format!("{method}: 0x800a03ec Fake it broke")), "{error}");
            let log = office.log();
            assert_eq!(log.last().unwrap(), "Quit SaveChanges=0");
            assert_eq!(log.iter().any(|l| l.starts_with("Open")), method == "ExportAsFixedFormat", "{log:?}");
        }
        assert_eq!(desk.files(), ["季報 [2].docx"]);

        let missing = || Err(windows::Win32::Foundation::REGDB_E_CLASSNOTREG.into());
        let (result, ready) = runtime().block_on(run_with(desk.job(Program::Word), missing, CancellationToken::new()));
        assert_eq!((result.unwrap_err().code, ready), (ErrorCode::NotSupportedHere, false));
        assert_eq!(desk.files(), ["季報 [2].docx"]);
    }

    #[test]
    #[ignore = "needs Windows; run by the Windows CI job"]
    fn a_document_of_the_user_keeps_office_open() {
        let desk = Desk::new("user");
        let office = Fake::new();
        office.user_opens(r"C:\Users\me\letter.docx");
        export(&desk, Program::Word, &office).unwrap();
        let log = office.log();
        assert!(!log.iter().any(|l| l.starts_with("Quit")), "{log:?}");
        assert_eq!(log.last().unwrap(), "Visible=-1");
        assert!(log.contains(&"DisplayAlerts=-1".into()) && log.contains(&"ScreenUpdating=-1".into()));
        assert_eq!(office.documents(), [r"C:\Users\me\letter.docx"]);
    }

    /// Not a test, but what a copy of this program does while it poses as PowerPoint.
    #[test]
    #[ignore = "needs Windows; run by the Windows CI job"]
    fn pose() {
        if std::env::var_os("BP_POSE").is_some() {
            std::thread::sleep(Duration::from_secs(60));
        }
    }

    #[test]
    #[ignore = "needs Windows; run by the Windows CI job"]
    fn a_running_powerpoint_is_left_as_it_was() {
        let desk = Desk::new("running");
        let program = desk.0.join("POWERPNT.EXE");
        fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        let mut running = std::process::Command::new(&program)
            .args(["--ignored", "--exact", "office::export::tests::pose"])
            .env("BP_POSE", "1")
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();

        let office = Fake::new();
        office.set("AutomationSecurity", 1);
        office.set("DisplayAlerts", 2);
        office.set("Visible", -1);
        office.user_opens(r"C:\talk.pptx");
        let result = export(&desk, Program::PowerPoint, &office);
        let still_running = running.try_wait().unwrap().is_none();
        running.kill().unwrap();
        running.wait().unwrap();

        result.unwrap();
        assert!(still_running);
        let log = office.log();
        assert!(!log.iter().any(|l| l.starts_with("Quit") || l.starts_with("Visible=")), "{log:?}");
        assert_eq!((office.get("AutomationSecurity"), office.get("DisplayAlerts")), (1, 2));
        assert_eq!(office.documents(), [r"C:\talk.pptx"]);
    }

    #[test]
    #[ignore = "needs Windows; run by the Windows CI job"]
    fn cancelling_returns_at_once_and_closes_in_the_background() {
        let desk = Desk::new("cancel");
        let office = Fake::new();
        office.block_in("ExportAsFixedFormat", Duration::from_millis(1200));
        let cancel = CancellationToken::new();
        let (application, trigger) = (office.clone(), cancel.clone());
        let waited = runtime().block_on(async {
            let create = move || Ok(application.application());
            let job = tokio::spawn(run_with(desk.job(Program::Word), create, cancel));
            while !office.log().iter().any(|l| l.starts_with("Export")) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let begun = Instant::now();
            trigger.cancel();
            assert_eq!(job.await.unwrap().0.unwrap_err().code, ErrorCode::Cancelled);
            begun.elapsed()
        });
        assert!(waited < Duration::from_millis(300), "{waited:?}");
        assert!(!office.log().iter().any(|l| l.starts_with("Quit")));
        // The PDF that Office still produced is thrown away.
        assert_eq!(desk.files(), ["季報 [2].docx"]);
        assert_eq!(office.log().last().unwrap(), "Quit SaveChanges=0");
    }

    #[test]
    #[ignore = "needs Windows; run by the Windows CI job"]
    fn protected_documents_never_reach_a_program_that_would_ask() {
        let desk = Desk::new("protected");
        let mut data = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
        data.resize(1024, 0);
        data.extend("EncryptedPackage".encode_utf16().flat_map(u16::to_le_bytes));
        data.resize(2048, 0);
        fs::write(desk.job(Program::Word).source, data).unwrap();
        for program in [Program::Word, Program::PowerPoint] {
            let office = Fake::new();
            assert_eq!(export(&desk, program, &office).unwrap_err().code, ErrorCode::PasswordProtected);
            assert!(office.log().is_empty());
        }
        // Excel gets to try, and its failure is explained.
        let office = Fake::new();
        export(&desk, Program::Excel, &office).unwrap();
        office.fail("Open");
        assert_eq!(export(&desk, Program::Excel, &office).unwrap_err().code, ErrorCode::PasswordProtected);
    }

    /// Read-only and marked as downloaded, like many attachments.
    #[test]
    #[ignore = "needs Windows; run by the Windows CI job"]
    fn the_copy_of_a_read_only_download_is_removed_too() {
        let desk = Desk::new("download");
        let source = desk.job(Program::Word).source;
        // The mark is a second stream of the file. Without support for it there is nothing to check.
        let marked = fs::write(format!("{}:Zone.Identifier", source.display()), "[ZoneTransfer]\r\nZoneId=3\r\n").is_ok()
            && desk.files().len() == 1;
        let office = Fake::new();
        let mut permissions = fs::metadata(&source).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&source, permissions).unwrap();
        let result = export(&desk, Program::Word, &office);
        assert_eq!(office.log().contains(&"(downloaded)".into()), marked);
        assert!(fs::metadata(&source).unwrap().permissions().readonly());
        make_writable(&source).unwrap();
        result.unwrap();
        assert!(!desk.files().iter().any(|n| n.starts_with("office-")), "{:?}", desk.files());
    }
}
