//! One-click setup and the repairs, seen from the app. Looking and deciding happens here without
//! admin rights; one `task::Task` at most goes to the elevated copy, so Windows asks once at most.
use super::super::fetch::{Downloads, Problem};
use super::super::model::{clean_name, pick_queue, port_name, Model, Queue, RAW_PORT};
use super::super::task::{self, Note, Report, Source, Task};
use super::driver::NotFound;
use super::{capped, driver, elevate, internal, ipv4, repair, scanner, spooler};
use bp_types::*;
use std::net::Ipv4Addr;
use std::path::Path;
use std::time::Duration;
use tokio::sync::mpsc;

const CALL: Duration = Duration::from_secs(5);

struct Target {
    model: Model,
    ip: Ipv4Addr,
    port: String,
}

impl Target {
    fn of(printer: &Printer) -> Result<Self> {
        let ip = ipv4(printer)?;
        let id = printer.mac.as_deref().or(printer.serial.as_deref());
        Ok(Self { model: Model::of_printer(&printer.model), ip, port: port_name(id, ip) })
    }

    /// The Windows queue for this printer, right or wrong address.
    async fn queue(&self) -> Result<Option<Queue>> {
        let (model, ip) = (self.model.clone(), self.ip);
        capped(CALL, move || Ok(pick_queue(&spooler::queues()?, &model, Some(ip)).cloned())).await
    }
}

// ----------------------------------------------------------------- repairs ---

pub async fn apply_fix(fix: FixId, printer: Option<&Printer>) -> Result<()> {
    match fix {
        FixId::RestartSpooler => run(Task::RestartSpooler).await,
        FixId::OpenWifiSettings => open_wifi_settings().await,
        FixId::ClearQueue | FixId::SetPrinterOnline | FixId::RepairPort => {
            let printer = printer.ok_or_else(|| AppError::new(ErrorCode::Unreachable, "no printer selected"))?;
            let target = Target::of(printer)?;
            let queue = match target.queue().await {
                Err(e) if e.code == ErrorCode::Timeout => {
                    // Nothing can be repaired through a deaf spooler, and nothing is lost by this.
                    run(Task::RestartSpooler).await?;
                    target.queue().await?
                }
                other => other?,
            };
            let queue = queue.ok_or_else(|| AppError::new(ErrorCode::DriverMissing, "Windows has no queue for this printer"))?;
            if fix == FixId::ClearQueue {
                clear(&queue, &target).await
            } else {
                reconnect(&queue, &target).await
            }
        }
        FixId::RunSetup | FixId::WakePrinter | FixId::Rediscover => {
            Err(AppError::new(ErrorCode::NotSupportedHere, format!("{fix:?} is not a Windows repair")))
        }
    }
}

async fn run(task: Task) -> Result<()> {
    elevate::run(task, &CancellationToken::new(), |_| {}).await
}

async fn clear(queue: &Queue, target: &Target) -> Result<()> {
    // The user's own jobs go without admin rights, if they are not stuck too badly.
    let name = queue.name.clone();
    let own = capped(Duration::from_secs(4), move || {
        spooler::delete_jobs(&name, &spooler::jobs(&name)?)?;
        for _ in 0..10 {
            if spooler::jobs(&name)?.is_empty() {
                return Ok(true);
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        Ok(false)
    });
    if matches!(own.await, Ok(true)) {
        return Ok(());
    }
    run(Task::ClearQueue { queue: queue.name.clone(), model: target.model.clone(), ip: target.ip }).await
}

async fn reconnect(queue: &Queue, target: &Target) -> Result<()> {
    let (model, ip) = (target.model.clone(), target.ip);
    let scanner_moved = capped(CALL, move || Ok(scanner::state(&model)?.stale(ip).is_some())).await.unwrap_or(false);
    if queue.is_wired_to(target.ip) && !scanner_moved {
        // Whoever installed the printer may switch it on without admin rights.
        let on = queue.clone();
        let resumed = capped(CALL, move || {
            spooler::resume(&on)?;
            Ok(spooler::queue(&on.name)?.is_some_and(|q| q.accepts_jobs()))
        });
        if matches!(resumed.await, Ok(true)) {
            return Ok(());
        }
    }
    let port = target.port.clone();
    run(Task::Reconnect { queue: queue.name.clone(), model: target.model.clone(), ip: target.ip, port }).await
}

async fn open_wifi_settings() -> Result<()> {
    let open = || elevate::shell_execute(Path::new("ms-settings:network-wifi"), None).map(drop);
    capped(Duration::from_secs(10), open).await
}

// ------------------------------------------------------------------- setup ---

/// Sends steps to the UI and remembers how far setup is.
struct Steps<'a> {
    out: mpsc::Sender<SetupStep>,
    ctx: &'a JobCtx,
}

impl Steps<'_> {
    async fn send(&self, id: SetupStepId, outcome: CheckOutcome, detail: Option<&str>) {
        let step = SetupStep { id, outcome, detail: detail.map(String::from) };
        let _ = self.out.send(step).await;
        self.progress(id, outcome);
    }

    fn progress(&self, id: SetupStepId, outcome: CheckOutcome) {
        let done = id as u8 + u8::from(outcome != CheckOutcome::Running);
        self.ctx.report(JobPhase::Processing, Some(f32::from(done) / 8.0), None, None);
    }

    /// Runs a step and shows how it went. The error keeps the technical reason.
    async fn step<T>(
        &self,
        id: SetupStepId,
        work: impl std::future::Future<Output = Result<(T, CheckOutcome, Option<String>)>>,
    ) -> Result<T> {
        if self.ctx.cancel.is_cancelled() {
            return Err(AppError::cancelled());
        }
        self.send(id, CheckOutcome::Running, None).await;
        match work.await {
            Ok((value, outcome, detail)) => {
                self.send(id, outcome, detail.as_deref()).await;
                Ok(value)
            }
            Err(e) => {
                self.send(id, CheckOutcome::Fail, explain(&e)).await;
                Err(e)
            }
        }
    }
}

