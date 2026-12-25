//! Job manager and orchestration, independent of Tauri so it can be tested headless.

mod card;
mod documents;
mod jobs;
mod pages;
mod settings;
mod status;

use bp_net::Ports;
use bp_types::*;
use documents::Documents;
use jobs::Jobs;
use pages::Pages;
use settings::SettingsStore;
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio::runtime::Handle;
use tokio::sync::{mpsc, watch, Notify, Semaphore};
use tokio_util::sync::DropGuard;

/// One-to-one with the Tauri events listed in docs/ARCHITECTURE.md.
#[derive(Debug, Clone)]
pub enum Event {
    Discovery(DiscoveryEvent),
    Status(PrinterStatus),
    Network(NetworkInfo),
    Job(JobUpdate),
    Check(CheckResult),
    ChecksDone,
    SetupStep(SetupStep),
    /// How much of the report is done, from 0 to 1.
    ReportProgress(f32),
}

#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// Scanned pages and converted documents live here; emptied on start.
    pub cache_dir: PathBuf,
    /// `settings.json` lives here.
    pub config_dir: PathBuf,
    pub ports: Ports,
}

/// Cheap to clone. Must be created inside a tokio runtime. No method blocks the caller for long:
/// anything slow is spawned and reported through the event channel.
#[derive(Clone)]
pub struct Engine {
    inner: Arc<Inner>,
    /// Background tasks hold `inner` too, so "last user-facing handle gone" is tracked here.
    _alive: Arc<DropGuard>,
}

/// A scanned side and its resolution.
type Side = (PathBuf, u16);

pub(crate) struct Inner {
    ports: Ports,
    rt: Handle,
    events: mpsc::UnboundedSender<Event>,
    settings: SettingsStore,
    jobs: Jobs,
    pages: Pages,
    documents: Documents,
    /// The machine does one thing at a time; jobs queue here in order.
    device: Arc<Semaphore>,
    status: Mutex<Option<PrinterStatus>>,
    /// What the scanner said when we did not understand it; goes into the report.
    scan_trouble: Mutex<Option<String>>,
    /// The page counter of this machine does not move while it prints: do not wait for it again.
    deaf_counter: AtomicBool,
    /// How the counter moved during the latest print; goes into the report.
    paper_log: Mutex<String>,
    /// Jobs that are not over, as last told. For a page that is opened while they run.
    running: Mutex<BTreeMap<String, JobUpdate>>,
    /// Scanned sides of a copy that are still to be printed: front and back.
    copy_kept: Mutex<[Option<Side>; 2]>,
    visible: watch::Sender<bool>,
    poll_now: Notify,
    discovery: Mutex<Option<CancellationToken>>,
    diagnostics: Mutex<Option<CancellationToken>>,
    host_wifi: Mutex<Option<(WifiLink, bool)>>,
    last_prewake: Mutex<Option<Instant>>,
    shutdown: CancellationToken,
}

/// How often the page counter is read during a print, and how long it may stand still while the
/// machine is at work, or says that it is not.
const COUNTER_PAUSE: Duration = Duration::from_millis(700);
const COUNTER_BUSY: Duration = Duration::from_secs(60);
const COUNTER_IDLE: Duration = Duration::from_secs(20);

/// A sleeping printer accepts a connection sooner than this.
const LOOK_AROUND_AFTER: Duration = Duration::from_secs(4);

/// A poisoned lock only means some other task panicked; the data here is always whole.
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn no_printer() -> AppError {
    AppError::new(ErrorCode::Unreachable, "no printer selected")
}

impl Engine {
    pub fn new(config: EngineConfig) -> (Self, mpsc::UnboundedReceiver<Event>) {
        let (events, rx) = mpsc::unbounded_channel();
        let inner = Arc::new(Inner {
            ports: config.ports,
            rt: Handle::current(),
            events,
            settings: SettingsStore::load(&config.config_dir),
            jobs: Jobs::default(),
            pages: Pages::new(config.cache_dir.join("scans")),
            documents: Documents::new(config.cache_dir.join("documents")),
            device: Arc::new(Semaphore::new(1)),
            status: Mutex::new(None),
            scan_trouble: Mutex::new(None),
            deaf_counter: AtomicBool::new(false),
            paper_log: Mutex::default(),
            running: Mutex::default(),
            copy_kept: Mutex::default(),
            visible: watch::channel(true).0,
            poll_now: Notify::new(),
            discovery: Mutex::new(None),
            diagnostics: Mutex::new(None),
            host_wifi: Mutex::new(None),
            last_prewake: Mutex::new(None),
            shutdown: CancellationToken::new(),
        });
        status::spawn_poller(&inner);
        let alive = Arc::new(inner.shutdown.clone().drop_guard());
        (Self { inner, _alive: alive }, rx)
    }

