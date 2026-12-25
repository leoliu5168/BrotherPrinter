//! One engine for the whole process, and the print service for all other apps.
//!
//! The app and the print service can each be there without the other, and come and go in any
//! order. Whichever is first makes the engine; nobody takes it away again, for the process belongs
//! to Android. Its tasks run on Tauri's runtime, which is a static too and needs no Tauri app.
//! With nobody looking the engine does not poll, so it costs nothing while it waits.
use crate::{lock, notice, ports};
use bp_engine::{Engine, EngineConfig, Event};
use bp_types::*;
use jni::objects::{JObject, JString};
use jni::sys::jstring;
use jni::JNIEnv;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri_plugin_bp_device::{attach, tell};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

static ENGINE: OnceLock<Engine> = OnceLock::new();
static APP: Mutex<App> = Mutex::new(App { events: None, running: BTreeMap::new() });
static SERVICE: Mutex<Service> = Mutex::new(Service {
    connected: false,
    searching: false,
    found: BTreeMap::new(),
    jobs: BTreeMap::new(),
    all_jobs: BTreeSet::new(),
});

/// The Tauri app, from the moment it has started.
struct App {
    events: Option<UnboundedSender<Event>>,
    /// What it has to be told when it starts in the middle of a job.
    running: BTreeMap<String, JobUpdate>,
}

struct Service {
    /// Android has bound it: a print dialog is open, or jobs are on their way.
    connected: bool,
    searching: bool,
    found: BTreeMap<String, Printer>,
    /// By the engine's id.
    jobs: BTreeMap<String, SystemJob>,
    /// Ids of the ended ones too.
    all_jobs: BTreeSet<String>,
}

fn shared(config: impl FnOnce() -> EngineConfig) -> &'static Engine {
    ENGINE.get_or_init(|| {
        // The engine takes the runtime it is created in for its own tasks.
        let (engine, events) = tauri::async_runtime::block_on(async { Engine::new(config()) });
        engine.set_visible(false);
        tauri::async_runtime::spawn(deliver(events));
        engine
    })
}

/// For the app: the engine, and its events from now on.
pub fn engine(config: EngineConfig) -> (Engine, UnboundedReceiver<Event>) {
    let engine = shared(|| config);
    let (sender, receiver) = unbounded_channel();
    let mut app = lock(&APP);
    for job in app.running.values() {
        let _ = sender.send(Event::Job(job.clone()));
    }
    app.events = Some(sender);
    engine.set_visible(true);
    (engine.clone(), receiver)
}

async fn deliver(mut events: UnboundedReceiver<Event>) {
    while let Some(event) = events.recv().await {
        lock(&SERVICE).hear(&event);
        let mut app = lock(&APP);
        if let Event::Job(job) = &event {
            if job.phase.is_final() {
                app.running.remove(&job.id);
            } else {
                app.running.insert(job.id.clone(), job.clone());
            }
        }
        if let Some(app) = &app.events {
            let _ = app.send(event);
        }
    }
}

/// While this is so, the end of the process would make Android give up all jobs from other apps.
pub fn print_service_connected() -> bool {
    lock(&SERVICE).connected
}

/// Android itself shows the jobs that other apps have sent.
pub fn is_system_job(id: &str) -> bool {
    lock(&SERVICE).all_jobs.contains(id)
}

// ---------------------------------------------------------- the print service ---

/// Android redraws a notification for every step.
const STEP: Duration = Duration::from_secs(1);
const LOOK_FOR_TROUBLE: Duration = Duration::from_secs(3);

struct SystemJob {
    /// Kotlin's name for it.
    key: String,
    last: JobUpdate,
    /// The machine waits for the user.
    trouble: Option<ErrorCode>,
    told: Option<(notice::News, Instant)>,
}

impl SystemJob {
    fn tell(&mut self) {
        let news = notice::news(&self.last, self.trouble);
        let due = self.told.as_ref().is_none_or(|(old, at)| {
            (news.state, &news.text) != (old.state, &old.text) || news.progress != old.progress && at.elapsed() >= STEP
        });
        if due {
            tell("systemJob", &json!({ "key": self.key, "state": news.state, "progress": news.progress, "text": news.text }));
            self.told = Some((news, Instant::now()));
        }
    }
}

impl Service {
    fn hear(&mut self, event: &Event) {
        match event {
            Event::Discovery(DiscoveryEvent::Found { printer }) if self.searching && printer.can_print => {
                tell("printer", &describe(printer, None));
                self.found.insert(printer.id.clone(), printer.clone());
            }
            Event::Job(update) => {
                let Some(job) = self.jobs.get_mut(&update.id) else { return };
                job.last = update.clone();
                job.tell();
                if update.phase.is_final() {
                    self.jobs.remove(&update.id);
                }
            }
            _ => {}
        }
    }
}

fn describe(printer: &Printer, status: Option<&PrinterStatus>) -> Value {
    json!({ "id": printer.id, "name": printer.name, "description": notice::printer_words(printer, status) })
}

#[derive(Deserialize)]
struct PrintCommand {
    key: String,
    printer: Option<String>,
    path: PathBuf,
    title: String,
    paper: PaperSize,
    quality: PrintQuality,
    copies: u16,
}

