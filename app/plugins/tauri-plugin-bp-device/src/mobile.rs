//! The phone. The work is done in Kotlin, in `android/`; this passes the questions on.
use crate::wire::{error_code, Event, Paths, Place, Wifi};
use crate::{DeviceEvent, WifiInfo};
use bp_types::{AppError, ErrorCode, Result};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::json;
use std::future::Future;
use std::path::PathBuf;
use std::pin::pin;
use std::task::{Context, Waker};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::plugin::mobile::PluginInvokeError;
use tauri::plugin::{PluginApi, PluginHandle};
use tauri::{AppHandle, Runtime};

pub struct Device<R: Runtime>(PluginHandle<R>);

pub(crate) fn create<R: Runtime>(_app: &AppHandle<R>, api: PluginApi<R, ()>) -> std::result::Result<Device<R>, Box<dyn std::error::Error>> {
    Ok(Device(api.register_android_plugin("tw.swiftprint.device", "DevicePlugin")?))
}

fn error(e: PluginInvokeError) -> AppError {
    match e {
        PluginInvokeError::InvokeRejected(r) => AppError::new(error_code(r.code), r.message.unwrap_or_default()),
        other => AppError::new(ErrorCode::Internal, other.to_string()),
    }
}

impl<R: Runtime> Device<R> {
    async fn ask<T: DeserializeOwned>(&self, command: &str, args: impl Serialize) -> Result<T> {
        self.0.run_mobile_plugin_async(command, args).await.map_err(error)
    }

    /// For what has no answer worth waiting for. The first poll hands the command over, so that
    /// commands arrive in the order they were given; a spawned task could be overtaken.
    fn tell(&self, command: &str, args: impl Serialize) {
        let _ = pin!(self.0.run_mobile_plugin_async::<()>(command, args)).poll(&mut Context::from_waker(Waker::noop()));
    }

    pub async fn wifi(&self) -> Result<WifiInfo> {
        self.ask::<Wifi>("wifi", ()).await.map(Into::into)
    }
    /// Shows the system's permission question. Only on the user's explicit request. Where a
    /// question would not help, opens the settings page that does and waits for the user's return.
    pub async fn request_wifi_permission(&self) -> Result<WifiInfo> {
        self.ask::<Wifi>("requestWifiPermission", ()).await.map(Into::into)
    }
    pub async fn open_wifi_settings(&self) -> Result<()> {
        self.ask("openWifiSettings", ()).await
    }
    /// The system's file chooser; the picks are copied into the cache under their own names.
    /// Empty when the user changed their mind.
    pub async fn pick_files(&self) -> Result<Vec<PathBuf>> {
        self.ask::<Paths<_>>("pickFiles", ()).await.map(|p| p.paths)
    }
    /// Stores the files in Downloads/SwiftPrint and returns that place in readable form.
    pub async fn save_to_downloads(&self, files: &[PathBuf]) -> Result<String> {
        self.ask::<Place>("saveToDownloads", Paths { paths: files }).await.map(|p| p.place)
    }
    /// The files must be in the app's cache or files folder and stay there: the other app reads
    /// them after this has returned.
    pub async fn share(&self, files: &[PathBuf]) -> Result<()> {
        self.ask("share", Paths { paths: files }).await
    }
    /// Files that started the app or arrived before a handler was set.
    pub async fn take_incoming(&self) -> Result<Vec<PathBuf>> {
        self.ask::<Paths<_>>("takeIncoming", ()).await.map(|p| p.paths)
    }
    /// Answers to multicast questions only get through while this is on.
    pub fn set_multicast(&self, on: bool) {
        self.tell("setMulticast", json!({ "on": on }));
    }
    pub fn keep_screen_on(&self, on: bool) {
        self.tell("keepScreenOn", json!({ "on": on }));
    }
    /// Colour of the icons in the system bars, and of the area behind them.
    pub fn set_dark(&self, dark: bool) {
        self.tell("setDark", json!({ "dark": dark }));
    }
    /// One handler; a second one replaces the first. Called one event at a time, on a thread that
    /// does nothing else.
    pub fn on_event(&self, handler: impl Fn(DeviceEvent) + Send + Sync + 'static) {
        let channel = Channel::<InvokeResponseBody>::new(move |body| {
            handler(body.deserialize::<Event>()?.into());
            Ok(())
        });
        self.tell("watch", json!({ "channel": channel }));
    }
}