    // -------------------------------------------------------- settings ---

    pub fn settings(&self) -> Settings {
        self.inner.settings.get()
    }

    pub fn save_settings(&self, mut settings: Settings) -> Result<()> {
        let current = self.inner.settings.get().printer;
        // The window may have read its copy before the machine moved to another address.
        if let (Some(known), Some(copy)) = (&current, &mut settings.printer) {
            if known.id == copy.id {
                *copy = known.clone();
            }
        }
        let changed = current != settings.printer;
        self.inner.settings.set(settings)?;
        if changed {
            self.inner.printer_changed();
        }
        Ok(())
    }

    // ------------------------------------------------ printer & status ---

    pub fn start_discovery(&self) {
        let cancel = CancellationToken::new();
        if let Some(old) = lock(&self.inner.discovery).replace(cancel.clone()) {
            old.cancel();
        }
        let inner = self.inner.clone();
        self.inner.rt.spawn(async move {
            let mut found = bp_net::discover(inner.ports, cancel.clone());
            while let Some(event) = found.recv().await {
                if cancel.is_cancelled() {
                    break;
                }
                if let DiscoveryEvent::Found { printer } = &event {
                    inner.follow_moved_printer(printer);
                }
                inner.emit(Event::Discovery(event));
            }
        });
    }

    pub fn stop_discovery(&self) {
        if let Some(token) = lock(&self.inner.discovery).take() {
            token.cancel();
        }
    }

    pub async fn probe_printer(&self, ip: IpAddr) -> Result<Printer> {
        let mut printer = bp_net::probe(ip, self.inner.ports).await?;
        printer.source = DiscoverySource::Manual;
        Ok(printer)
    }

    pub fn select_printer(&self, printer: Printer) -> Result<()> {
        self.inner.settings.update(|s| s.printer = Some(printer))?;
        self.inner.printer_changed();
        Ok(())
    }

    pub fn refresh_status(&self) {
        self.inner.poll_now.notify_one();
    }

    /// For a page that has just begun to listen: what is known now, and then what is new.
    pub fn repeat_status(&self) {
        let known = lock(&self.inner.status).clone();
        if let Some(status) = known {
            self.inner.emit(Event::Status(status));
        }
        self.refresh_status();
    }

    /// Pauses polling while the window is hidden or minimised.
    pub fn set_visible(&self, visible: bool) {
        self.inner.visible.send_if_modified(|v| std::mem::replace(v, visible) != visible);
    }

    /// Android supplies this from its plugin; on Windows the engine asks `bp-windows` itself.
    pub fn set_host_wifi(&self, link: WifiLink, needs_permission: bool) {
        *lock(&self.inner.host_wifi) = Some((link, needs_permission));
    }

    pub async fn network_info(&self) -> NetworkInfo {
        let info = self.inner.network_info().await;
        self.inner.emit(Event::Network(info.clone()));
        info
    }

    // ------------------------------------------------------- documents ---

    /// Office files are converted first, which can take seconds; `cancel_document` stops it.
    /// A protected PDF fails with `PasswordProtected` until it is opened with its password, which
    /// is then remembered for previews and printing as long as the app runs.
    pub async fn document_info(&self, path: &Path, password: Option<&str>) -> Result<DocumentInfo> {
        // Loading a document means a print is coming: wake the machine while the user looks at
        // the preview, so that the wait is over by the time they press print.
        self.inner.prewake();
        self.inner.documents.open(path, password).await
    }

    pub fn cancel_document(&self) {
        self.inner.documents.cancel();
    }

    /// These pages of an opened document as a PDF of their own.
    pub async fn export_document(&self, path: &Path, pages: &[u32], dest: &Path) -> Result<PathBuf> {
        let password = self.inner.documents.password(path);
        bp_print::export_pages(path, password.as_deref(), pages, dest).await?;
        Ok(dest.to_path_buf())
    }

    pub async fn document_preview(&self, path: &Path, page: u32, max_px: u32) -> Result<Vec<u8>> {
        let password = self.inner.documents.password(path);
        bp_print::render_preview(path, password.as_deref(), page, max_px.clamp(16, 4096)).await
    }

