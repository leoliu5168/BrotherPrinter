//! What SwiftPrint needs from the phone itself: Wi-Fi facts, files, sharing, system bars.
//!
//! The API is the same everywhere; on a desktop every call answers `NotSupportedHere` or does
//! nothing, so callers need no `cfg`.
use bp_types::WifiLink;
use std::path::PathBuf;
use tauri::plugin::{Builder, TauriPlugin};
use tauri::{Manager, Runtime};

#[cfg(not(target_os = "android"))]
mod desktop;
#[cfg(target_os = "android")]
mod mobile;
#[cfg(any(target_os = "android", test))]
mod wire;
#[cfg(not(target_os = "android"))]
use desktop as imp;
#[cfg(target_os = "android")]
use mobile as imp;

pub use imp::Device;
#[cfg(target_os = "android")]
pub use mobile::{attach, tell};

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
    /// "Cancel" was pressed in the notification of this job.
    CancelJob(String),
    /// The app was swiped away: that means stop, not "go on in the background".
    Closed,
}

/// A job as the phone's notification shows it, in the user's words.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(target_os = "android", derive(serde::Serialize))]
pub struct JobNotice {
    pub id: String,
    pub title: String,
    pub text: String,
    /// 0..=100, None while it is unknown.
    pub progress: Option<u8>,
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
