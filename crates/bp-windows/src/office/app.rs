//! One running Office program.
use super::dispatch::{Calls, Object};
use super::process::{self, Started, Suspect};
use super::watch::Watch;
use super::{started_by_com, Program};
use bp_types::{AppError, ErrorCode, Result};
use std::cell::RefCell;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::time::Duration;
use windows::core::BSTR;
use windows::Win32::System::Com::IDispatch;
use windows::Win32::System::Variant::VARIANT;

/// How long a call is repeated while Office says that it is busy, for example starting up or, in a
/// PowerPoint that is the user's, showing a dialog.
const PATIENCE: Duration = Duration::from_secs(10);
/// Our presentation must not stay open in the user's PowerPoint, however long their dialog does.
const PATIENCE_TO_CLOSE: Duration = Duration::from_secs(600);

/// Not a secret: a protected file has to fail instead of asking somebody at a hidden window. This
/// is the password Excel itself tries first, for workbooks that are only protected against changes.
const NO_PASSWORD: &str = "VelvetSweatshop";

const DISABLE_MACROS: i32 = 3;
const YES: i32 = -1;
const NO: i32 = 0;

pub struct App<'a> {
    app: Object<'a>,
    calls: &'a Calls<'a>,
    program: Program,
    /// Started by us, as opposed to a PowerPoint that the user already had running.
    ours: bool,
    /// Settings of the user's own PowerPoint, to put back.
    settings: RefCell<Vec<(&'static str, i32)>>,
    document: RefCell<Option<Object<'a>>>,
}

impl<'a> App<'a> {
    /// `create` asks COM for the application object.
    pub fn start(
        program: Program,
        create: impl FnOnce() -> windows::core::Result<IDispatch>,
        calls: &'a Calls<'a>,
        watch: &Watch<Suspect>,
    ) -> Result<Self> {
        let exe = program.exe();
        let before = process::list();
        let running = before.iter().any(|p| p.exe == exe);
        // Word and Excel start a new instance for everyone who asks, PowerPoint never does.
        let ours = program != Program::PowerPoint || !running;
        watch.check()?;
        if ours {
            watch.set_process(Some(Suspect::Starting(before.clone())));
        }
        let dispatch = create().map_err(|e| AppError::new(ErrorCode::NotSupportedHere, format!("{exe} did not start: {e}")))?;
        let app = Object::new(dispatch, calls);
        if ours {
            // The window tells for certain, but Word does not reveal its own.
            let window = match program {
                Program::Word => None,
                Program::PowerPoint => app.number("HWND").ok(),
                Program::Excel => app.number("Hwnd").ok(),
            };
            let id = window
                .and_then(process::of_window)
                .filter(|id| !before.iter().any(|p| p.id == *id))
                .or_else(|| started_by_com(&before, &process::list(), exe));
            watch.set_process(id.and_then(|id| Started::open(id, exe)).map(Suspect::Started));
        }
        Ok(Self { app, calls, program, ours, settings: RefCell::default(), document: RefCell::default() })
    }

    /// Everything that must hold before a document may be opened.
    pub fn prepare(&self) -> Result<()> {
        // Must succeed: this is what keeps macros in the document from running.
        self.set("AutomationSecurity", DISABLE_MACROS)?;
        match self.program {
            Program::Word | Program::Excel => self.set("DisplayAlerts", NO)?,
            Program::PowerPoint => self.set("DisplayAlerts", 1)?,
        }
        if self.program != Program::PowerPoint {
            let _ = self.app.put("ScreenUpdating", false);
        }
        if self.program == Program::Excel {
            let _ = self.app.put("EnableEvents", false);
        }
        Ok(())
    }

    fn set(&self, name: &'static str, value: i32) -> Result<()> {
        if !self.ours {
            let old = self.app.number(name)?;
            self.settings.borrow_mut().push((name, old));
        }
        self.app.put(name, value)
    }

    fn restore_settings(&self) {
        for (name, old) in self.settings.borrow_mut().drain(..) {
            let _ = self.app.put(name, old);
        }
    }

    pub fn export(&self, source: &Path, pdf: &Path) -> Result<()> {
        match self.program {
            Program::Word => self.export_word(source, pdf),
            Program::Excel => self.export_excel(source, pdf),
            Program::PowerPoint => self.export_powerpoint(source, pdf),
        }
    }

    fn export_word(&self, source: &Path, pdf: &Path) -> Result<()> {
        // Only an option of the program can keep Word from updating links, so it is put back at
        // once: Word saves its options.
        let options = self.app.object("Options", None)?;
        let updates_links = options.number("UpdateLinksAtOpen").is_ok_and(|v| v != 0);
        if updates_links {
            options.put("UpdateLinksAtOpen", false)?;
        }
        let document = self.app.object("Documents", None)?.open(
            "Open",
            &[
                ("FileName", path(source)),
                ("ConfirmConversions", false.into()),
                ("ReadOnly", true.into()),
                ("AddToRecentFiles", false.into()),
                ("PasswordDocument", NO_PASSWORD.into()),
                ("PasswordTemplate", NO_PASSWORD.into()),
                ("WritePasswordDocument", NO_PASSWORD.into()),
                ("Visible", false.into()),
                ("OpenAndRepair", false.into()),
                ("NoEncodingDialog", true.into()),
            ],
        );
        if updates_links {
            let _ = options.put("UpdateLinksAtOpen", true);
        }
        self.keep(document?).call(
            "ExportAsFixedFormat",
            &[
                ("OutputFileName", path(pdf)),
                ("ExportFormat", 17.into()),
                ("OpenAfterExport", false.into()),
                // For print, all pages, without comments and tracked changes.
                ("OptimizeFor", 0.into()),
                ("Range", 0.into()),
                ("Item", 0.into()),
            ],
        )?;
        Ok(())
    }

