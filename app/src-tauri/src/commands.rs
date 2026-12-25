//! One-to-one with `app/ui/src/lib/tauri.ts`. Each answers at once or awaits; none blocks.
use crate::{files, system, window, Shell, ShellExt};
use bp_types::*;
use serde::Serialize;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use tauri::ipc::{Invoke, Response};
use tauri::{AppHandle, State};
use tauri_plugin_bp_device::DeviceExt;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppInfo {
    version: String,
    os: &'static str,
    can_setup: bool,
    can_os_scan: bool,
}

pub fn all() -> impl Fn(Invoke) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        app_info,
        get_settings,
        save_settings,
        start_discovery,
        stop_discovery,
        probe_printer,
        select_printer,
        refresh_status,
        get_network_info,
        request_wifi_name,
        pick_files,
        document_info,
        cancel_document,
        document_preview,
        start_print,
        start_scan,
        start_copy,
        print_scanned,
        cancel_job,
        running_jobs,
        page_image,
        card_preview,
        rotate_page,
        delete_page,
        save_scan,
        export_document,
        close_documents,
        share_scan,
        start_diagnostics,
        apply_fix,
        start_setup,
        pick_driver,
        open_driver_page,
        print_service_enabled,
        open_print_service_settings,
        export_report,
        open_saved,
        ui_ready,
    ]
}

#[tauri::command]
async fn app_info(app: AppHandle) -> Result<AppInfo> {
    let os = if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "android") {
        "android"
    } else {
        "linux"
    };
    let windows = bp_windows::SUPPORTED;
    Ok(AppInfo { version: app.package_info().version.to_string(), os, can_setup: windows, can_os_scan: windows })
}

// ------------------------------------------------------ settings, printer ---

#[tauri::command]
async fn get_settings(shell: State<'_, Shell>) -> Result<Settings> {
    Ok(shell.engine.settings())
}

#[tauri::command]
async fn save_settings(app: AppHandle, mut settings: Settings) -> Result<()> {
    let engine = &app.shell().engine;
    // The page works on a copy from when it started. The folder is remembered on our side, and
    // the engine follows the printer to new addresses: an old copy must not undo either.
    let ours = engine.settings();
    settings.save_dir = ours.save_dir;
    if matches!((&settings.printer, &ours.printer), (Some(a), Some(b)) if a.id == b.id) {
        settings.printer = ours.printer;
    }
    let theme = settings.theme;
    engine.save_settings(settings)?;
    window::apply_theme(&app, theme);
    Ok(())
}

#[tauri::command]
async fn start_discovery(app: AppHandle) -> Result<()> {
    let shell = app.shell();
    shell.discovering.store(true, Ordering::Relaxed);
    shell.listen(&app);
    shell.engine.start_discovery();
    Ok(())
}

#[tauri::command]
async fn stop_discovery(app: AppHandle) -> Result<()> {
    let shell = app.shell();
    shell.engine.stop_discovery();
    shell.discovering.store(false, Ordering::Relaxed);
    shell.listen(&app);
    Ok(())
}

#[tauri::command]
async fn probe_printer(shell: State<'_, Shell>, ip: String) -> Result<Printer> {
    // A mistyped address is as unreachable as one where nobody answers.
    let ip: IpAddr = ip.trim().parse().map_err(|_| AppError::new(ErrorCode::Unreachable, "not an IP address"))?;
    shell.engine.probe_printer(ip).await
}

#[tauri::command]
async fn select_printer(shell: State<'_, Shell>, printer: Printer) -> Result<()> {
    shell.engine.select_printer(printer)
}

#[tauri::command]
async fn refresh_status(shell: State<'_, Shell>) -> Result<()> {
    shell.engine.refresh_status();
    Ok(())
}

#[tauri::command]
async fn get_network_info(app: AppHandle) -> Result<NetworkInfo> {
    if let Ok(wifi) = app.device().wifi().await {
        crate::wifi_known(&app, wifi);
    }
    Ok(app.shell().engine.network_info().await)
}

#[tauri::command]
async fn request_wifi_name(app: AppHandle) -> Result<()> {
    let wifi = app.device().request_wifi_permission().await?;
    crate::wifi_known(&app, wifi);
    // The page learns of it through the network event.
    app.shell().engine.network_info().await;
    Ok(())
}

// -------------------------------------------------------------- documents ---

#[tauri::command]
async fn pick_files(app: AppHandle) -> Result<Vec<PathBuf>> {
    let paths = files::only_files(system::pick_files(&app).await?);
    app.shell().allowed.add(&paths);
    Ok(paths)
}

#[tauri::command]
async fn document_info(shell: State<'_, Shell>, path: PathBuf, password: Option<String>) -> Result<DocumentInfo> {
    shell.allowed.check(&path)?;
    shell.engine.document_info(&path, password.as_deref()).await
}

/// The pages that are left after some were taken out, as a new file. The document stays as it is.
#[tauri::command]
async fn export_document(app: AppHandle, path: PathBuf, pages: Vec<u32>, name: String) -> Result<Option<String>> {
    app.shell().allowed.check(&path)?;
    system::export_document(&app, &path, &pages, &files::safe_name(&name)).await
}

/// The user has put these documents away. A job may still need them; then they go at the next start.
#[tauri::command]
async fn close_documents(shell: State<'_, Shell>, paths: Vec<PathBuf>) -> Result<()> {
    if !shell.working.load(std::sync::atomic::Ordering::Relaxed) {
        // Our own files are in a folder next to the plugin's.
        if let Some(cache) = shell.cache.parent() {
            paths.iter().for_each(|path| files::drop_copy(cache, path));
        }
    }
    Ok(())
}

