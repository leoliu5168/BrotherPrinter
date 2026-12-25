use crate::{lock, Event, Inner};
use bp_types::*;
use std::net::{IpAddr, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Often while something happens, rarely while the machine sleeps so that it can stay asleep.
fn interval(state: DeviceState, job_running: bool) -> Duration {
    let secs = match state {
        _ if job_running => 2,
        DeviceState::Printing | DeviceState::WarmingUp | DeviceState::Attention => 3,
        DeviceState::Ready | DeviceState::Unknown => 10,
        DeviceState::Offline => 8,
        DeviceState::Sleeping => 45,
    };
    Duration::from_secs(secs)
}

pub fn spawn_poller(inner: &Arc<Inner>) {
    let engine = inner.clone();
    let mut visible = inner.visible.subscribe();
    inner.rt.spawn(async move {
        let shutdown = engine.shutdown.clone();
        let poll = async {
            loop {
                // Hidden window: no traffic and no wakeups at all until it is shown again.
                if visible.wait_for(|v| *v).await.is_err() {
                    return;
                }
                let wait = engine.poll_once().await;
                tokio::select! {
                    _ = tokio::time::sleep(wait) => {}
                    _ = engine.poll_now.notified() => {}
                }
            }
        };
        tokio::select! {
            _ = poll => {}
            _ = shutdown.cancelled() => {}
        }
    });
}

/// The local address used to reach `target`. Connecting a UDP socket sends nothing.
pub fn host_ip(target: Option<IpAddr>) -> Option<IpAddr> {
    let target = target.unwrap_or_else(|| IpAddr::from([192, 168, 0, 1]));
    let any: IpAddr = if target.is_ipv4() { [0, 0, 0, 0].into() } else { std::net::Ipv6Addr::UNSPECIFIED.into() };
    let socket = UdpSocket::bind((any, 0)).ok()?;
    socket.connect((target, 9)).ok()?;
    socket.local_addr().ok().map(|a| a.ip()).filter(|ip| !ip.is_unspecified())
}

impl Inner {
    /// Returns how long to wait before asking again.
    async fn poll_once(&self) -> Duration {
        let Some(printer) = self.settings.get().printer else {
            return Duration::from_secs(3600);
        };
        let status = bp_net::fetch_status(printer.ip, self.ports).await;
        // The user may have switched printers while we were asking.
        if self.settings.get().printer.is_none_or(|p| p.ip != printer.ip) {
            return Duration::ZERO;
        }
        let wait = interval(status.state, self.jobs.any_active());
        *lock(&self.status) = Some(status.clone());
        self.emit(Event::Status(status));
        wait
    }

    pub(crate) async fn network_info(&self) -> NetworkInfo {
        let printer = self.settings.get().printer;
        let printer_link = async {
            match &printer {
                Some(p) => {
                    let mut link = bp_net::printer_wifi(p.ip, self.ports).await;
                    link.ip.get_or_insert(p.ip);
                    link
                }
                None => WifiLink::default(),
            }
        };
        let supplied = lock(&self.host_wifi).clone();
        let host_link = async {
            match supplied {
                Some(known) => known,
                None => {
                    let known = bp_windows::host_wifi().await;
                    (known.link, known.needs_permission)
                }
            }
        };
        let (printer_link, (mut host, needs_permission)) = tokio::join!(printer_link, host_link);
        if host.ip.is_none() {
            host.ip = host_ip(printer.as_ref().map(|p| p.ip));
        }
        NetworkInfo {
            same_subnet: printer.and_then(|p| bp_net::same_subnet(p.ip)),
            printer: printer_link,
            host,
            host_ssid_needs_permission: needs_permission,
        }
    }
}
