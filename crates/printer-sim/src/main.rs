//! Run the fake printer.
//!
//! `printer-sim [ip] [state] [scan seconds] [--ports snmp,raw,scan,http] [--wake seconds] [--jobs folder]`
//!
//! Without `--ports` it uses 16161, 19100, 15492 and 18080, for which nobody needs root; the real
//! machine has 161, 9100, 54921 and 80. Every finished print job becomes a file in `--jobs`.
//!
//! The states are ready, sleep, nopaper, jam, cover and lowtoner. A line on standard input changes
//! the running machine: one of the states, `stall` (it stops taking print data), `go` (it goes on)
//! or `scan <seconds>`.
use printer_sim::{Condition, Options, Sim};
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::mpsc;

const HELP: &str = "printer-sim [ip] [ready|sleep|nopaper|jam|cover|lowtoner] [scan seconds] \
                    [--ports snmp,raw,scan,http] [--wake seconds] [--jobs folder]";

fn condition(name: &str) -> Option<Condition> {
    Some(match name {
        "ready" => Condition::Ready,
        "sleep" => Condition::DeepSleep,
        "nopaper" => Condition::NoPaper,
        "jam" => Condition::PaperJam,
        "cover" => Condition::CoverOpen,
        "lowtoner" => Condition::LowToner,
        _ => return None,
    })
}

fn seconds(text: &str) -> Option<Duration> {
    text.parse().ok().and_then(|s| Duration::try_from_secs_f32(s).ok())
}

fn ports(text: &str) -> Option<[u16; 4]> {
    text.split(',').map(|p| p.parse().ok()).collect::<Option<Vec<_>>>()?.try_into().ok()
}

/// None for something it does not understand: a test must not run with other settings than it asked for.
fn parse(args: impl Iterator<Item = String>) -> Option<(Options, Option<PathBuf>)> {
    let mut options = Options {
        ports: [16161, 19100, 15492, 18080],
        scan_time: Duration::from_secs(8),
        wake_time: Duration::from_secs(5),
        ..Options::default()
    };
    let (mut jobs, mut place, mut args) = (None, 0, args);
    while let Some(arg) = args.next() {
        match (arg.as_str(), place) {
            ("--ports", _) => options.ports = ports(&args.next()?)?,
            ("--wake", _) => options.wake_time = seconds(&args.next()?)?,
            ("--jobs", _) => jobs = Some(PathBuf::from(args.next()?)),
            (flag, _) if flag.starts_with('-') => return None,
            (ip, 0) => (options.ip, place) = (ip.parse().ok()?, 1),
            (state, 1) => (options.condition, place) = (condition(state)?, 2),
            (time, 2) => (options.scan_time, place) = (seconds(time)?, 3),
            _ => return None,
        }
    }
    Some((options, jobs))
}

fn order(sim: &Sim, line: &str) -> bool {
    match line.split_once(' ').unwrap_or((line, "")) {
        ("stall", "") => sim.set(|o| o.stall_print = true),
        ("go", "") => sim.set(|o| o.stall_print = false),
        ("scan", time) => match seconds(time) {
            Some(time) => sim.set(|o| o.scan_time = time),
            None => return false,
        },
        (state, "") => match condition(state) {
            Some(state) => sim.set(|o| o.condition = state),
            None => return false,
        },
        _ => return false,
    }
    true
}

/// A line that whoever started us sees at once, even through a pipe.
fn say(line: String) {
    println!("{line}");
    let _ = std::io::stdout().flush();
}

#[tokio::main]
async fn main() {
    let Some((options, folder)) = parse(std::env::args().skip(1)) else {
        eprintln!("{HELP}");
        std::process::exit(2);
    };
    let sim = Sim::start(options).await;
    say(format!("snmp {} raw {} scan {} http {} on {}", sim.snmp, sim.raw, sim.scan, sim.http, sim.ip));

    let (orders, mut incoming) = mpsc::unbounded_channel();
    std::thread::spawn(move || std::io::stdin().lines().map_while(Result::ok).try_for_each(|line| orders.send(line)));
    let mut written = 0;
    loop {
        tokio::select! {
            Some(line) = incoming.recv() => {
                let known = order(&sim, line.trim());
                say(format!("{} {}", if known { "ok" } else { "unknown" }, line.trim()));
            }
            _ = tokio::time::sleep(Duration::from_millis(200)), if folder.is_some() => {}
            // Nobody to listen to and nothing to write: only serve.
            else => std::future::pending().await,
        }
        let Some(folder) = &folder else { continue };
        if sim.raw_connections() as usize <= written {
            continue;
        }
        for (i, job) in sim.jobs().iter().enumerate().skip(written) {
            let path = folder.join(format!("job-{:03}.prn", i + 1));
            match std::fs::write(&path, job) {
                Ok(()) => say(format!("job {} {} {}", i + 1, job.len(), path.display())),
                Err(e) => say(format!("job {} not written: {e}", i + 1)),
            }
            written = i + 1;
        }
    }
}