#[tauri::command]
async fn cancel_document(shell: State<'_, Shell>) -> Result<()> {
    shell.engine.cancel_document();
    Ok(())
}

#[tauri::command]
async fn document_preview(shell: State<'_, Shell>, path: PathBuf, page: u32, max_px: u32) -> Result<Response> {
    shell.allowed.check(&path)?;
    shell.engine.document_preview(&path, page, max_px).await.map(Response::new)
}

// ------------------------------------------------------------------- jobs ---

#[tauri::command]
async fn start_print(shell: State<'_, Shell>, request: PrintRequest) -> Result<String> {
    shell.allowed.check(&request.path)?;
    shell.engine.start_print(request)
}

#[tauri::command]
async fn start_scan(shell: State<'_, Shell>, request: ScanRequest) -> Result<String> {
    shell.engine.start_scan(request)
}

#[tauri::command]
async fn start_copy(shell: State<'_, Shell>, request: CopyRequest) -> Result<String> {
    shell.engine.start_copy(request)
}

#[tauri::command]
async fn print_scanned(shell: State<'_, Shell>, page_ids: Vec<String>, options: PrintOptions) -> Result<String> {
    shell.engine.print_scanned(page_ids, options)
}

#[tauri::command]
async fn cancel_job(shell: State<'_, Shell>, id: String) -> Result<()> {
    shell.engine.cancel_job(&id);
    Ok(())
}

/// For a page that is opened while something runs: it must not go on unseen.
#[tauri::command]
async fn running_jobs(shell: State<'_, Shell>) -> Result<Vec<JobUpdate>> {
    Ok(shell.engine.running_jobs())
}

// ---------------------------------------------------------- scanned pages ---

#[tauri::command]
async fn page_image(shell: State<'_, Shell>, page_id: String, max_px: u32) -> Result<Response> {
    shell.engine.page_image(&page_id, max_px).await.map(Response::new)
}

#[tauri::command]
async fn card_preview(shell: State<'_, Shell>, side: CopySide) -> Result<Response> {
    shell.engine.card_preview(side).await.map(Response::new)
}

#[tauri::command]
async fn rotate_page(shell: State<'_, Shell>, page_id: String) -> Result<ScannedPage> {
    shell.engine.rotate_page(&page_id).await
}

#[tauri::command]
async fn delete_page(shell: State<'_, Shell>, page_id: String) -> Result<()> {
    shell.engine.delete_page(&page_id)
}

#[tauri::command]
async fn save_scan(app: AppHandle, page_ids: Vec<String>, format: ExportFormat, name: String) -> Result<Option<String>> {
    system::save_scan(&app, &page_ids, format, &files::safe_name(&name)).await
}

#[tauri::command]
async fn share_scan(app: AppHandle, page_ids: Vec<String>, format: ExportFormat, name: String) -> Result<()> {
    let paths = export_to_cache(&app, &page_ids, format, &files::safe_name(&name)).await?;
    system::share(&app, paths).await
}

/// Writes the pages under their final name into a folder of their own; one file or several.
pub async fn export_to_cache(app: &AppHandle, page_ids: &[String], format: ExportFormat, name: &str) -> Result<Vec<PathBuf>> {
    let shell = app.shell();
    let dir = files::new_export_folder(&shell.cache)?;
    let dest = dir.join(format!("{name}.{}", files::extension(format)));
    shell.engine.export_scan(page_ids, format, &dest).await?;
    Ok(files::in_order(&dir))
}

// -------------------------------------------------- diagnostics and setup ---

#[tauri::command]
async fn start_diagnostics(shell: State<'_, Shell>) -> Result<()> {
    shell.engine.start_diagnostics();
    Ok(())
}

#[tauri::command]
async fn apply_fix(app: AppHandle, fix: FixId) -> Result<()> {
    if fix == FixId::OpenWifiSettings && cfg!(target_os = "android") {
        return app.device().open_wifi_settings().await;
    }
    app.shell().engine.apply_fix(fix).await
}

#[tauri::command]
async fn start_setup(shell: State<'_, Shell>, request: SetupRequest) -> Result<String> {
    if let Some(path) = &request.driver_path {
        shell.allowed.check(path)?;
    }
    shell.engine.start_setup(request)
}

#[tauri::command]
async fn pick_driver(app: AppHandle) -> Result<Option<PathBuf>> {
    let path = system::pick_driver(&app).await?;
    app.shell().allowed.add(path.as_slice());
    Ok(path)
}

#[tauri::command]
async fn open_driver_page(app: AppHandle) -> Result<()> {
    system::open_driver_page(&app).await
}

/// Android: whether other apps can print with us. None when the system does not tell.
#[tauri::command]
async fn print_service_enabled(app: AppHandle) -> Result<Option<bool>> {
    app.device().print_service_enabled().await
}

#[tauri::command]
async fn open_print_service_settings(app: AppHandle) -> Result<()> {
    app.device().open_print_service_settings().await
}

#[tauri::command]
async fn export_report(app: AppHandle) -> Result<Option<String>> {
    system::export_report(&app).await
}

#[tauri::command]
async fn open_saved(app: AppHandle) -> Result<()> {
    system::open_saved(&app).await
}

#[tauri::command]
async fn ui_ready(app: AppHandle) -> Result<()> {
    window::show(&app);
    window::apply_theme(&app, app.shell().engine.settings().theme);
    crate::page_ready(&app);
    Ok(())
}
