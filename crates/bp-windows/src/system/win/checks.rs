//! The five Windows lines of the check-up. They run side by side, read only, and each gives up
//! after three seconds, so a hanging spooler costs three seconds and not the whole check.
use super::super::model::{pick_queue, Job, Link, Model, Queue};
use super::scanner::State;
use super::{capped, driver, ipv4, scanner, service, spooler};
use bp_types::*;
use std::future::Future;
use std::net::{Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

const LIMIT: Duration = Duration::from_millis(2900);

/// What a check found out: outcome, facts for the user, remedy.
type Verdict = (CheckOutcome, Option<String>, Option<FixId>);

fn pass(detail: impl Into<Option<String>>) -> Verdict {
    (CheckOutcome::Pass, detail.into(), None)
}

/// Another check already shows what is wrong; this one could not look.
const SKIPPED: Verdict = (CheckOutcome::Skipped, None, None);

/// Spooler, driver, queue, port address, scanner driver. `Running` first, then the outcome.
pub async fn system_checks(printer: Option<Printer>, out: mpsc::Sender<CheckResult>, cancel: CancellationToken) {
    let model = Model::of_printer(printer.as_ref().map_or("", |p| &p.model));
    let ip = printer.as_ref().and_then(|p| ipv4(p).ok());
    let all = async {
        tokio::join!(
            check(CheckId::Spooler, &out, spooler_check()),
            check(CheckId::Driver, &out, driver_check(model.clone(), ip)),
            check(CheckId::Queue, &out, queue_check(model.clone(), ip)),
            check(CheckId::PortAddress, &out, port_check(model.clone(), ip)),
            check(CheckId::ScannerDriver, &out, scanner_check(model.clone(), ip)),
        )
    };
    tokio::select! {
        _ = all => {}
        _ = cancel.cancelled() => {}
    }
}

async fn check(id: CheckId, out: &mpsc::Sender<CheckResult>, work: impl Future<Output = Verdict>) {
    let start = Instant::now();
    let result = |outcome, detail, fix| CheckResult { id, outcome, detail, fix, elapsed_ms: start.elapsed().as_millis() as u32 };
    let _ = out.send(result(CheckOutcome::Running, None, None)).await;
    let (outcome, detail, fix) = work.await;
    let _ = out.send(result(outcome, detail, fix)).await;
}

async fn spooler_check() -> Verdict {
    let broken = |what: &str| (CheckOutcome::Fail, Some(what.to_string()), Some(FixId::RestartSpooler));
    let start = Instant::now();
    match capped(LIMIT, service::is_running).await {
        Ok(true) => {}
        Ok(false) => return broken("服務沒有在執行"),
        Err(e) => {
            tracing::warn!("spooler service: {e}");
            return broken("服務沒有回應");
        }
    }
    // "Running" says little: a stuck driver leaves the service running and deaf.
    match capped(LIMIT.saturating_sub(start.elapsed()), spooler::ping).await {
        Ok(()) => pass(None),
        Err(e) => {
            tracing::warn!("spooler: {e}");
            broken("服務在執行，但沒有回應")
        }
    }
}

/// Only the first check reports a stopped spooler; the others have nothing to say then.
fn with_spooler<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    if service::is_running()? {
        work()
    } else {
        Err(super::no_answer())
    }
}

async fn driver_check(model: Model, ip: Option<Ipv4Addr>) -> Verdict {
    let look = move || {
        if let Some((_, name)) = driver::installed(&model)? {
            return Ok(Some(name));
        }
        // Brother's family drivers print fine too when a queue already uses one for this machine.
        Ok(pick_queue(&spooler::queues()?, &model, ip).map(|q| q.driver.clone()))
    };
    match capped(LIMIT, || with_spooler(look)).await {
        Ok(Some(name)) => pass(name),
        Ok(None) => (CheckOutcome::Fail, None, Some(FixId::RunSetup)),
        Err(_) => SKIPPED,
    }
}

async fn queue_check(model: Model, ip: Option<Ipv4Addr>) -> Verdict {
    let look = move || {
        let queues = spooler::queues()?;
        let Some(queue) = pick_queue(&queues, &model, ip).cloned() else { return Ok(None) };
        let jobs = spooler::jobs(&queue.name)?;
        Ok(Some((queue, jobs)))
    };
    match capped(LIMIT, || with_spooler(look)).await {
        Ok(Some((queue, jobs))) => judge_queue(&queue, &jobs),
        Ok(None) => (CheckOutcome::Fail, Some("Windows 裡還沒有這台印表機".into()), Some(FixId::RunSetup)),
        Err(_) => SKIPPED,
    }
}