    // ------------------------------------------------------------ jobs ---

    /// Job ids are returned at once; progress arrives as `Event::Job`.
    pub fn start_print(&self, request: PrintRequest) -> Result<String> {
        self.inner.require_printer()?;
        let title = request.title.clone();
        Ok(jobs::spawn(&self.inner, JobKind::Print, title, move |inner, job| async move {
            inner.print_file(&request, &job.ctx).await
        }))
    }

    pub fn start_scan(&self, request: ScanRequest) -> Result<String> {
        self.inner.require_printer()?;
        Ok(jobs::spawn(&self.inner, JobKind::Scan, String::new(), move |inner, job| async move {
            let dir = inner.pages.dir()?;
            let pages = inner.scan_to(&request, &dir, &job.ctx).await?;
            inner.pages.add(&pages);
            job.scanned(pages);
            Ok(())
        }))
    }

    pub fn start_copy(&self, request: CopyRequest) -> Result<String> {
        self.inner.require_printer()?;
        Ok(jobs::spawn(&self.inner, JobKind::Copy, String::new(), move |inner, job| async move {
            inner.copy(&request, &job.ctx).await
        }))
    }

    pub fn print_scanned(&self, page_ids: Vec<String>, options: PrintOptions) -> Result<String> {
        self.inner.require_printer()?;
        let pages = self.inner.pages.get_all(&page_ids)?;
        Ok(jobs::spawn(&self.inner, JobKind::Print, String::new(), move |inner, job| async move {
            let title = "Scan".to_string();
            let (pages, _fine) = inner.pages.for_printing(pages).await?;
            if let [page] = pages.as_slice() {
                let request = PrintRequest { path: page.path.clone(), title, options };
                return inner.print_file(&request, &job.ctx).await;
            }
            // One PDF keeps the pages together as a single job with collated copies.
            let path = inner.pages.dir()?.join(format!("print-{}.pdf", job.id));
            job.ctx.report(JobPhase::Processing, None, None, Some(pages.len() as u32));
            let result = async {
                bp_net::export_pages(&pages, ExportFormat::Pdf, &path).await?;
                let request = PrintRequest { path: path.clone(), title, options };
                inner.print_file(&request, &job.ctx).await
            }
            .await;
            let _ = tokio::fs::remove_file(&path).await;
            result
        }))
    }

    /// A scanned side of a card as it will be printed, for the user to look at first.
    pub async fn card_preview(&self, side: CopySide) -> Result<Vec<u8>> {
        let nth = usize::from(side == CopySide::Back);
        let kept = lock(&self.inner.copy_kept)[nth].clone();
        let (path, dpi) = kept.ok_or_else(|| AppError::new(ErrorCode::Internal, "this side has not been scanned"))?;
        blocking(move || card::picture(&card::cut(&pages::decode_gray(&path, dpi)?, false))).await
    }

    pub fn cancel_job(&self, id: &str) {
        self.inner.jobs.cancel(id);
    }

    /// Jobs that run or wait, oldest first.
    pub fn running_jobs(&self) -> Vec<JobUpdate> {
        let mut jobs: Vec<_> = lock(&self.inner.running).values().cloned().collect();
        jobs.sort_by_key(|j| j.id.trim_start_matches("job-").parse::<u64>().unwrap_or_default());
        jobs
    }

    /// Leaving now would cut something off.
    pub fn is_busy(&self) -> bool {
        bp_print::ending() || !lock(&self.inner.running).is_empty()
    }

