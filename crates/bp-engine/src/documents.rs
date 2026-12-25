//! Turns whatever the user opened into something `bp-print` can preview and print.
use crate::{blocking, file_error, lock};
use bp_types::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::SystemTime;

/// A converted copy is reused only while the source is unchanged.
type Key = (PathBuf, u64, Option<SystemTime>);

pub struct Documents {
    dir: PathBuf,
    next: AtomicU64,
    converted: Mutex<HashMap<Key, (PathBuf, Fidelity)>>,
    running: Mutex<Option<CancellationToken>>,
    /// Of protected PDFs the user opened. In memory only, never written or logged.
    passwords: Mutex<HashMap<PathBuf, String>>,
}

impl Documents {
    pub fn new(dir: PathBuf) -> Self {
        let _ = std::fs::remove_dir_all(&dir);
        Self { dir, next: AtomicU64::new(0), converted: Mutex::default(), running: Mutex::default(), passwords: Mutex::default() }
    }

    pub fn cancel(&self) {
        if let Some(token) = lock(&self.running).take() {
            token.cancel();
        }
    }

    /// Opening another document cancels the one still being converted.
    pub async fn open(&self, path: &Path, password: Option<&str>) -> Result<DocumentInfo> {
        let cancel = CancellationToken::new();
        if let Some(old) = lock(&self.running).replace(cancel.clone()) {
            old.cancel();
        }
        tokio::select! {
            result = self.load(path, password, &cancel) => result,
            _ = cancel.cancelled() => Err(AppError::cancelled()),
        }
    }

    pub fn password(&self, path: &Path) -> Option<String> {
        lock(&self.passwords).get(path).cloned()
    }

    async fn load(&self, path: &Path, password: Option<&str>, cancel: &CancellationToken) -> Result<DocumentInfo> {
        let meta = tokio::fs::metadata(path).await.map_err(|e| file_error(path, &e))?;
        let source = path.to_path_buf();
        let detected = blocking(move || Ok((bp_office::detect(&source), bp_office::detect_old(&source)))).await?;
        let (kind, only_office) = match detected {
            (Ok(kind), _) => (kind, false),
            // doc, ppt, xls, and what calls itself so: a job for the real Office, where there is one.
            (Err(e), Some(old)) if e.code == ErrorCode::UnsupportedFile && bp_windows::office_available(old) => (old, true),
            (Err(e), _) => return Err(e),
        };
        if matches!(kind, DocumentKind::Pdf | DocumentKind::Image) {
            // Opened before in this session: no need to ask again.
            let known = self.password(path);
            let info = bp_print::document_info(path, password.or(known.as_deref())).await?;
            if let Some(password) = password {
                lock(&self.passwords).insert(path.to_path_buf(), password.to_string());
            }
            return Ok(info);
        }

        let key = (path.to_path_buf(), meta.len(), meta.modified().ok());
        // The system may have emptied the cache folder in the meantime.
        let cached = lock(&self.converted).get(&key).cloned().filter(|(pdf, _)| pdf.exists());
        let (pdf, fidelity) = match cached {
            Some(hit) => hit,
            None => {
                let fresh = self.convert(path, kind, only_office, cancel).await?;
                lock(&self.converted).insert(key, fresh.clone());
                fresh
            }
        };
        let info = bp_print::document_info(&pdf, None).await?;
        Ok(DocumentInfo {
            source_path: path.to_path_buf(),
            title: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            kind,
            fidelity,
            ..info
        })
    }

    async fn convert(
        &self,
        path: &Path,
        kind: DocumentKind,
        only_office: bool,
        cancel: &CancellationToken,
    ) -> Result<(PathBuf, Fidelity)> {
        tokio::fs::create_dir_all(&self.dir).await.map_err(|e| file_error(&self.dir, &e))?;
        let pdf = self.dir.join(format!("{}.pdf", self.next.fetch_add(1, Ordering::Relaxed)));

        if bp_windows::office_available(kind) {
            match bp_windows::office_to_pdf(path, kind, &pdf, cancel.clone()).await {
                Ok(()) => return Ok((pdf, Fidelity::Exact)),
                // These would end the same way with any converter.
                Err(e) if matches!(e.code, ErrorCode::Cancelled | ErrorCode::PasswordProtected) => return Err(e),
                Err(e) if only_office => return Err(e),
                Err(e) => tracing::warn!("Office could not export the file, using the built-in converter: {e}"),
            }
        }
        bp_office::convert_to_pdf(path, kind, &pdf, cancel.clone()).await?;
        Ok((pdf, Fidelity::Approximate))
    }
}
