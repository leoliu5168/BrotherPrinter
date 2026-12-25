//! The phone. The work is done in Kotlin, in `android/`; this passes the questions on.
//!
//! What needs an answer goes through Tauri to `DevicePlugin`, and only arrives while there is an
//! activity. The rest goes to `Bridge` directly, for jobs go on when the activity has ended.
use crate::wire::{error_code, Enabled, Event, Paths, Place, Wifi};
use crate::{DeviceEvent, JobNotice, WifiInfo};
use bp_types::{AppError, ErrorCode, Result};
use jni::objects::{GlobalRef, JClass, JObject};
use jni::{JNIEnv, JavaVM};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};
use std::future::Future;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::OnceLock;
use std::task::{Context, Waker};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::plugin::mobile::PluginInvokeError;
use tauri::plugin::{PluginApi, PluginHandle};
use tauri::{AppHandle, Runtime};

pub struct Device<R: Runtime>(PluginHandle<R>);

pub(crate) fn create<R: Runtime>(_app: &AppHandle<R>, api: PluginApi<R, ()>) -> std::result::Result<Device<R>, Box<dyn std::error::Error>> {
    let device = Device(api.register_android_plugin("tw.swiftprint.device", "DevicePlugin")?);
    if BRIDGE.get().is_none() {
        // Without it there are no notifications and no dark bars, but everything else works.
        match Bridge::find() {
            Ok(bridge) => drop(BRIDGE.set(bridge)),
            Err(e) => tracing::error!("no way to talk to Kotlin: {e}"),
        }
    }
    Ok(device)
}

static BRIDGE: OnceLock<Bridge> = OnceLock::new();

/// Kotlin's `Bridge.tell`.
struct Bridge {
    vm: JavaVM,
    class: GlobalRef,
}

impl Bridge {
    fn find() -> jni::errors::Result<Self> {
        let context = ndk_context::android_context();
        // SAFETY: tao has set both when the first activity was created, before any plugin; the
        // context is a global reference to the application, which is never released.
        let (vm, app) = unsafe { (JavaVM::from_raw(context.vm().cast())?, JObject::from_raw(context.context().cast())) };
        let class = {
            let mut env = vm.attach_current_thread_as_daemon()?;
            env.with_local_frame(8, |env| {
                // By itself a thread that did not come from Java only finds Android's own classes.
                let loader = env.call_method(&app, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])?.l()?;
                let name = env.new_string("tw.swiftprint.device.Bridge")?;
                let class = env.call_method(&loader, "loadClass", "(Ljava/lang/String;)Ljava/lang/Class;", &[(&name).into()])?.l()?;
                env.new_global_ref(class)
            })
            // A Java exception that is left pending ends the app at the next call.
            .inspect_err(|_| drop(env.exception_clear()))?
        };
        Ok(Self { vm, class })
    }

    fn tell(&self, command: &str, args: &Value) -> jni::errors::Result<()> {
        let mut env = self.vm.attach_current_thread_as_daemon()?;
        // A thread of ours never returns to Java, so nobody else would free the two strings.
        env.with_local_frame(4, |env| {
            let command = env.new_string(command)?;
            let args = env.new_string(args.to_string())?;
            let class: &JClass = self.class.as_obj().into();
            env.call_static_method(class, "tell", "(Ljava/lang/String;Ljava/lang/String;)V", &[(&command).into(), (&args).into()])?;
            Ok(())
        })
    }
}

/// Makes [`tell`] work before there is an activity, or without one. Called from Kotlin.
pub fn attach(env: &mut JNIEnv) -> jni::errors::Result<()> {
    if BRIDGE.get().is_none() {
        let class = env.find_class("tw/swiftprint/device/Bridge")?;
        let _ = BRIDGE.set(Bridge { vm: env.get_java_vm()?, class: env.new_global_ref(class)? });
    }
    Ok(())
}

/// Passes something on to `Bridge.kt`; in order, and without an answer.
pub fn tell(command: &str, args: &Value) {
    if let Err(e) = BRIDGE.get().map_or(Ok(()), |b| b.tell(command, args)) {
        tracing::error!("{command}: {e}");
    }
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
    /// Whether other apps can print with us. None when Android does not tell.
    pub async fn print_service_enabled(&self) -> Result<Option<bool>> {
        self.ask::<Enabled>("printServiceEnabled", ()).await.map(|e| e.enabled)
    }
    /// Android's page where print services are switched on and off.
    pub async fn open_print_service_settings(&self) -> Result<()> {
        self.ask("openPrintServiceSettings", ()).await
    }
    /// Shows Downloads/SwiftPrint in the phone's file manager.
    pub async fn open_downloads(&self) -> Result<()> {
        self.ask("openDownloads", ()).await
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
        tell("setMulticast", &json!({ "on": on }));
    }
    pub fn keep_screen_on(&self, on: bool) {
        tell("keepScreenOn", &json!({ "on": on }));
    }
    /// Colour of the icons in the system bars, and of the area behind them.
    pub fn set_dark(&self, dark: bool) {
        tell("setDark", &json!({ "dark": dark }));
    }
    /// While there is a job to show, the app keeps running when the user leaves it. None ends that.
    pub fn show_job(&self, job: Option<&JobNotice>) {
        tell("job", &json!({ "job": job }));
    }
    /// How a job ended, for a user who is not looking at the app; otherwise nothing happens.
    pub fn job_ended(&self, id: &str, title: &str, text: &str) {
        tell("jobEnded", &json!({ "id": id, "title": title, "text": text }));
    }
    /// One handler; a second one replaces the first. Called one event at a time, on a thread that
    /// does nothing else.
    pub fn on_event(&self, handler: impl Fn(DeviceEvent) + Send + Sync + 'static) {
        let channel = Channel::<InvokeResponseBody>::new(move |body| {
            handler(body.deserialize::<Event>()?.into());
            Ok(())
        });
        // The first poll hands the command over, so it is there before any command that follows;
        // a spawned task could be overtaken. There is no answer worth waiting for.
        let watch = pin!(self.0.run_mobile_plugin_async::<()>("watch", json!({ "channel": channel })));
        let _ = watch.poll(&mut Context::from_waker(Waker::noop()));
    }
}