    /// The app is closed: nothing of it goes on, except what `keep` names. Returns when the printer
    /// has been told the end of what it was receiving, or after `patience`.
    pub async fn end_jobs(&self, keep: impl Fn(&str) -> bool, patience: Duration) {
        let ids: Vec<_> = self.running_jobs().into_iter().map(|j| j.id).filter(|id| !keep(id)).collect();
        ids.iter().for_each(|id| self.cancel_job(id));
        let over = async {
            while bp_print::ending() || self.running_jobs().iter().any(|j| ids.contains(&j.id)) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        let _ = tokio::time::timeout(patience, over).await;
    }

    // --------------------------------------------------- scanned pages ---

    pub async fn page_image(&self, page_id: &str, max_px: u32) -> Result<Vec<u8>> {
        let page = self.inner.pages.get(page_id)?;
        blocking(move || pages::thumbnail(&page.path, max_px.clamp(16, 4096))).await
    }

    /// 90 degrees clockwise. Lossless: only the orientation tag changes.
    pub async fn rotate_page(&self, page_id: &str) -> Result<ScannedPage> {
        // One at a time: two quick clicks would read the same tag and turn only once.
        let _turning = self.inner.pages.turning.lock().await;
        let page = self.inner.pages.get(page_id)?;
        let path = page.path.clone();
        blocking(move || pages::rotate_clockwise(&path)).await?;
        self.inner.pages.swap_sides(page_id)
    }

    pub fn delete_page(&self, page_id: &str) -> Result<()> {
        self.inner.pages.remove(page_id)
    }

    pub async fn export_scan(&self, page_ids: &[String], format: ExportFormat, dest: &Path) -> Result<PathBuf> {
        let pages = self.inner.pages.get_all(page_ids)?;
        let written = bp_net::export_pages(&pages, format, dest).await?;
        Ok(written.into_iter().next().unwrap_or_else(|| dest.to_path_buf()))
    }

    // ------------------------------------------- diagnostics and setup ---

    pub fn start_diagnostics(&self) {
        let cancel = CancellationToken::new();
        if let Some(old) = lock(&self.inner.diagnostics).replace(cancel.clone()) {
            old.cancel();
        }
        let inner = self.inner.clone();
        self.inner.rt.spawn(async move {
            let (tx, mut rx) = mpsc::channel(32);
            let printer = inner.settings.get().printer;
            let host_ip = status::host_ip(printer.as_ref().map(|p| p.ip));
            let network = bp_net::network_checks(printer.clone(), host_ip, inner.ports, tx.clone(), cancel.clone());
            let system = bp_windows::system_checks(printer, tx, cancel.clone());
            let forward = async {
                while let Some(check) = rx.recv().await {
                    if cancel.is_cancelled() {
                        break;
                    }
                    inner.emit(Event::Check(check));
                }
            };
            tokio::join!(network, system, forward);
            if !cancel.is_cancelled() {
                inner.emit(Event::ChecksDone);
            }
        });
    }

    pub async fn apply_fix(&self, fix: FixId) -> Result<()> {
        let printer = self.inner.settings.get().printer;
        let result = match fix {
            FixId::WakePrinter => {
                let printer = printer.ok_or_else(no_printer)?;
                let (ctx, _progress) = JobCtx::new();
                bp_net::wake(printer.ip, self.inner.ports, &ctx).await
            }
            FixId::Rediscover => {
                let printer = printer.ok_or_else(no_printer)?;
                self.inner.rediscover(&printer, &CancellationToken::new()).await.map(|_| ())
            }
            other => bp_windows::apply_fix(other, printer.as_ref()).await,
        };
        self.refresh_status();
        result
    }

    pub fn start_setup(&self, request: SetupRequest) -> Result<String> {
        if !bp_windows::SUPPORTED {
            return Err(AppError::new(ErrorCode::NotSupportedHere, "setup is Windows only"));
        }
        let title = request.printer.name.clone();
        // Setup talks to Windows, not to the machine, so it does not wait for running jobs.
        Ok(jobs::spawn_detached(&self.inner, JobKind::Setup, title, move |inner, job| async move {
            let (tx, mut rx) = mpsc::channel(32);
            let forward = async {
                while let Some(step) = rx.recv().await {
                    inner.emit(Event::SetupStep(step));
                }
            };
            let (result, ()) = tokio::join!(inner.setup(request, tx, &job.ctx), forward);
            result
        }))
    }

    pub async fn export_report(&self, dest: &Path) -> Result<PathBuf> {
        let report = self.inner.report().await;
        tokio::fs::write(dest, report).await.map_err(|e| file_error(dest, &e))?;
        Ok(dest.to_path_buf())
    }
}

impl Inner {
    pub(crate) fn emit(&self, event: Event) {
        if let Event::Job(job) = &event {
            let mut running = lock(&self.running);
            if job.phase.is_final() {
                running.remove(&job.id);
            } else {
                running.insert(job.id.clone(), job.clone());
            }
        }
        let _ = self.events.send(event);
    }

    fn require_printer(&self) -> Result<Printer> {
        self.settings.get().printer.ok_or_else(no_printer)
    }

    fn printer_changed(self: &Arc<Self>) {
        *lock(&self.status) = None;
        self.poll_now.notify_one();
        let inner = self.clone();
        self.rt.spawn(async move {
            let info = inner.network_info().await;
            inner.emit(Event::Network(info));
        });
    }

