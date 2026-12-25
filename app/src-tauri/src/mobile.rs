//! The phone's own file chooser, Downloads folder and share sheet.
use crate::{commands, files, ShellExt};
use bp_types::*;
use std::path::PathBuf;
use tauri::{AppHandle, Builder, Wry};
use tauri_plugin_bp_device::DeviceExt;

pub fn plugins(builder: Builder<Wry>) -> Builder<Wry> {
    builder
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

/// Copies the files out and removes ours, whether that worked or not.
async fn to_downloads(app: &AppHandle, paths: &[PathBuf]) -> Result<Option<String>> {
    let place = app.device().save_to_downloads(paths).await;
    if let Some(dir) = paths.first().and_then(|p| p.parent()) {
        let _ = tokio::fs::remove_dir_all(dir).await;
    }
    place.map(Some)
}
