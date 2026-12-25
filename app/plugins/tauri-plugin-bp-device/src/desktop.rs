//! No phone here.
use crate::{DeviceEvent, JobNotice, WifiInfo};
use bp_types::{AppError, ErrorCode, Result};
use std::marker::PhantomData;
use std::path::PathBuf;
use tauri::plugin::PluginApi;
use tauri::{AppHandle, Runtime};

fn unsupported<T>() -> Result<T> {
    Err(AppError::new(ErrorCode::NotSupportedHere, "Android only"))
}

pub struct Device<R: Runtime>(PhantomData<fn() -> R>);

pub(crate) fn create<R: Runtime>(_app: &AppHandle<R>, _api: PluginApi<R, ()>) -> std::result::Result<Device<R>, Box<dyn std::error::Error>> {
    Ok(Device(PhantomData))
}

impl<R: Runtime> Device<R> {
    pub async fn wifi(&self) -> Result<WifiInfo> {
        unsupported()
    }
    /// Shows the system's permission question. Only on the user's explicit request.
    pub async fn request_wifi_permission(&self) -> Result<WifiInfo> {
        unsupported()
    }
    pub async fn open_wifi_settings(&self) -> Result<()> {
        unsupported()
    }
    /// The system's file chooser; the picks are copied into the cache under their own names.
    pub async fn pick_files(&self) -> Result<Vec<PathBuf>> {
        unsupported()
    }
    /// Whether other apps can print with us. None when Android does not tell.
    pub async fn print_service_enabled(&self) -> Result<Option<bool>> {
        unsupported()
    }
    /// Android's page where print services are switched on and off.
    pub async fn open_print_service_settings(&self) -> Result<()> {
        unsupported()
    }
    /// Shows Downloads/SwiftPrint in the phone's file manager.
    pub async fn open_downloads(&self) -> Result<()> {
        unsupported()
    }
    /// Stores the files in Downloads/SwiftPrint and returns that place in readable form.
    pub async fn save_to_downloads(&self, _files: &[PathBuf]) -> Result<String> {
        unsupported()
    }
    pub async fn share(&self, _files: &[PathBuf]) -> Result<()> {
        unsupported()
    }
    /// Files that started the app or arrived before a handler was set.
    pub async fn take_incoming(&self) -> Result<Vec<PathBuf>> {
        Ok(Vec::new())
    }
    /// Answers to multicast questions only get through while this is on.
    pub fn set_multicast(&self, _on: bool) {}
    pub fn keep_screen_on(&self, _on: bool) {}
    /// Colour of the icons in the system bars, and of the area behind them.
    pub fn set_dark(&self, _dark: bool) {}
    /// While there is a job to show, the app keeps running when the user leaves it. None ends that.
    pub fn show_job(&self, _job: Option<&JobNotice>) {}
    /// How a job ended, for a user who is not looking at the app; otherwise nothing happens.
    pub fn job_ended(&self, _id: &str, _title: &str, _text: &str) {}
    pub fn on_event(&self, _handler: impl Fn(DeviceEvent) + Send + Sync + 'static) {}
}
