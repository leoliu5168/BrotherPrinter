//! Jobs as the phone's notifications tell them. The words are those of `app/ui/src/lib/copy.ts`.
use bp_types::*;
use std::collections::BTreeMap;
#[cfg(mobile)]
use std::time::{Duration, Instant};
use tauri_plugin_bp_device::JobNotice;

/// Android drops notifications that change more than a few times a second.
#[cfg(mobile)]
const STEP: Duration = Duration::from_secs(1);

#[cfg(mobile)]
#[derive(Default)]
pub struct Notices {
    shown: Option<(JobNotice, Instant)>,
}

#[cfg(mobile)]
impl Notices {
    /// `jobs` are all that are known, `job` is the one with news.
    pub fn update<R: tauri::Runtime>(&mut self, device: &tauri_plugin_bp_device::Device<R>, jobs: &BTreeMap<String, JobUpdate>, job: &JobUpdate) {
        let notice = running(jobs);
        let due = match (&notice, &self.shown) {
            (None, None) => false,
            // New words at once, a longer bar when it is time.
            (Some(new), Some((old, at))) => {
                (&new.id, &new.title, &new.text) != (&old.id, &old.title, &old.text) || new.progress != old.progress && at.elapsed() >= STEP
            }
            _ => true,
        };
        if due {
            device.show_job(notice.as_ref());
            self.shown = notice.map(|n| (n, Instant::now()));
        }
        if let Some((title, text)) = ended(job) {
            device.job_ended(&job.id, &title, &text);
        }
    }
}

/// The one that the machine is busy with; how many wait behind it.
fn running(jobs: &BTreeMap<String, JobUpdate>) -> Option<JobNotice> {
    let active = || jobs.values().filter(|j| !j.phase.is_final());
    let job = active().find(|j| j.phase != JobPhase::Queued).or_else(|| active().next())?;
    let title = match job.kind {
        JobKind::Print if job.title.is_empty() => "正在列印掃描的文件".into(),
        JobKind::Print => format!("正在列印 {}", job.title),
        JobKind::Scan => "正在掃描".into(),
        JobKind::Copy => "正在影印".into(),
        JobKind::Setup => return None,
    };
    let mut text = match job.phase {
        JobPhase::Queued => "排隊中",
        JobPhase::Waking => "正在喚醒印表機",
        JobPhase::Connecting => "正在連線",
        JobPhase::Rendering => "正在準備頁面",
        JobPhase::Sending => "正在傳送到印表機",
        JobPhase::Scanning => "正在掃描",
        _ => "正在整理影像",
    }
    .to_string();
    if let Some(page) = job.page {
        text += &match job.pages {
            Some(pages) => format!("，第 {page} 頁，共 {pages} 頁"),
            None => format!("，第 {page} 頁"),
        };
    }
    let behind = active().count() - 1;
    if behind > 0 {
        text += &format!("，後面還有 {behind} 件");
    }
    Some(JobNotice { id: job.id.clone(), title, text, progress: job.progress.map(|p| (p * 100.0) as u8) })
}

/// Title and text for a job that has just ended. None when there is nothing to tell: it runs
/// still, or the user has cancelled it.
fn ended(job: &JobUpdate) -> Option<(String, String)> {
    let what = match job.kind {
        JobKind::Print => "列印",
        JobKind::Scan => "掃描",
        JobKind::Copy => "影印",
        JobKind::Setup => return None,
    };
    match job.phase {
        JobPhase::Done => {
            let text = match job.kind {
                JobKind::Scan => format!("共 {} 頁，點一下查看", job.scanned.len()),
                _ => job.title.clone(),
            };
            Some((format!("{what}完成"), text))
        }
        JobPhase::Failed => {
            let (title, hint) = error_words(job.error.as_ref().map_or(ErrorCode::Internal, |e| e.code));
            let name = if job.title.is_empty() { String::new() } else { format!("{}：", job.title) };
            Some((format!("{what}沒有完成"), format!("{name}{title}。{hint}")))
        }
        _ => None,
    }
}

