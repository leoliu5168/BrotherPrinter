//! The one window: created hidden, shown when it has something to show, quiet while hidden.
use crate::{events, ShellExt};
use bp_types::Theme;
#[cfg(desktop)]
use std::sync::atomic::Ordering;
use std::time::Duration;
use tauri::webview::PageLoadEvent;
use tauri::{AppHandle, DragDropEvent, Manager, Url, WebviewWindowBuilder, Window, WindowEvent};

pub const LABEL: &str = "main";
/// The page reports when its first screen is drawn. A browser may put off drawing while the
/// window is hidden, though, so once loaded the page only gets the time it takes to ask for the
/// settings and lay itself out.
const LOADED: Duration = Duration::from_millis(150);
/// If nothing has happened by now, something is slow or wrong: better seen than hidden.
const ANYWAY: Duration = Duration::from_millis(1500);

/// Replaces the arguments that wry would pass, so its own switches come first: no mini menu and
/// no SmartScreen lookups for a page that is part of the program and cannot navigate away.
/// Then: no second renderer kept ready for a site we never visit, no page kept for "back", and
/// none of the browser services (translation, casting, hints) that run in the background.
/// Sandbox, site isolation, the GPU process and component updates stay as they are.
#[cfg(windows)]
const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,\
SpareRendererForSitePerProcess,BackForwardCache,Translate,MediaRouter,OptimizationHints";

/// `activity`: on Android, the screen that the system has opened for a program already running.
pub fn create(app: &AppHandle, activity: Option<i32>) -> tauri::Result<()> {
    let config = &app.config().app.windows[0];
    let builder = WebviewWindowBuilder::from_config(app, config)?.on_navigation(is_our_page);
    let builder = builder.on_page_load(|window, load| {
        if load.event() == PageLoadEvent::Finished {
            show_after(window.app_handle(), LOADED);
        }
    });
    #[cfg(windows)]
    let builder = builder.additional_browser_args(BROWSER_ARGS);
    #[cfg(target_os = "android")]
    let builder = match activity {
        Some(id) => builder.activity_id(id),
        None => builder,
    };
    #[cfg(not(target_os = "android"))]
    let _ = activity;
    #[cfg(desktop)]
    let builder = builder.theme(forced(app.shell().engine.settings().theme));
    builder.build()?;

    show_after(app, ANYWAY);
    Ok(())
}

fn show_after(app: &AppHandle, delay: Duration) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(delay).await;
        if !app.shell().page_ready() {
            show(&app);
        }
    });
}

/// The commands are for our own page only, and there is no link that leads elsewhere.
fn is_our_page(url: &Url) -> bool {
    let dev = cfg!(debug_assertions) && url.host_str() == Some("127.0.0.1");
    url.scheme() == "tauri" || url.host_str() == Some("tauri.localhost") || dev
}

pub fn show(app: &AppHandle) {
    #[cfg(desktop)]
    if let Some(window) = app.get_webview_window(LABEL) {
        if !window.is_visible().unwrap_or(false) {
            let _ = window.show();
            let _ = window.set_focus();
            tracing::info!("window shown {} ms after the start", app.state::<std::time::Instant>().elapsed().as_millis());
        }
    }
    // A phone shows the page from the start.
    #[cfg(mobile)]
    let _ = app;
}

