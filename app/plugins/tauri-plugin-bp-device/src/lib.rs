//! What SwiftPrint needs from the phone itself: Wi-Fi facts, files, sharing, system bars.
//!
//! The API is the same everywhere; on a desktop every call answers `NotSupportedHere` or does
//! nothing, so callers need no `cfg`.
use bp_types::{AppError, ErrorCode, Result, WifiLink};
use std::path::PathBuf;
use tauri::plugin::{Builder, TauriPlugin};
use tauri::{Manager, Runtime};

#[cfg(not(target_os = "android"))]
mod desktop;
#[cfg(target_os = "android")]
mod mobile;
#[cfg(not(target_os = "android"))]
use desktop as imp;
#[cfg(target_os = "android")]
use mobile as imp;

pub use imp::Device;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct WifiInfo {
    pub link: WifiLink,
    /// The name is hidden until the user grants the location permission.
    pub needs_permission: bool,
}

#[derive(Debug, Clone)]
pub enum DeviceEvent {
    /// Joined, left or changed a network.
    WifiChanged(WifiInfo),
    /// Files opened with or shared to the app, already copied into its cache.
    Incoming(Vec<PathBuf>),
    /// The app came to the front or left it.
    Visible(bool),
}

fn unsupported<T>() -> Result<T> {
    Err(AppError::new(ErrorCode::NotSupportedHere, "Android only"))
}

pub trait DeviceExt<R: Runtime> {
    fn device(&self) -> &Device<R>;
}

impl<R: Runtime, T: Manager<R>> DeviceExt<R> for T {
    fn device(&self) -> &Device<R> {
        self.state::<Device<R>>().inner()
    }
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("bp-device")
        .setup(|app, api| {
            app.manage(imp::create(app, api)?);
            Ok(())
        })
        .build()
}