fn judge_queue(queue: &Queue, jobs: &[Job]) -> Verdict {
    let off = |why: &str| (CheckOutcome::Fail, Some(why.to_string()), Some(FixId::SetPrinterOnline));
    if queue.work_offline {
        return off("勾選了「離線使用印表機」");
    }
    if queue.paused() {
        return off("已暫停列印");
    }
    let stuck = jobs.iter().filter(|j| j.stuck()).count();
    if queue.reported_offline() {
        return off("Windows 以為印表機已離線");
    }
    if stuck > 0 {
        return (CheckOutcome::Warn, Some(format!("{stuck} 個工作卡住")), Some(FixId::ClearQueue));
    }
    let waiting = jobs.iter().filter(|j| !j.finished()).count();
    pass((waiting > 0).then(|| format!("{waiting} 個工作進行中")))
}

async fn port_check(model: Model, ip: Option<Ipv4Addr>) -> Verdict {
    let Some(ip) = ip else { return SKIPPED };
    let start = Instant::now();
    let look = move || Ok(pick_queue(&spooler::queues()?, &model, Some(ip)).cloned());
    let found = capped(LIMIT, || with_spooler(look)).await;
    let Ok(Some(queue)) = found else { return SKIPPED };
    let stale = |old: &str| (CheckOutcome::Fail, Some(format!("{old} → {ip}")), Some(FixId::RepairPort));
    match &queue.link {
        Link::Tcp { .. } if queue.link.address() == Some(ip) => pass(ip.to_string()),
        Link::Tcp { host, .. } if queue.link.address().is_some() => stale(host),
        // A name such as BRW0080927AF1C2: right if the network knows it, and then it stays right.
        Link::Tcp { host, .. } => {
            let name = host.clone();
            let lookup = move || Ok((name.as_str(), 0).to_socket_addrs().map(Iterator::collect::<Vec<_>>).unwrap_or_default());
            let found: Vec<SocketAddr> = capped(LIMIT.saturating_sub(start.elapsed()), lookup).await.unwrap_or_default();
            if found.iter().any(|a| a.ip() == ip) {
                pass(format!("{host}（{ip}）"))
            } else {
                stale(host)
            }
        }
        Link::Wsd => (CheckOutcome::Warn, Some(format!("WSD 自動連接埠 → {ip}")), Some(FixId::RepairPort)),
        // Left alone: it may be plugged in. Setup adds a second queue for Wi-Fi.
        Link::Other => (CheckOutcome::Warn, Some(format!("{} → {ip}", queue.port)), Some(FixId::RunSetup)),
    }
}

async fn scanner_check(model: Model, ip: Option<Ipv4Addr>) -> Verdict {
    let look = move || Ok((scanner::state(&model)?, scanner::device(&model)?, scanner::obstacle(&model)));
    let (state, device, obstacle) = match capped(LIMIT, look).await {
        Ok(found) => found,
        Err(e) => {
            tracing::warn!("scanner: {e}");
            return SKIPPED;
        }
    };
    let warn = |why: String, fix| (CheckOutcome::Warn, Some(why), fix);
    match (ip.and_then(|ip| Some((state.stale(ip)?, ip))), device) {
        // The printer has moved and the scanner's setting has not.
        (Some((old, new)), _) => warn(format!("{old} → {new}"), Some(FixId::RepairPort)),
        // Half a device, from an installation that was interrupted or an older version of this app.
        (None, Some(_)) if ip.is_some_and(|ip| matches!(state, State::Ours { .. }) && !state.is_right_for(ip)) => {
            warn("掃描器的設定不完整，一鍵安裝可以修好".into(), Some(FixId::RunSetup))
        }
        (None, Some(name)) => pass(name),
        (None, None) => match obstacle {
            Some(why) => warn(format!("{why}；本程式可直接掃描"), None),
            None => warn("一鍵安裝可以加入".into(), Some(FixId::RunSetup)),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_queue_that_is_off_comes_before_its_stuck_jobs() {
        let mut queue = Queue {
            name: "q".into(),
            driver: "Brother DCP-1610W series".into(),
            port: "p".into(),
            link: Link::Other,
            work_offline: false,
            status: 0,
        };
        let stuck = [Job { id: 1, status: 2, age_secs: 1 }, Job { id: 2, status: 0, age_secs: 1 }];
        assert_eq!(judge_queue(&queue, &stuck).2, Some(FixId::ClearQueue));
        assert_eq!(judge_queue(&queue, &stuck[1..]).0, CheckOutcome::Pass);
        assert_eq!(judge_queue(&queue, &[]), pass(None));
        queue.status = 1;
        assert_eq!(judge_queue(&queue, &stuck).2, Some(FixId::SetPrinterOnline));
    }
}