#[cfg(desktop)]
pub fn to_front(app: &AppHandle) {
    app.shell().leaving.store(false, Ordering::Relaxed);
    if let Some(window) = app.get_webview_window(LABEL) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

pub fn on_event(window: &Window, event: &WindowEvent) {
    let app = window.app_handle();
    match event {
        // Minimising has no event of its own; it comes with these.
        #[cfg(desktop)]
        WindowEvent::Resized(_) | WindowEvent::Focused(_) => {
            // Hidden before its first showing is not "put away": the page is loading.
            if app.shell().page_ready() {
                visible(app, window.is_visible().unwrap_or(true) && !window.is_minimized().unwrap_or(false));
            }
        }
        // Dragged text comes without paths.
        WindowEvent::DragDrop(DragDropEvent::Enter { paths, .. }) if !paths.is_empty() => events::drag_hover(app, true),
        WindowEvent::DragDrop(DragDropEvent::Leave) => events::drag_hover(app, false),
        WindowEvent::DragDrop(DragDropEvent::Drop { paths, .. }) => {
            events::drag_hover(app, false);
            let (app, paths) = (app.clone(), paths.clone());
            tauri::async_runtime::spawn(async move { crate::open_files(&app, paths).await });
        }
        _ => {}
    }
}

/// Nobody is looking: no polling, and on Windows the browser gives back what memory it can.
pub fn visible(app: &AppHandle, visible: bool) {
    app.shell().engine.set_visible(visible);
    #[cfg(windows)]
    memory::set_target(app, visible);
    // The phone may have switched to its night colours meanwhile.
    #[cfg(mobile)]
    if visible && app.shell().page_ready() {
        apply_theme(app, app.shell().engine.settings().theme);
    }
}

#[cfg(desktop)]
fn forced(theme: Theme) -> Option<tauri::Theme> {
    match theme {
        Theme::System => None,
        Theme::Light => Some(tauri::Theme::Light),
        Theme::Dark => Some(tauri::Theme::Dark),
    }
}

/// The page colours itself; this is for what surrounds it.
#[cfg(desktop)]
pub fn apply_theme(app: &AppHandle, theme: Theme) {
    if let Some(window) = app.get_webview_window(LABEL) {
        let _ = window.set_theme(forced(theme));
    }
}

#[cfg(mobile)]
pub fn apply_theme(app: &AppHandle, theme: Theme) {
    use tauri_plugin_bp_device::DeviceExt;
    match theme {
        Theme::Light => app.device().set_dark(false),
        Theme::Dark => app.device().set_dark(true),
        // tao always answers "light" on Android; the page knows.
        Theme::System => {
            let Some(window) = app.get_webview_window(LABEL) else { return };
            let handle = app.clone();
            let _ = window.eval_with_callback("matchMedia('(prefers-color-scheme: dark)').matches", move |answer| {
                handle.device().set_dark(answer.trim() == "true");
            });
        }
    }
}

#[cfg(windows)]
mod memory {
    use std::sync::atomic::{AtomicBool, Ordering};
    use tauri::{AppHandle, Manager};
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
    };
    use windows::core::Interface;

    /// Scripts keep running at the low level, so progress is still followed; caches are dropped
    /// and the rest may be paged out. Older WebView2 versions do not know it: then nothing happens.
    pub fn set_target(app: &AppHandle, visible: bool) {
        static NORMAL: AtomicBool = AtomicBool::new(true);
        if NORMAL.swap(visible, Ordering::Relaxed) == visible {
            return;
        }
        let Some(window) = app.get_webview_window(super::LABEL) else { return };
        let level =
            if visible { COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL } else { COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW };
        let _ = window.with_webview(move |webview| {
            // SAFETY: plain COM calls on the thread that owns the webview, as with_webview promises.
            let result = unsafe {
                webview
                    .controller()
                    .CoreWebView2()
                    .and_then(|w| w.cast::<ICoreWebView2_19>())
                    .and_then(|w| w.SetMemoryUsageTargetLevel(level))
            };
            if let Err(e) = result {
                tracing::debug!("memory target not set: {e}");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_page_itself_can_be_shown() {
        let ours = |url: &str| is_our_page(&url.parse().unwrap());
        assert!(ours("tauri://localhost/index.html"));
        assert!(ours("http://tauri.localhost/"));
        assert!(!ours("https://example.com/"));
        assert!(!ours("https://tauri.localhost.example.com/"));
        assert!(!ours("file:///etc/passwd"));
    }
}
