use crate::{file_error, lock};
use bp_types::*;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub struct SettingsStore {
    path: PathBuf,
    current: Mutex<Settings>,
}

impl SettingsStore {
    /// A missing or damaged file means defaults: the app must always start.
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("settings.json");
        let current = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                tracing::warn!("settings.json is damaged, using defaults: {e}");
                let _ = std::fs::rename(&path, path.with_extension("json.bad"));
                Settings::default()
            }),
            Err(_) => Settings::default(),
        };
        Self { path, current: Mutex::new(current) }
    }

    pub fn get(&self) -> Settings {
        lock(&self.current).clone()
    }

    pub fn set(&self, settings: Settings) -> Result<()> {
        self.update(|s| *s = settings)
    }

    /// The lock is held across the write so that two saves cannot swap places on disk.
    pub fn update(&self, change: impl FnOnce(&mut Settings)) -> Result<()> {
        let mut current = lock(&self.current);
        change(&mut current);
        let json = serde_json::to_vec_pretty(&*current).map_err(|e| AppError::new(ErrorCode::Internal, e.to_string()))?;
        let tmp = self.path.with_extension("json.tmp");
        let write = || {
            if let Some(dir) = self.path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(&tmp, &json)?;
            std::fs::rename(&tmp, &self.path)
        };
        write().map_err(|e| file_error(&self.path, &e))
    }
}