fn explain(e: &AppError) -> Option<&'static str> {
    match e.code {
        ErrorCode::NeedsAdmin => Some("沒有取得系統管理員權限"),
        ErrorCode::CorruptFile => Some("檔案不完整，或沒有 Brother 的數位簽章"),
        ErrorCode::UnsupportedFile => Some("請選擇資料夾、.inf、.zip、.cab 或 Brother 的 .exe"),
        ErrorCode::FileAccess => Some("讀不到這個檔案"),
        ErrorCode::Timeout => Some("Windows 列印服務沒有回應"),
        _ => None,
    }
}

/// The name of what the user chose, short enough for one line.
fn file_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
    if name.chars().count() <= 40 {
        name.into_owned()
    } else {
        name.chars().take(39).chain(['…']).collect()
    }
}

/// "Your file is not it", "there is nothing here" and "no internet" call for different next steps.
fn nothing_found(chosen: Option<&Path>, download: Option<&Problem>) -> String {
    let here = match chosen {
        Some(path) => format!("「{}」裡沒有這台印表機的驅動程式", file_name(path)),
        None => "這台電腦裡沒有找到".into(),
    };
    match download {
        Some(problem) => format!("{here}；{}", problem.text()),
        None => here,
    }
}

fn found_text(driver: &driver::Driver, chosen: Option<&Path>) -> String {
    const LATER: &str = "之後可再安裝功能較完整的 Brother 驅動程式";
    match (&driver.source, chosen) {
        _ if !driver.is_class_driver() => driver.name.clone(),
        (Source::Package(_), _) => format!("使用 Microsoft 提供的 Brother 通用驅動程式；{LATER}"),
        (_, Some(path)) => format!("「{}」裡沒有驅動程式，先用 Windows 內建的；{LATER}", file_name(path)),
        (_, None) => format!("使用 Windows 內建的 Brother 驅動程式；{LATER}"),
    }
}

/// One-click install of the system printer and scanner. Asks for admin once at most, and not at
/// all when everything is in place. Safe to repeat.
pub async fn run_setup(req: &SetupRequest, out: mpsc::Sender<SetupStep>, ctx: &JobCtx) -> Result<()> {
    set_up(req, Downloads::of(&Model::of_printer(&req.printer.model), super::arch()), out, ctx).await
}

