//! The shell around the engine: window, commands, events. What the page may call is listed in
//! `app/ui/src/lib/tauri.ts`; the work itself happens in `bp-engine`.
#[cfg(target_os = "android")]
mod android;
mod commands;
mod events;
mod files;
#[cfg(any(mobile, test))]
mod notice;
mod throttle;
mod window;

// Dialogs and the file manager on a computer, the phone's own screens on Android.
#[cfg(desktop)]
#[path = "desktop.rs"]
mod system;
#[cfg(mobile)]
#[path = "mobile.rs"]
mod system;

use bp_engine::{Engine, EngineConfig};
use bp_net::Ports;
use bp_types::JobUpdate;
use files::Allowed;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};
use tauri_plugin_bp_device::{DeviceEvent, DeviceExt, WifiInfo};

pub(crate) struct Shell {
    pub engine: Engine,
    pub allowed: Allowed,
    pub cache: PathBuf,
    /// Files that arrived before the page could take them. None once it can.
    waiting: Mutex<Option<Vec<PathBuf>>>,
    /// The jobs that run, and those that ended while there was no page to see it. By id.
    pub jobs: Mutex<BTreeMap<String, JobUpdate>>,
    pub discovering: AtomicBool,
    pub working: AtomicBool,
    /// What was saved last, for "show me where". The page itself cannot name a place.
    #[cfg_attr(mobile, allow(dead_code))]
    pub saved: Mutex<Option<PathBuf>>,
    /// The window was closed while something was still printing: end when that is done.
    pub leaving: AtomicBool,
}

/// A poisoned lock only means some other task panicked; the data here is always whole.
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shell {
    pub fn page_ready(&self) -> bool {
        lock(&self.waiting).is_none()
    }

    /// The phone's radio drops multicast to save power unless somebody listens for it. A job
    /// listens too: it looks for the printer again when that has moved to a new address.
    pub fn listen(&self, app: &AppHandle) {
        let on = self.discovering.load(Ordering::Relaxed) || self.working.load(Ordering::Relaxed);
        app.device().set_multicast(on);
    }
}

pub(crate) trait ShellExt {
    fn shell(&self) -> &Shell;
}

impl ShellExt for AppHandle {
    fn shell(&self) -> &Shell {
        self.state::<Shell>().inner()
    }
}

/// Files the user handed over: dropped, shared, opened with the app, given on the command line.
pub(crate) async fn open_files(app: &AppHandle, paths: Vec<PathBuf>) {
    // Looking at a file on a sleeping network drive can take seconds.
    let paths = tokio::task::spawn_blocking(|| files::only_files(paths)).await.unwrap_or_default();
    if paths.is_empty() {
        return;
    }
    let shell = app.shell();
    shell.allowed.add(&paths);
    let mut waiting = lock(&shell.waiting);
    match waiting.as_mut() {
        Some(list) => list.extend(paths),
        None => events::open_files(app, &paths),
    }
}

/// The page listens now: hand over what came in before.
pub(crate) fn page_ready(app: &AppHandle) {
    let shell = app.shell();
    let paths = lock(&shell.waiting).take();
    events::catch_up(app, &mut lock(&shell.jobs));
    // The first answer of the printer came before the page could hear it, and the next is up to 45
    // seconds away.
    shell.engine.repeat_status();
    if let Some(paths) = paths.filter(|p| !p.is_empty()) {
        events::open_files(app, &paths);
    }
}

/// The window is gone, but the program goes on. The next window has a new page.
#[cfg(mobile)]
pub(crate) fn page_gone(app: &AppHandle) {
    lock(&app.shell().waiting).get_or_insert_default();
}

pub(crate) fn wifi_known(app: &AppHandle, wifi: WifiInfo) {
    app.shell().engine.set_host_wifi(wifi.link, wifi.needs_permission);
}

/// The simulated printer cannot use the real ports: those below 1024 need root.
fn ports() -> Ports {
    match std::env::var_os("SWIFTPRINT_SIM") {
        Some(v) if v == "1" => Ports { snmp: 16161, raw: 19100, scan: 15492, http: 18080 },
        _ => Ports::default(),
    }
}

fn start(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    // On Android the print service uses the same two folders; see android.rs.
    let cache = app.path().app_cache_dir()?.join("work");
    files::empty_exports(&cache);
    let config = EngineConfig { cache_dir: cache.clone(), config_dir: app.path().app_config_dir()?, ports: ports() };
    let (engine, events) = system::engine(config);
    app.manage(Shell {
        engine,
        allowed: Allowed::new(&cache),
        cache,
        waiting: Mutex::new(Some(Vec::new())),
        jobs: Mutex::default(),
        discovering: AtomicBool::new(false),
        working: AtomicBool::new(false),
        saved: Mutex::default(),
        leaving: AtomicBool::new(false),
    });
    tauri::async_runtime::spawn(events::forward(app.clone(), events));

    let handle = app.clone();
    app.device().on_event(move |event| device_event(&handle, event));
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Ok(wifi) = handle.device().wifi().await {
            wifi_known(&handle, wifi);
        }
        let mut paths = handle.device().take_incoming().await.unwrap_or_default();
        paths.extend(system::command_line_files());
        open_files(&handle, paths).await;
    });
    window::create(app, None)?;
    Ok(())
}

/// For telling the printer the end of what it was receiving when the app is closed.
pub const CLOSING_TIME: Duration = Duration::from_secs(4);

fn device_event(app: &AppHandle, event: DeviceEvent) {
    match event {
        DeviceEvent::WifiChanged(wifi) => {
            wifi_known(app, wifi);
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                // Sends the network event by itself.
                app.shell().engine.network_info().await;
                app.shell().engine.refresh_status();
            });
        }
        DeviceEvent::Incoming(paths) => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move { open_files(&app, paths).await });
        }
        DeviceEvent::Visible(visible) => window::visible(app, visible),
        DeviceEvent::CancelJob(id) => app.shell().engine.cancel_job(&id),
        DeviceEvent::Closed => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move { app.shell().engine.end_jobs(system::not_ours, CLOSING_TIME).await });
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let started = Instant::now();
    #[cfg(desktop)]
    log_to_stderr();
    #[cfg(windows)]
    if !system::browser_present() {
        return;
    }
    system::plugins(tauri::Builder::default())
        .manage(started)
        .plugin(tauri_plugin_bp_device::init())
        .invoke_handler(commands::all())
        .on_window_event(window::on_event)
        .setup(|app| start(app.handle()))
        .build(tauri::generate_context!())
        .expect("the window could not be opened")
        .run(system::on_run_event);
}

/// `SWIFTPRINT_LOG=debug`. Never holds document contents or passwords; see docs/ARCHITECTURE.md.
#[cfg(desktop)]
fn log_to_stderr() {
    let level = std::env::var("SWIFTPRINT_LOG").ok().and_then(|v| v.parse().ok()).unwrap_or(tracing::Level::WARN);
    let _ = tracing_subscriber::fmt().with_max_level(level).with_writer(std::io::stderr).try_init();
}
