//! Dialogs, file manager and browser of a computer.
use crate::{files, window, ShellExt};
use bp_engine::{Engine, EngineConfig, Event};
use bp_types::*;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Builder, Manager, RunEvent, Wry};
use tauri_plugin_dialog::{DialogExt, FileDialogBuilder, FilePath};
use tauri_plugin_opener::OpenerExt;
use tokio::sync::{mpsc::UnboundedReceiver, oneshot};

const DRIVER_PAGE: &str = "https://support.brother.com/g/b/downloadtop.aspx?c=tw&lang=zh&prod=dcp1610w_eu_as";
const PICTURES: [&str; 5] = ["jpg", "jpeg", "png", "webp", "bmp"];
const OFFICE: [&str; 6] = ["docx", "doc", "pptx", "ppt", "xlsx", "xls"];

/// It takes the runtime it is created in for its own tasks.
pub fn engine(config: EngineConfig) -> (Engine, UnboundedReceiver<Event>) {
    tauri::async_runtime::block_on(async { Engine::new(config) })
}

/// Every job here is the app's own.
pub fn not_ours(_id: &str) -> bool {
    false
}

/// Closing in the middle of a page would leave the printer waiting for the rest of it, and it would
/// take the next job for that. The window is gone at once; the process follows when the printer
/// knows that this was all.
pub fn on_run_event(app: &AppHandle, event: RunEvent) {
    if let RunEvent::ExitRequested { code: None, api, .. } = event {
        if app.shell().engine.is_busy() {
            api.prevent_exit();
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                app.shell().engine.end_jobs(not_ours, crate::CLOSING_TIME).await;
                app.exit(0);
            });
        }
    }
}

pub fn plugins(builder: Builder<Wry>) -> Builder<Wry> {
    builder
        // First, so that a second start ends before it touches the first one's files.
        .plugin(tauri_plugin_single_instance::init(|app, args, cwd| {
            window::to_front(app);
            let paths = files::from_arguments(args.iter().skip(1), Path::new(&cwd));
            let app = app.clone();
            tauri::async_runtime::spawn(async move { crate::open_files(&app, paths).await });
        }))
        .plugin(tauri_plugin_dialog::init())
        // Only used from here; the page has no permission for it.
        .plugin(tauri_plugin_opener::Builder::new().open_js_links_on_click(false).build())
}

/// The installer brings WebView2 along. The bare exe on an old Windows 10 would otherwise just
/// not start, without a word.
#[cfg(windows)]
pub fn browser_present() -> bool {
    use windows::core::w;
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION};
    let present = tauri::webview_version().is_ok();
    if !present {
        let text = w!("這台電腦缺少 Microsoft Edge WebView2，SwiftPrint 需要它才能顯示畫面。\n\n請改用 SwiftPrint 安裝程式，它會自動補上；或從 Microsoft 網站下載「WebView2 Runtime」安裝後再開啟。");
        // SAFETY: both texts are static and end with a zero; no owner window.
        unsafe { MessageBoxW(None, text, w!("SwiftPrint 印表助手"), MB_ICONINFORMATION) };
    }
    present
}

pub fn command_line_files() -> Vec<PathBuf> {
    files::from_arguments(std::env::args_os().skip(1), &std::env::current_dir().unwrap_or_default())
}

fn internal(e: impl std::fmt::Display) -> AppError {
    AppError::new(ErrorCode::Internal, e.to_string())
}

fn dialog(app: &AppHandle, title: &str) -> FileDialogBuilder<Wry> {
    let dialog = app.dialog().file().set_title(title);
    match app.get_webview_window(window::LABEL) {
        Some(window) => dialog.set_parent(&window),
        None => dialog,
    }
}

/// Shows a dialog without occupying a thread while it is open. None = the user backed out.
async fn ask<T: Send + 'static>(show: impl FnOnce(Box<dyn FnOnce(Option<T>) + Send>)) -> Option<T> {
    let (answer, answered) = oneshot::channel();
    show(Box::new(move |choice| {
        let _ = answer.send(choice);
    }));
    answered.await.ok().flatten()
}

fn local(path: FilePath) -> Result<PathBuf> {
    path.into_path().map_err(|e| AppError::new(ErrorCode::FileAccess, e.to_string()))
}

pub async fn pick_files(app: &AppHandle) -> Result<Vec<PathBuf>> {
    let all: Vec<&str> = ["pdf", "txt"].iter().chain(&PICTURES).chain(&OFFICE).copied().collect();
    let dialog = dialog(app, "選擇要列印的檔案")
        .add_filter("可列印的檔案", &all)
        .add_filter("PDF 文件", &["pdf"])
        .add_filter("圖片", &PICTURES)
        .add_filter("Word、PowerPoint、Excel", &OFFICE)
        .add_filter("純文字", &["txt"]);
    let paths = ask(|answer| dialog.pick_files(answer)).await;
    paths.unwrap_or_default().into_iter().map(local).collect()
}