/// `downloads`: where to get what this PC does not have.
pub async fn set_up(req: &SetupRequest, downloads: Downloads, out: mpsc::Sender<SetupStep>, ctx: &JobCtx) -> Result<()> {
    use CheckOutcome::{Fail, Pass, Running, Warn};
    let steps = Steps { out, ctx };
    let target = steps
        .step(SetupStepId::FindPrinter, async {
            let target = Target::of(&req.printer)?;
            let ip = target.ip.to_string();
            Ok((target, Pass, Some(ip)))
        })
        .await?;

    steps.send(SetupStepId::FindDriver, Running, None).await;
    let say = |text: &str| {
        let step = SetupStep { id: SetupStepId::FindDriver, outcome: Running, detail: Some(text.into()) };
        let _ = steps.out.try_send(step);
    };
    let chosen = req.driver_path.as_deref();
    let driver = match driver::find(&target.model, chosen, downloads, &ctx.cancel, &say).await {
        Ok(driver) => driver,
        // Not a failure: the caller sends the user to Brother's page and calls again.
        Err(NotFound { error, download }) if error.code == ErrorCode::DriverMissing => {
            let detail = nothing_found(chosen, download.as_ref());
            steps.send(SetupStepId::FindDriver, Warn, Some(&detail)).await;
            return Err(error);
        }
        Err(NotFound { error, .. }) => {
            steps.send(SetupStepId::FindDriver, Fail, explain(&error)).await;
            return Err(error);
        }
    };
    // Before anything is installed, so that Windows asks only once for both.
    let scanner = plan_scanner(&target, &driver, downloads, &ctx.cancel, &say).await?;
    let found = found_text(&driver, chosen);
    steps.send(SetupStepId::FindDriver, Pass, Some(&found)).await;

    let (model, ip, name) = (target.model.clone(), target.ip, driver.name.clone());
    let look = move || repair::is_set_up(&model, ip, &name);
    let ready = driver.source == Source::Installed && capped(CALL, look).await.unwrap_or(false);
    if ready && !matches!(scanner, ScannerPlan::Install(_)) {
        for id in SYSTEM_STEPS {
            steps.send(id, Pass, Some("原本就有")).await;
        }
    } else {
        // Shown before Windows asks: the hint under this step tells what to answer.
        steps.send(SetupStepId::InstallDriver, Running, None).await;
        install(req, &target, &driver, &scanner, &steps).await?;
    }

    match &scanner {
        // The elevated copy has reported it.
        ScannerPlan::Install(_) => {}
        ScannerPlan::There(name) => steps.send(SetupStepId::InstallScanner, Pass, Some(name)).await,
        ScannerPlan::Impossible(why) => steps.send(SetupStepId::InstallScanner, Warn, Some(why)).await,
    }

    let queue = target.queue().await?.ok_or_else(|| internal("the queue is missing after setup"));
    if let (true, Ok(queue)) = (req.set_default, &queue) {
        // A personal setting, so it must not happen in the elevated copy: that may be another user.
        let name = queue.name.clone();
        let set = async {
            let ok = capped(CALL, move || spooler::set_default(&name)).await;
            Ok(match ok {
                Ok(()) => ((), Pass, None),
                Err(e) => {
                    tracing::warn!("default printer: {e}");
                    ((), Warn, Some("請在 Windows 設定裡選擇預設印表機".to_string()))
                }
            })
        };
        steps.step(SetupStepId::SetDefault, set).await?;
    }
    steps.step(SetupStepId::Verify, verify(queue, target.ip)).await
}

/// What to do about scanning from other programs.
enum ScannerPlan {
    /// Everything is right; the scanner's name.
    There(String),
    Install(driver::Driver),
    /// Why not, for the user. The printer is installed all the same.
    Impossible(String),
}

const STILL: &str = "本程式可直接掃描";

async fn plan_scanner(
    target: &Target,
    printer: &driver::Driver,
    downloads: Downloads,
    cancel: &CancellationToken,
    say: driver::Say<'_>,
) -> Result<ScannerPlan> {
    let (model, ip) = (target.model.clone(), target.ip);
    let look = move || Ok((scanner::state(&model)?, scanner::device(&model)?, scanner::obstacle(&model)));
    let (state, device, obstacle) = capped(CALL, look).await.unwrap_or((scanner::State::Missing, None, None));
    let name = device.unwrap_or_else(|| format!("Brother {}", target.model.as_str()));
    if state.is_right_for(ip) {
        return Ok(ScannerPlan::There(name));
    }
    if let Some(why) = obstacle {
        return Ok(ScannerPlan::Impossible(format!("{why}；{STILL}")));
    }
    // Its driver works; only address or library are out of date.
    if matches!(state, scanner::State::Ours { started: true, .. }) {
        return Ok(ScannerPlan::Install(driver::Driver::new(0, name, Source::Installed)));
    }
    match driver::for_scanner(&target.model, printer, downloads, cancel, say).await {
        Ok(Some(driver)) => Ok(ScannerPlan::Install(driver)),
        Ok(None) => Ok(ScannerPlan::Impossible(format!("這個 Windows 沒有適用的掃描驅動程式；{STILL}"))),
        Err(e) if e.error.code == ErrorCode::Cancelled => Err(e.error),
        Err(e) => {
            tracing::warn!("scanner driver: {}", e.error);
            let why = e.download.as_ref().map_or("找不到掃描驅動程式", Problem::text);
            Ok(ScannerPlan::Impossible(format!("{why}；{STILL}")))
        }
    }
}