/// Answers at once: Android waits for it on the UI thread.
fn answer(engine: &'static Engine, command: &str, args: Value) -> Result<Value> {
    let on = args["on"].as_bool().unwrap_or_default();
    let known = |id: &str| engine.settings().printer.filter(|p| p.id == id).or_else(|| lock(&SERVICE).found.get(id).cloned());
    match command {
        "connected" => lock(&SERVICE).connected = on,
        "saved" => {
            let printer = engine.settings().printer.filter(|p| p.can_print);
            return Ok(json!({ "printer": printer.map(|p| describe(&p, None)) }));
        }
        "discover" => {
            // The app may be searching too; that search must not be stopped for nothing.
            let was = std::mem::replace(&mut lock(&SERVICE).searching, on);
            match on {
                true => engine.start_discovery(),
                false if was => engine.stop_discovery(),
                false => {}
            }
        }
        "look" => {
            if let Some(printer) = known(args["id"].as_str().unwrap_or_default()) {
                tauri::async_runtime::spawn(look(printer));
            }
        }
        "print" => {
            let wanted: PrintCommand =
                serde_json::from_value(args).map_err(|e| AppError::new(ErrorCode::Internal, e.to_string()))?;
            let current = engine.settings().printer.map(|p| p.id);
            if let Some(id) = wanted.printer.filter(|id| current.as_ref() != Some(id)) {
                // The engine has one printer: the one the user has chosen last, here as in the app.
                let printer = known(&id).ok_or_else(|| AppError::new(ErrorCode::Unreachable, "unknown printer"))?;
                engine.select_printer(printer)?;
            }
            // The page is as large as the paper already, with the margins the app gave it.
            let options = PrintOptions {
                paper: wanted.paper,
                quality: wanted.quality,
                copies: wanted.copies,
                fit: FitMode::Actual,
                pages: Vec::new(),
                turned: false,
                darkness: 0,
            };
            // Held until the job is on the list, so that its first event finds it there.
            let mut service = lock(&SERVICE);
            let id = engine.start_print(PrintRequest { path: wanted.path, title: wanted.title.clone(), options })?;
            let last = notice::new_job(&id, wanted.title);
            service.jobs.insert(id.clone(), SystemJob { key: wanted.key, last, trouble: None, told: None });
            service.all_jobs.insert(id.clone());
            tauri::async_runtime::spawn(watch(engine, id));
        }
        "cancel" => {
            let key = args["key"].as_str();
            let id = lock(&SERVICE).jobs.iter().find(|(_, j)| Some(j.key.as_str()) == key).map(|(id, _)| id.clone());
            if let Some(id) = id {
                engine.cancel_job(&id);
            }
        }
        other => return Err(AppError::new(ErrorCode::Internal, format!("unknown: {other}"))),
    }
    Ok(json!({}))
}

/// The user has selected this printer in the print dialog. A print is coming, so wake the machine
/// while they look at the preview.
async fn look(printer: Printer) {
    let status = bp_net::fetch_status(printer.ip, ports()).await;
    tell("printer", &describe(&printer, Some(&status)));
    if status.state == DeviceState::Sleeping {
        let (ctx, _progress) = JobCtx::new();
        let _ = bp_net::wake(printer.ip, ports(), &ctx).await;
    }
}

/// The engine does not ask for the status while nobody looks at the app. A machine out of paper
/// just stops taking data, and Android should say why.
async fn watch(engine: &'static Engine, id: String) {
    loop {
        tokio::time::sleep(LOOK_FOR_TROUBLE).await;
        let phase = lock(&SERVICE).jobs.get(&id).map(|j| j.last.phase);
        let (Some(phase), Some(printer)) = (phase, engine.settings().printer) else { return };
        if phase == JobPhase::Queued {
            continue;
        }
        let trouble = notice::trouble(&bp_net::fetch_status(printer.ip, ports()).await);
        if let Some(job) = lock(&SERVICE).jobs.get_mut(&id) {
            job.trouble = trouble;
            job.tell();
        }
    }
}

// ------------------------------------------------------- called by Native.kt ---

#[no_mangle]
extern "system" fn Java_tw_swiftprint_device_Native_start(mut env: JNIEnv, _this: JObject, cache: JString, config: JString) {
    let result = catch_unwind(AssertUnwindSafe(|| -> jni::errors::Result<()> {
        attach(&mut env)?;
        let cache: String = env.get_string(&cache)?.into();
        let config: String = env.get_string(&config)?.into();
        shared(|| EngineConfig { cache_dir: work_dir(Path::new(&cache)), config_dir: config.into(), ports: ports() });
        Ok(())
    }));
    match result {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::error!("the print service cannot start: {e}"),
        Err(_) => tracing::error!("the print service cannot start"),
    }
}

/// Where the engine keeps its files; the app must use the same.
pub fn work_dir(cache: &Path) -> PathBuf {
    cache.join("work")
}

#[no_mangle]
extern "system" fn Java_tw_swiftprint_device_Native_request(
    mut env: JNIEnv,
    _this: JObject,
    command: JString,
    args: JString,
) -> jstring {
    let failed = || json!({ "error": notice::error_sentence(ErrorCode::Internal) });
    // A panic must not travel into Java.
    let result = catch_unwind(AssertUnwindSafe(|| -> jni::errors::Result<Value> {
        let command: String = env.get_string(&command)?.into();
        let args: String = env.get_string(&args)?.into();
        let Some(engine) = ENGINE.get() else { return Ok(failed()) };
        Ok(answer(engine, &command, serde_json::from_str(&args).unwrap_or_default()).unwrap_or_else(|e| {
            tracing::warn!("{command}: {e}");
            json!({ "error": notice::error_sentence(e.code) })
        }))
    }));
    let answer = result.ok().and_then(std::result::Result::ok).unwrap_or_else(failed);
    env.new_string(answer.to_string()).map_or(std::ptr::null_mut(), |s| s.into_raw())
}