pub async fn pick_driver(app: &AppHandle) -> Result<Option<PathBuf>> {
    let dialog = dialog(app, "選擇 Brother 驅動程式").add_filter("驅動程式安裝檔", &["exe", "inf", "cab", "zip"]);
    ask(|answer| dialog.pick_file(answer)).await.map(local).transpose()
}

/// Asks where to save, starting where the user saved last.
async fn ask_place(app: &AppHandle, title: &str, name: &str, kind: &str, ext: &str) -> Result<Option<PathBuf>> {
    let engine = &app.shell().engine;
    let mut dialog = dialog(app, title).set_file_name(format!("{name}.{ext}")).add_filter(kind, &[ext]);
    if let Some(dir) = engine.settings().save_dir {
        dialog = dialog.set_directory(dir);
    }
    let Some(path) = ask(|answer| dialog.save_file(answer)).await else { return Ok(None) };
    let mut path = local(path)?;
    // GTK does not add the ending. If that would hit another file, keep what was confirmed.
    if path.extension().is_none() && !path.with_extension(ext).exists() {
        path.set_extension(ext);
    }
    let mut settings = engine.settings();
    settings.save_dir = path.parent().map(Path::to_path_buf);
    if let Err(e) = engine.save_settings(settings) {
        tracing::warn!("the folder will not be remembered: {e}");
    }
    Ok(Some(path))
}

pub async fn save_scan(app: &AppHandle, page_ids: &[String], format: ExportFormat, name: &str) -> Result<Option<String>> {
    let kind = match format {
        ExportFormat::Pdf | ExportFormat::PdfSmall => "PDF 文件",
        ExportFormat::Jpg => "JPG 圖片",
        ExportFormat::Png => "PNG 圖片",
    };
    let Some(mut dest) = ask_place(app, "儲存掃描", name, kind, files::extension(format)).await? else {
        return Ok(None);
    };
    if !format.is_pdf() && page_ids.len() > 1 {
        dest = files::free_for_numbering(&dest, page_ids.len());
    }
    let first = app.shell().engine.export_scan(page_ids, format, &dest).await?;
    *crate::lock(&app.shell().saved) = Some(first.clone());
    Ok(Some(first.display().to_string()))
}

pub async fn export_document(app: &AppHandle, path: &Path, pages: &[u32], name: &str) -> Result<Option<String>> {
    let Some(dest) = ask_place(app, "匯出新檔", name, "PDF 文件", "pdf").await? else {
        return Ok(None);
    };
    // The file that is being read must not be written over.
    if dest.canonicalize().is_ok_and(|d| path.canonicalize().is_ok_and(|p| p == d)) {
        return Err(AppError::new(ErrorCode::FileAccess, "this is the original file, please choose another name"));
    }
    let made = app.shell().engine.export_document(path, pages, &dest).await?;
    *crate::lock(&app.shell().saved) = Some(made.clone());
    Ok(Some(made.display().to_string()))
}

/// Shows what was saved last in its folder, ready to be copied.
pub async fn open_saved(app: &AppHandle) -> Result<()> {
    let saved = crate::lock(&app.shell().saved).clone();
    match saved {
        Some(path) => share(app, vec![path]).await,
        None => Ok(()),
    }
}

/// Computers have no common way to share: show the files, ready to be dragged anywhere.
pub async fn share(app: &AppHandle, paths: Vec<PathBuf>) -> Result<()> {
    let app = app.clone();
    let work = move || app.opener().reveal_items_in_dir(&paths);
    tauri::async_runtime::spawn_blocking(work).await.map_err(internal)?.map_err(internal)
}

pub async fn open_driver_page(app: &AppHandle) -> Result<()> {
    let app = app.clone();
    let work = move || app.opener().open_url(DRIVER_PAGE, None::<&str>);
    tauri::async_runtime::spawn_blocking(work).await.map_err(internal)?.map_err(internal)
}

pub async fn export_report(app: &AppHandle) -> Result<Option<String>> {
    match ask_place(app, "儲存診斷報告", files::REPORT, "文字檔", "txt").await? {
        Some(dest) => {
            let path = app.shell().engine.export_report(&dest).await?;
            *crate::lock(&app.shell().saved) = Some(path.clone());
            Ok(Some(path.display().to_string()))
        }
        None => Ok(None),
    }
}