    /// DHCP gave our printer a new address: adopt it without asking.
    fn follow_moved_printer(self: &Arc<Self>, found: &Printer) {
        let moved = matches!(&self.settings.get().printer, Some(p) if p.id == found.id && p.ip != found.ip);
        if moved {
            tracing::info!(ip = %found.ip, "printer moved to a new address");
            if let Err(e) = self.settings.update(|s| s.printer = Some(found.clone())) {
                tracing::warn!("saving the new address failed: {e}");
            }
            self.printer_changed();
        }
    }

    /// Look for the saved printer under a new address. Matches only on its stable id.
    async fn rediscover(self: &Arc<Self>, wanted: &Printer, cancel: &CancellationToken) -> Result<Printer> {
        let search = cancel.child_token();
        let _stop = search.clone().drop_guard();
        let mut found = bp_net::discover(self.ports, search);
        while let Some(event) = found.recv().await {
            if let DiscoveryEvent::Found { printer } = event {
                if printer.id == wanted.id {
                    self.follow_moved_printer(&printer);
                    return Ok(printer);
                }
            }
        }
        if cancel.is_cancelled() {
            return Err(AppError::cancelled());
        }
        Err(AppError::new(ErrorCode::Unreachable, format!("{} not found on this network", wanted.model)))
    }

    /// An address that accepts connections, waking or finding the machine again if needed.
    async fn ready_address(self: &Arc<Self>, ctx: &JobCtx) -> Result<IpAddr> {
        let printer = self.require_printer()?;
        let known_awake = matches!(
            lock(&self.status).as_ref().map(|s| (s.state, s.updated_at)),
            Some((DeviceState::Ready | DeviceState::Printing | DeviceState::WarmingUp | DeviceState::Attention, at))
                if status::now_ms().saturating_sub(at) < 15_000
        );
        if known_awake {
            return Ok(printer.ip);
        }
        // After the router hands out new addresses nobody answers at the old one, and waiting for
        // that to be certain takes 25 seconds. So look around soon, while still trying.
        let moved = async {
            tokio::time::sleep(LOOK_AROUND_AFTER).await;
            match self.rediscover(&printer, &ctx.cancel).await {
                Ok(p) if p.ip != printer.ip => p.ip,
                _ => std::future::pending().await,
            }
        };
        let woken = tokio::select! {
            result = bp_net::wake(printer.ip, self.ports, ctx) => result,
            ip = moved => return bp_net::wake(ip, self.ports, ctx).await.map(|()| ip),
        };
        match woken {
            Ok(()) => Ok(printer.ip),
            Err(e) if matches!(e.code, ErrorCode::Unreachable | ErrorCode::Timeout) => {
                match self.rediscover(&printer, &ctx.cancel).await {
                    Ok(moved) if moved.ip != printer.ip => {
                        bp_net::wake(moved.ip, self.ports, ctx).await?;
                        Ok(moved.ip)
                    }
                    Err(c) if c.code == ErrorCode::Cancelled => Err(c),
                    // It answers at the known address, only not to us: "switch it on" is wrong advice.
                    Ok(_) => Err(AppError::new(ErrorCode::Busy, e.detail)),
                    // The search can miss an answer, so ask the known address itself once more.
                    Err(_) if bp_net::probe(printer.ip, self.ports).await.is_ok() => {
                        Err(AppError::new(ErrorCode::Busy, e.detail))
                    }
                    // Not found: the first error says more.
                    Err(_) => Err(e),
                }
            }
            Err(e) => Err(e),
        }
    }

    fn prewake(self: &Arc<Self>) {
        let asleep = matches!(lock(&self.status).as_ref(), Some(s) if s.state == DeviceState::Sleeping);
        let Some(printer) = self.settings.get().printer.filter(|_| asleep) else { return };
        {
            let mut last = lock(&self.last_prewake);
            if last.is_some_and(|t| t.elapsed() < Duration::from_secs(60)) {
                return;
            }
            *last = Some(Instant::now());
        }
        let inner = self.clone();
        self.rt.spawn(async move {
            let (ctx, _progress) = JobCtx::new();
            let _ = bp_net::wake(printer.ip, inner.ports, &ctx).await;
            inner.poll_now.notify_one();
        });
    }