const SYSTEM_STEPS: [SetupStepId; 3] = [SetupStepId::InstallDriver, SetupStepId::CreatePort, SetupStepId::AddPrinter];

/// Driver, port, queue and scanner in the elevated copy, whose reports become steps on the screen.
async fn install(
    req: &SetupRequest,
    target: &Target,
    driver: &driver::Driver,
    scanner: &ScannerPlan,
    steps: &Steps<'_>,
) -> Result<()> {
    let scanner = if let ScannerPlan::Install(driver) = scanner { Some(driver) } else { None };
    let task = Task::Setup(task::Setup {
        model: target.model.clone(),
        ip: target.ip,
        name: clean_name(&req.printer.name, &target.model),
        port: target.port.clone(),
        driver: driver.name.clone(),
        source: driver.source.clone(),
        scanner: scanner.map(|s| s.source.clone()),
    });
    let mut failed = false;
    let result = elevate::run(task, &steps.ctx.cancel, |report| {
        let (id, outcome, note) = match report {
            Report::Step(id, outcome, note) => (id, outcome, note),
            Report::NoScanner(code, detail) => {
                tracing::warn!("scanner: {code:?} {detail}");
                let why = match code {
                    ErrorCode::CorruptFile => "掃描驅動程式的簽章不正確",
                    ErrorCode::Timeout => "Windows 掃描服務沒有回應",
                    _ => "掃描器沒有裝成功",
                };
                let (id, outcome) = (SetupStepId::InstallScanner, CheckOutcome::Warn);
                let _ = steps.out.try_send(SetupStep { id, outcome, detail: Some(format!("{why}；{STILL}")) });
                return steps.progress(id, outcome);
            }
            Report::Done | Report::Failed(..) => return,
        };
        failed |= outcome == CheckOutcome::Fail;
        let detail = match note {
            Note::None if outcome == CheckOutcome::Pass && id == SetupStepId::CreatePort => Some(target.ip.to_string()),
            Note::None if outcome == CheckOutcome::Pass && id == SetupStepId::InstallScanner => {
                Some(format!("Brother {}", target.model.as_str()))
            }
            Note::None => None,
            Note::AlreadyThere => Some("原本就有".into()),
            Note::Repaired => Some(format!("位址已更新為 {}", target.ip)),
        };
        // Never full in practice, and a lost line on the screen is no reason to stop.
        let _ = steps.out.try_send(SetupStep { id, outcome, detail });
        steps.progress(id, outcome);
    })
    .await;
    if let Err(e) = &result {
        if !failed && e.code != ErrorCode::Cancelled {
            steps.send(SetupStepId::InstallDriver, CheckOutcome::Fail, explain(e)).await;
        }
    }
    result
}

/// Reads everything back from Windows and knocks on the machine's door. Prints nothing.
async fn verify(queue: Result<Queue>, ip: Ipv4Addr) -> Result<((), CheckOutcome, Option<String>)> {
    let queue = queue?;
    if !queue.is_wired_to(ip) || queue.work_offline || queue.paused() {
        return Err(internal(format!("not ready after setup: {queue:?}")));
    }
    let door = tokio::net::TcpStream::connect((ip, RAW_PORT));
    Ok(match tokio::time::timeout(Duration::from_secs(3), door).await {
        Ok(Ok(_)) => ((), CheckOutcome::Pass, Some(queue.name)),
        _ => ((), CheckOutcome::Warn, Some("已經裝好；印表機現在沒有回應，可能在睡眠".into())),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_user_learns_which_driver_and_why() {
        let driver = |name: &str, rank, source| driver::Driver::new(rank, name.into(), source);
        let class = |source| driver("Brother Laser Type1 Class Driver", super::super::super::model::CLASS_DRIVER, source);
        let chosen = Some(Path::new("C:\\x\\DCP-1610W-inst.zip"));
        let own = driver("Brother DCP-1610W series", 0, Source::Installed);
        assert_eq!(found_text(&own, chosen), "Brother DCP-1610W series");
        assert!(found_text(&class(Source::Installed), None).starts_with("使用 Windows 內建的"));
        assert!(found_text(&class(Source::Store("oem1.inf".into())), chosen).starts_with("「DCP-1610W-inst.zip」裡沒有"));
        assert!(found_text(&class(Source::Package("C:\\x\\a.inf".into())), chosen).starts_with("使用 Microsoft"));
        assert_ne!(nothing_found(chosen, None), nothing_found(None, None));
        assert!(nothing_found(None, Some(&Problem::Gone(404))).ends_with("已經沒有這個檔案"));
        assert!(nothing_found(Some(Path::new(&"長".repeat(200))), Some(&Problem::Slow)).chars().count() < 90);
    }
}
