//! The phone's own file chooser, Downloads folder and share sheet, and a program that can outlive
//! its window.
use crate::android::print_service_connected;
use crate::{commands, files, lock, page_gone, window, ShellExt};
use bp_types::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Mutex;
use tauri::{AppHandle, Builder, Manager, RunEvent, WindowEvent, Wry};
use tauri_plugin_bp_device::DeviceExt;

/// The print service may have made it already.
pub use crate::android::engine;

pub fn plugins(builder: Builder<Wry>) -> Builder<Wry> {
    builder
}

/// A screen that was opened while the one before it was still closing.
static NEXT_ACTIVITY: Mutex<Option<i32>> = Mutex::new(None);

/// The user can leave the app for good while a job runs. The program then goes on without a
/// window, and gets a new one when the app is opened again.
/// Jobs of other apps are Android's to end.
pub fn not_ours(id: &str) -> bool {
    crate::android::is_system_job(id)
}

pub fn on_run_event(app: &AppHandle, event: RunEvent) {
    match event {
        RunEvent::WindowEvent { event: WindowEvent::Destroyed, .. } => page_gone(app),
        // The last window is gone.
        RunEvent::ExitRequested { code: None, api, .. } => {
            let next = lock(&NEXT_ACTIVITY).take();
            if next.is_some() || app.shell().working.load(Ordering::Relaxed) || print_service_connected() {
                api.prevent_exit();
            }
            if let Some(activity) = next {
                open_window(app, activity);
            }
        }
        RunEvent::ActivityRequested { activity_id, .. } => {
            if app.get_webview_window(window::LABEL).is_some() {
                *lock(&NEXT_ACTIVITY) = Some(activity_id);
            } else {
                open_window(app, activity_id);
            }
        }
        _ => {}
    }
}

/// Not from within the event loop, which has to do the work.
fn open_window(app: &AppHandle, activity: i32) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = window::create(&app, Some(activity)) {
            tracing::error!("no window for activity {activity}: {e}");
        }
    });
}

pub fn command_line_files() -> Vec<PathBuf> {
    Vec::new()
}

fn windows_only<T>() -> Result<T> {
    Err(AppError::new(ErrorCode::NotSupportedHere, "Windows only"))
}

pub async fn pick_files(app: &AppHandle) -> Result<Vec<PathBuf>> {
    app.device().pick_files().await
}

pub async fn pick_driver(_app: &AppHandle) -> Result<Option<PathBuf>> {
    windows_only()
}

pub async fn open_driver_page(_app: &AppHandle) -> Result<()> {
    windows_only()
}

pub async fn save_scan(app: &AppHandle, page_ids: &[String], format: ExportFormat, name: &str) -> Result<Option<String>> {
    let paths = commands::export_to_cache(app, page_ids, format, name).await?;
    to_downloads(app, &paths).await
}

pub async fn share(app: &AppHandle, paths: Vec<PathBuf>) -> Result<()> {
    app.device().share(&paths).await
}

pub async fn export_report(app: &AppHandle) -> Result<Option<String>> {
    let shell = app.shell();
    let dest = files::new_export_folder(&shell.cache)?.join(format!("{}.txt", files::REPORT));
    let path = shell.engine.export_report(&dest).await?;
    to_downloads(app, &[path]).await
}

pub async fn export_document(app: &AppHandle, path: &Path, pages: &[u32], name: &str) -> Result<Option<String>> {
    let shell = app.shell();
    let dest = files::new_export_folder(&shell.cache)?.join(format!("{name}.pdf"));
    let made = shell.engine.export_document(path, pages, &dest).await?;
    to_downloads(app, &[made]).await
}

pub async fn open_saved(app: &AppHandle) -> Result<()> {
    app.device().open_downloads().await
}

/// Copies the files out and removes ours, whether that worked or not.
async fn to_downloads(app: &AppHandle, paths: &[PathBuf]) -> Result<Option<String>> {
    let place = app.device().save_to_downloads(paths).await;
    if let Some(dir) = paths.first().and_then(|p| p.parent()) {
        let _ = tokio::fs::remove_dir_all(dir).await;
    }
    place.map(Some)
}