    /// Without a driver on this computer the user is sent to Brother's download page; setup goes
    /// on by itself as soon as the package has arrived.
    async fn setup(&self, mut request: SetupRequest, steps: mpsc::Sender<SetupStep>, ctx: &JobCtx) -> Result<()> {
        // What the search said about the driver is worth keeping while we wait.
        let (tx, mut rx) = mpsc::channel::<SetupStep>(32);
        let relay = async {
            let mut found = None;
            while let Some(step) = rx.recv().await {
                if step.id == SetupStepId::FindDriver {
                    found = step.detail.clone();
                }
                let _ = steps.send(step).await;
            }
            found
        };
        let (result, detail) = tokio::join!(bp_windows::run_setup(&request, tx, ctx), relay);
        let missing = match result {
            Err(e) if e.code == ErrorCode::DriverMissing => e,
            other => return other,
        };
        let _ = steps.send(SetupStep { id: SetupStepId::FindDriver, outcome: CheckOutcome::Warn, detail }).await;
        let watch = ctx.cancel.child_token();
        let _stop = watch.clone().drop_guard();
        let mut packages = bp_windows::watch_downloads(watch);
        let package = tokio::select! {
            package = packages.recv() => package,
            _ = ctx.cancel.cancelled() => return Err(AppError::cancelled()),
        };
        request.driver_path = Some(package.ok_or(missing)?);
        bp_windows::run_setup(&request, steps, ctx).await
    }

    async fn print_file(self: &Arc<Self>, request: &PrintRequest, ctx: &JobCtx) -> Result<()> {
        let ip = self.ready_address(ctx).await?;
        let target = (ip, self.ports.raw).into();
        let ctx = &self.with_paper(ip, ctx);
        let result = bp_print::print_document(target, request, self.documents.password(&request.path).as_deref(), ctx).await;
        self.finish_print(ip, result, ctx).await
    }

    async fn scan_to(self: &Arc<Self>, request: &ScanRequest, dir: &Path, ctx: &JobCtx) -> Result<Vec<ScannedPage>> {
        let ip = self.ready_address(ctx).await?;
        if request.route != ScanRoute::OsDriver {
            let scanned = bp_net::scan(ip, self.ports, request, dir, ctx).await;
            if let Err(e) = &scanned {
                if e.code != ErrorCode::Cancelled {
                    *lock(&self.scan_trouble) = Some(format!("{:?} {} dpi: {e}", request.color, request.dpi));
                }
            }
            match scanned {
                Ok(pages) => return Ok(pages),
                // Only fall back when the direct protocol itself is the problem.
                Err(e)
                    if request.route == ScanRoute::Auto
                        && bp_windows::SUPPORTED
                        && matches!(e.code, ErrorCode::Protocol | ErrorCode::Unreachable | ErrorCode::ConnectionLost) =>
                {
                    tracing::warn!("direct scan failed, trying the Windows driver: {e}");
                    return match bp_windows::wia_scan(ip, request, dir, ctx).await {
                        // No driver to fall back to: the original failure is the useful one.
                        Err(w) if w.code == ErrorCode::DriverMissing => Err(e),
                        other => other,
                    };
                }
                Err(e) => return Err(e),
            }
        }
        bp_windows::wia_scan(ip, request, dir, ctx).await
    }

    async fn copy(self: &Arc<Self>, request: &CopyRequest, ctx: &JobCtx) -> Result<()> {
        const FRONT: usize = 0;
        const BACK: usize = 1;
        let print: &[usize] = match (request.side, request.card) {
            (CopySide::Front, _) => {
                let side = self.scan_original(request, ctx).await?;
                // Sides that were never finished make room.
                self.forget_sides(&[FRONT, BACK]);
                lock(&self.copy_kept)[FRONT] = Some(side);
                return Ok(());
            }
            (CopySide::Back, Some(_)) => {
                let side = self.scan_original(request, ctx).await?;
                self.forget_sides(&[BACK]);
                lock(&self.copy_kept)[BACK] = Some(side);
                return Ok(());
            }
            (CopySide::Single | CopySide::Back, _) => {
                let side = self.scan_original(request, ctx).await?;
                let result = self.print_original(request, vec![(side.clone(), request.upside_down[FRONT])], ctx).await;
                let _ = tokio::fs::remove_file(&side.0).await;
                return result;
            }
            (CopySide::Print, Some(CardCopy::OnePage)) => &[FRONT, BACK],
            (CopySide::Print, _) => &[BACK],
            (CopySide::Finish, _) => &[FRONT],
        };
        let sides: Option<Vec<_>> = {
            let kept = lock(&self.copy_kept);
            print.iter().map(|n| kept[*n].clone().map(|side| (side, request.upside_down[*n]))).collect()
        };
        let sides = sides.ok_or_else(|| AppError::new(ErrorCode::Internal, "this side has not been scanned"))?;
        // Kept for another try when it fails, for instance after a paper jam.
        self.print_original(request, sides, ctx).await?;
        self.forget_sides(print);
        Ok(())
    }