    fn export_excel(&self, source: &Path, pdf: &Path) -> Result<()> {
        let workbook = self.app.object("Workbooks", None)?.open(
            "Open",
            &[
                ("Filename", path(source)),
                ("UpdateLinks", 0.into()),
                ("ReadOnly", true.into()),
                ("Password", NO_PASSWORD.into()),
                ("WriteResPassword", NO_PASSWORD.into()),
                ("IgnoreReadOnlyRecommended", true.into()),
                ("Notify", false.into()),
                ("AddToMru", false.into()),
            ],
        );
        self.keep(workbook?).call(
            "ExportAsFixedFormat",
            &[
                ("Type", 0.into()),
                ("Filename", path(pdf)),
                ("Quality", 0.into()),
                ("IgnorePrintAreas", false.into()),
                ("OpenAfterPublish", false.into()),
            ],
        )?;
        Ok(())
    }

    fn export_powerpoint(&self, source: &Path, pdf: &Path) -> Result<()> {
        let presentation = self.app.object("Presentations", None)?.open(
            "Open",
            &[("FileName", path(source)), ("ReadOnly", YES.into()), ("Untitled", NO.into()), ("WithWindow", NO.into())],
        );
        self.keep(presentation?).call("SaveAs", &[("FileName", path(pdf)), ("FileFormat", 32.into())])?;
        Ok(())
    }

    /// Remembers what `finish` has to close.
    fn keep(&self, document: Object<'a>) -> Object<'a> {
        *self.document.borrow_mut() = Some(document.clone());
        document
    }

    fn close(&self, document: &Object) -> Result<()> {
        match self.program {
            Program::Word => document.call("Close", &[("SaveChanges", 0.into())]),
            Program::Excel => document.call("Close", &[("SaveChanges", false.into())]),
            Program::PowerPoint => {
                let _ = document.put("Saved", YES);
                document.call("Close", &[])
            }
        }
        .map(drop)
    }

    /// Closes what we opened, and Office itself if it is ours and nobody else's by now. `folder` is
    /// the name of the folder with our copy.
    pub fn finish(&self, folder: &str, watch: &Watch<Suspect>) {
        self.calls.clean_up(if self.ours { PATIENCE } else { PATIENCE_TO_CLOSE });
        if let Some(document) = self.document.take() {
            let _ = self.close(&document);
        }
        let others = self.close_strays(folder);
        self.restore_settings();
        if !self.ours {
            return;
        }
        match (others, self.app.number("Visible")) {
            (Ok(0), Ok(0)) => {
                let quit: &[_] = if self.program == Program::Word { &[("SaveChanges", 0.into())] } else { &[] };
                if let Err(e) = self.app.call("Quit", quit) {
                    tracing::warn!("{} did not quit: {e}", self.program.exe());
                }
            }
            // Windows gave a document that the user opened to our instance. It is theirs now.
            (Ok(_), Ok(_)) => {
                let _ = self.app.put("AutomationSecurity", 1);
                let _ = self.app.put("DisplayAlerts", if self.program == Program::PowerPoint { 2 } else { YES });
                if self.program != Program::PowerPoint {
                    let _ = self.app.put("ScreenUpdating", true);
                }
                if self.program == Program::Excel {
                    let _ = self.app.put("EnableEvents", true);
                    let _ = self.app.put("UserControl", true);
                }
                let _ = self.app.put("Visible", YES);
                if let Some(Suspect::Started(process)) = watch.take_process() {
                    process.release();
                }
            }
            // No answer. The supervisor ends it, unless there is a window for the user.
            (Err(e), _) | (_, Err(e)) => tracing::warn!("{} does not answer: {e}", self.program.exe()),
        }
    }

    /// An Open that failed may still have left a document behind. Returns how many are not ours.
    fn close_strays(&self, folder: &str) -> Result<i32> {
        let name = match self.program {
            Program::Word => "Documents",
            Program::Excel => "Workbooks",
            Program::PowerPoint => "Presentations",
        };
        let all = self.app.object(name, None)?;
        let mut others = 0;
        for i in (1..=all.number("Count")?).rev() {
            let document = all.object("Item", Some(i))?;
            if document.text("FullName")?.contains(folder) {
                self.close(&document)?;
            } else {
                others += 1;
            }
        }
        Ok(others)
    }
}

fn path(path: &Path) -> VARIANT {
    let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    BSTR::from_wide(&wide).into()
}

pub fn calls<'a>(check: &'a dyn Fn() -> Result<()>) -> Calls<'a> {
    Calls::new(PATIENCE, check)
}
