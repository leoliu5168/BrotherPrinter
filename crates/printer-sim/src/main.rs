//! Run the fake printer: `printer-sim [ip] [ready|sleep|nopaper|jam|cover|lowtoner] [scan seconds]`
use printer_sim::{Condition, Options, Sim};
use std::time::Duration;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let condition = match args.get(1).map(String::as_str) {
        Some("sleep") => Condition::DeepSleep,
        Some("nopaper") => Condition::NoPaper,
        Some("jam") => Condition::PaperJam,
        Some("cover") => Condition::CoverOpen,
        Some("lowtoner") => Condition::LowToner,
        _ => Condition::Ready,
    };
    let options = Options {
        ip: args.first().and_then(|s| s.parse().ok()).unwrap_or([127, 0, 0, 1].into()),
        ports: [16161, 19100, 15492, 18080],
        condition,
        scan_time: Duration::from_secs(args.get(2).and_then(|s| s.parse().ok()).unwrap_or(8)),
        wake_time: Duration::from_secs(5),
        ..Options::default()
    };
    let sim = Sim::start(options).await;
    println!("snmp {} raw {} scan {} http {} on {}", sim.snmp, sim.raw, sim.scan, sim.http, sim.ip);
    std::future::pending::<()>().await;
}