    fn forget_sides(&self, which: &[usize]) {
        for n in which {
            if let Some((path, _)) = lock(&self.copy_kept)[*n].take() {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    async fn scan_original(self: &Arc<Self>, request: &CopyRequest, ctx: &JobCtx) -> Result<(PathBuf, u16)> {
        let scan = ScanRequest {
            // The letters on a card are tiny, and so is the part of the glass that is scanned.
            dpi: if request.quality == PrintQuality::Fine || request.card.is_some() { 600 } else { 300 },
            color: ScanColor::Gray,
            paper: if request.card.is_some() { PaperSize::A6 } else { request.paper },
            brightness: 50,
            contrast: 50,
            route: ScanRoute::Auto,
        };
        let dir = self.pages.dir()?;
        let mut pages = self.scan_to(&scan, &dir, ctx).await?.into_iter();
        let page = pages.next().ok_or_else(|| AppError::new(ErrorCode::Protocol, "scanner returned no page"))?;
        for other in pages {
            let _ = tokio::fs::remove_file(&other.path).await;
        }
        Ok((page.path, page.dpi))
    }

    /// Each side with whether it has to be turned round.
    async fn print_original(self: &Arc<Self>, request: &CopyRequest, sides: Vec<(Side, bool)>, ctx: &JobCtx) -> Result<()> {
        ctx.report(JobPhase::Processing, None, None, None);
        let (card, paper) = (request.card.is_some(), request.paper);
        let gray = blocking(move || {
            if card {
                let cut = |((path, dpi), turned): &(Side, bool)| Ok(card::cut(&pages::decode_gray(path, *dpi)?, *turned));
                return Ok(card::lay_out(&sides.iter().map(cut).collect::<Result<Vec<_>>>()?, paper));
            }
            let ((path, dpi), _) = &sides[0];
            pages::decode_gray(path, *dpi)
        })
        .await?;
        let options = PrintOptions {
            paper: request.paper,
            quality: request.quality,
            copies: request.copies,
            fit: FitMode::Actual,
            pages: Vec::new(),
            turned: request.turned,
            darkness: request.darkness,
        };
        if ctx.cancel.is_cancelled() {
            return Err(AppError::cancelled());
        }
        let printer = self.require_printer()?;
        let target = (printer.ip, self.ports.raw).into();
        let ctx = &self.with_paper(printer.ip, ctx);
        let result = if card {
            bp_print::print_laid_out(target, gray, "Copy", &options, ctx).await
        } else {
            bp_print::print_gray(target, gray, "Copy", &options, request.zoom_percent.clamp(25, 400), ctx).await
        };
        self.finish_print(printer.ip, result, ctx).await
    }

    /// Follows the machine's page counter, so that a print stays only a few pages ahead of the paper.
    /// Ends with the job: the receiver lives in its context.
    fn with_paper(self: &Arc<Self>, ip: IpAddr, ctx: &JobCtx) -> JobCtx {
        if self.deaf_counter.load(Ordering::Relaxed) {
            return ctx.clone();
        }
        let (tx, rx) = watch::channel(Some(0));
        let engine = self.clone();
        *lock(&self.paper_log) = String::new();
        tokio::spawn(async move {
            let started = Instant::now();
            let (mut first, mut silent, mut moved) = (None, 0, Instant::now());
            loop {
                let status = tokio::select! {
                    status = bp_net::fetch_status(ip, engine.ports) => status,
                    _ = tx.closed() => return,
                };
                match (status.page_count, first) {
                    (None, _) => silent += 1,
                    (Some(count), None) => (first, moved) = (Some(count), Instant::now()),
                    (Some(count), Some(from)) => {
                        silent = 0;
                        let out = Some(count.saturating_sub(from));
                        if tx.send_if_modified(|now| std::mem::replace(now, out) != out) {
                            moved = Instant::now();
                            let line = format!("{}s:{} ", started.elapsed().as_secs(), count.saturating_sub(from));
                            let mut log = lock(&engine.paper_log);
                            if log.len() < 600 {
                                log.push_str(&line);
                            }
                        }
                    }
                }
                let patience = match status.state {
                    // Out of paper it waits for as long as the user needs.
                    DeviceState::Attention => {
                        moved = Instant::now();
                        COUNTER_BUSY
                    }
                    DeviceState::Printing | DeviceState::WarmingUp | DeviceState::Sleeping => COUNTER_BUSY,
                    _ => COUNTER_IDLE,
                };
                if silent >= 4 || moved.elapsed() > patience {
                    // Never moved although it should have: do not lose this time with every job.
                    if *tx.borrow() == Some(0) {
                        engine.deaf_counter.store(true, Ordering::Relaxed);
                        lock(&engine.paper_log).push_str("no count");
                    }
                    let _ = tx.send(None);
                    return;
                }
                tokio::select! {
                    _ = tokio::time::sleep(COUNTER_PAUSE) => {}
                    _ = tx.closed() => return,
                }
            }
        });
        ctx.with_paper(rx)
    }

    /// The last sheet may still be on its way when it is counted.
    async fn finish_print(&self, ip: IpAddr, result: Result<()>, ctx: &JobCtx) -> Result<()> {
        self.explain(ip, result).await?;
        let until = Instant::now() + Duration::from_secs(15);
        while Instant::now() < until && !ctx.cancel.is_cancelled() {
            if bp_net::fetch_status(ip, self.ports).await.state != DeviceState::Printing {
                break;
            }
            tokio::time::sleep(COUNTER_PAUSE).await;
        }
        Ok(())
    }

    /// "Connection lost" is useless when the machine can tell us that it is out of paper.
    async fn explain(&self, ip: IpAddr, result: Result<()>) -> Result<()> {
        let Err(error) = result else { return Ok(()) };
        if !matches!(error.code, ErrorCode::ConnectionLost | ErrorCode::Timeout | ErrorCode::Unreachable) {
            return Err(error);
        }
        let status = bp_net::fetch_status(ip, self.ports).await;
        let code = status.alerts.iter().filter(|a| a.severity == Severity::Error).find_map(|a| match a.code {
            AlertCode::NoPaper => Some(ErrorCode::NoPaper),
            AlertCode::PaperJam => Some(ErrorCode::PaperJam),
            AlertCode::CoverOpen => Some(ErrorCode::CoverOpen),
            AlertCode::NoToner => Some(ErrorCode::NoToner),
            _ => None,
        });
        // It answers, only not to a print: "switch it on" would be wrong advice.
        let answers = !matches!(status.state, DeviceState::Offline | DeviceState::Unknown);
        let busy = (error.code == ErrorCode::Unreachable && answers).then_some(ErrorCode::Busy);
        Err(AppError { code: code.or(busy).unwrap_or(error.code), detail: error.detail })
    }

    async fn report(self: &Arc<Self>) -> String {
        use std::fmt::Write;
        let mut out = String::new();
        let _ = writeln!(out, "SwiftPrint {} report", env!("CARGO_PKG_VERSION"));
        let _ = writeln!(out, "os: {} {}", std::env::consts::OS, std::env::consts::ARCH);
        let network = self.network_info().await;
        let _ = writeln!(out, "network: {network:?}");
        match self.settings.get().printer {
            Some(p) => {
                let _ = writeln!(out, "printer: {} at {}", p.model, p.ip);
                let _ = writeln!(out, "status: {:?}", lock(&self.status));
                let progress = |part| self.emit(Event::ReportProgress(part));
                out.push_str(&bp_net::capture_report(p.ip, self.ports, network.host.ssid.as_deref(), progress).await);
            }
            None => out.push_str("printer: none selected\n"),
        }
        let paper = lock(&self.paper_log).clone();
        if !paper.is_empty() {
            let _ = writeln!(out, "last print, pages out: {paper}");
        }
        if let Some(trouble) = &*lock(&self.scan_trouble) {
            let _ = writeln!(out, "[last failed scan]\n{trouble}");
        }
        out
    }
}

pub(crate) async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .unwrap_or_else(|e| Err(AppError::new(ErrorCode::Internal, format!("worker failed: {e}"))))
}

pub(crate) fn file_error(path: &Path, e: &std::io::Error) -> AppError {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    AppError::new(ErrorCode::FileAccess, format!("{name}: {e}"))
}

#[cfg(test)]
mod tests;
