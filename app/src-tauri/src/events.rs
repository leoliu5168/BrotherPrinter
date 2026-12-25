//! From the engine to the page.
use crate::throttle::Throttle;
use crate::ShellExt;
use bp_engine::Event;
use bp_types::*;
use serde::Serialize;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use tauri::{AppHandle, Emitter};
use tauri_plugin_bp_device::DeviceExt;
use tokio::sync::mpsc;
use tokio::time::Instant;

fn emit(app: &AppHandle, name: &str, payload: impl Serialize + Clone) {
    if let Err(e) = app.emit(name, payload) {
        tracing::warn!("event {name} not delivered: {e}");
    }
}

pub fn open_files(app: &AppHandle, paths: &[PathBuf]) {
    emit(app, "open-file", serde_json::json!({ "paths": paths }));
}

pub fn drag_hover(app: &AppHandle, over: bool) {
    emit(app, "drag-hover", over);
}

pub async fn forward(app: AppHandle, mut events: mpsc::UnboundedReceiver<Event>) {
    let mut throttle = Throttle::default();
    // Jobs that need the machine, and with it the screen and the radio.
    let mut running = HashSet::new();
    loop {
        let due = throttle.next_due();
        let event = tokio::select! {
            event = events.recv() => event,
            _ = tokio::time::sleep_until(due.unwrap_or_else(Instant::now)), if due.is_some() => {
                throttle.take_due(Instant::now()).into_iter().for_each(|job| emit(&app, "job", job));
                continue;
            }
        };
        let Some(event) = event else { return };
        match event {
            Event::Discovery(event) => {
                if matches!(event, DiscoveryEvent::Done { .. }) {
                    app.shell().discovering.store(false, Ordering::Relaxed);
                    app.shell().listen(&app);
                }
                emit(&app, "discovery", event);
            }
            Event::Status(status) => emit(&app, "status", status),
            Event::Network(info) => emit(&app, "network", info),
            Event::Job(job) => {
                if job.kind != JobKind::Setup {
                    let was = !running.is_empty();
                    if job.phase.is_final() {
                        running.remove(&job.id);
                    } else {
                        running.insert(job.id.clone());
                    }
                    let is = !running.is_empty();
                    if was != is {
                        app.shell().working.store(is, Ordering::Relaxed);
                        app.shell().listen(&app);
                        app.device().keep_screen_on(is);
                        if !is && app.shell().leaving.load(Ordering::Relaxed) {
                            app.exit(0);
                        }
                    }
                }
                if let Some(job) = throttle.offer(job, Instant::now()) {
                    emit(&app, "job", job);
                }
            }
            Event::Check(check) => emit(&app, "check", check),
            Event::ChecksDone => emit(&app, "checks-done", ()),
            Event::SetupStep(step) => emit(&app, "setup-step", step),
        }
    }
}