/// `errorCopy` in copy.ts: what is wrong, and what to do about it.
pub fn error_words(code: ErrorCode) -> (&'static str, &'static str) {
    match code {
        ErrorCode::Unreachable => ("連不到印表機", "請確認印表機電源已開啟，並且和手機在同一個網路。"),
        ErrorCode::Timeout => ("印表機太久沒有回應", "按一下機器上任一按鍵喚醒它，再試一次。"),
        ErrorCode::ConnectionLost => ("連線中斷了", "Wi-Fi 訊號可能不穩。請靠近一點或稍後再試。"),
        ErrorCode::Busy => ("印表機正在忙", "可能有其他人正在使用。等它忙完再試一次。"),
        ErrorCode::NoPaper => ("沒有紙了", "把紙放進前方紙匣。若沒有自動繼續，請按機器上的「啟動」鍵。"),
        ErrorCode::PaperJam => ("卡紙了", "打開上蓋，把紙慢慢拉出來，再關上蓋。"),
        ErrorCode::CoverOpen => ("上蓋沒有關好", "把上蓋往下壓緊，直到卡住為止。"),
        ErrorCode::NoToner => ("碳粉用完了", "更換碳粉匣（TN-1000）後就能繼續。"),
        ErrorCode::Protocol => ("看不懂印表機的回應", "關掉印表機再開，然後重試。"),
        ErrorCode::UnsupportedFile => ("這個檔案沒辦法直接開啟", "請先另存為 PDF 再列印。"),
        ErrorCode::CorruptFile => ("檔案內容不完整", "檔案可能已經損壞。請重新下載或另存一份。"),
        ErrorCode::PasswordProtected => ("這份文件有密碼保護", "請先移除密碼或另存一份，再回來列印。"),
        ErrorCode::FileAccess => ("讀不到這個檔案", "檔案可能被移動或刪除了。"),
        ErrorCode::NotSupportedHere => ("這台裝置不支援這個功能", "請在電腦版上操作。"),
        ErrorCode::Cancelled => ("已取消", "隨時可以重新開始。"),
        ErrorCode::DriverMissing | ErrorCode::NeedsAdmin | ErrorCode::Internal => ("程式出了點問題", "請再試一次。"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(id: &str, kind: JobKind, phase: JobPhase) -> JobUpdate {
        let title = if kind == JobKind::Print { "報告.docx".into() } else { String::new() };
        JobUpdate { id: id.into(), kind, title, phase, progress: None, page: None, pages: None, error: None, scanned: Vec::new(), elapsed_ms: 0 }
    }

    fn all(jobs: &[JobUpdate]) -> BTreeMap<String, JobUpdate> {
        jobs.iter().map(|j| (j.id.clone(), j.clone())).collect()
    }

    #[test]
    fn shows_the_job_the_machine_is_busy_with() {
        let mut busy = job("job-2", JobKind::Print, JobPhase::Sending);
        (busy.page, busy.pages, busy.progress) = (Some(2), Some(5), Some(0.359));
        let notice = running(&all(&[job("job-1", JobKind::Copy, JobPhase::Queued), busy, job("job-0", JobKind::Scan, JobPhase::Done)])).unwrap();
        assert_eq!((notice.id.as_str(), notice.title.as_str()), ("job-2", "正在列印 報告.docx"));
        assert_eq!(notice.text, "正在傳送到印表機，第 2 頁，共 5 頁，後面還有 1 件");
        assert_eq!(notice.progress, Some(35));

        let waiting = running(&all(&[job("job-1", JobKind::Copy, JobPhase::Queued)])).unwrap();
        assert_eq!((waiting.title.as_str(), waiting.text.as_str(), waiting.progress), ("正在影印", "排隊中", None));
        assert_eq!(running(&all(&[job("job-1", JobKind::Scan, JobPhase::Failed)])), None);
    }

    #[test]
    fn tells_how_a_job_ended() {
        assert_eq!(ended(&job("1", JobKind::Print, JobPhase::Done)), Some(("列印完成".into(), "報告.docx".into())));
        assert_eq!(ended(&job("1", JobKind::Scan, JobPhase::Done)).unwrap().1, "共 0 頁，點一下查看");
        assert_eq!(ended(&job("1", JobKind::Print, JobPhase::Cancelled)), None);
        assert_eq!(ended(&job("1", JobKind::Print, JobPhase::Sending)), None);
        let mut failed = job("1", JobKind::Print, JobPhase::Failed);
        failed.error = Some(AppError::new(ErrorCode::NoPaper, ""));
        let (title, text) = ended(&failed).unwrap();
        assert_eq!(title, "列印沒有完成");
        assert!(text.starts_with("報告.docx：沒有紙了。把紙放進"));
    }
}
