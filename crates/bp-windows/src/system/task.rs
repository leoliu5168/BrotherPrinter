//! What may cross the line between the app and its elevated copy, and nothing else.
//!
//! The app runs without admin rights. For the few things that need them it starts its own exe once
//! more with "runas" and passes ONE of the operations below on the command line. Any program of the
//! same user could do that too (Windows still asks the user), so the elevated side treats every
//! argument as hostile: a closed set of operations, each value checked against a tight grammar, and
//! one accepted spelling per request. There is no request file that could be swapped after the
//! check, and no command, program or URL that the caller could choose.
use super::model::{is_host_address, is_our_port_name, is_valid_name, Model};
use bp_types::{CheckOutcome, ErrorCode, SetupStepId};
use std::net::Ipv4Addr;

pub const FLAG: &str = "--swiftprint-elevated";
/// Changes whenever the meaning of an argument does, so mixed versions refuse each other.
const VERSION: &str = "1";
/// ShellExecuteEx stops at about 2048 characters.
const MAX_COMMAND_LINE: usize = 1900;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Task {
    RestartSpooler,
    /// Deletes this queue's jobs, however stuck they are.
    ClearQueue {
        queue: String,
        model: Model,
        ip: Ipv4Addr,
    },
    /// Points this queue at the printer's address and switches it on again. `port` is for a queue
    /// whose own port cannot be changed.
    Reconnect {
        queue: String,
        model: Model,
        ip: Ipv4Addr,
        port: String,
    },
    Setup(Setup),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setup {
    pub model: Model,
    pub ip: Ipv4Addr,
    /// For a new queue; an existing one keeps its name.
    pub name: String,
    /// For a new port.
    pub port: String,
    pub driver: String,
    pub source: Source,
    /// Where the scanner's driver is, None to leave scanning alone. `Installed`: the device is there
    /// and only needs its settings.
    pub scanner: Option<Source>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// The spooler already has the driver.
    Installed,
    /// Already in Windows' driver store, listed in its INF folder under this name: `oem12.inf` for
    /// packages that were added, `prn....inf` for those that came with Windows.
    Store(String),
    /// An INF in an unpacked package on a local disk.
    Package(String),
}

/// Who asked: the pipe to report to and the process that owns it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    pub pipe: String,
    pub pid: u32,
}

impl Task {
    fn fields(&self) -> (&'static str, Vec<String>) {
        let on_queue = |queue: &String, model: &Model, ip: &Ipv4Addr| vec![queue.clone(), model.as_str().into(), ip.to_string()];
        match self {
            Task::RestartSpooler => ("restart-spooler", vec![]),
            Task::ClearQueue { queue, model, ip } => ("clear-queue", on_queue(queue, model, ip)),
            Task::Reconnect { queue, model, ip, port } => {
                ("reconnect", [on_queue(queue, model, ip), vec![port.clone()]].concat())
            }
            Task::Setup(s) => {
                let ip = s.ip.to_string();
                let (kind, inf) = words_of(Some(&s.source));
                let (scan_kind, scan_inf) = words_of(s.scanner.as_ref());
                let fields = [&s.name, s.model.as_str(), &ip, &s.port, &s.driver, kind, inf, scan_kind, scan_inf];
                ("setup", fields.into_iter().map(String::from).collect())
            }
        }
    }

    fn from_fields(verb: &str, fields: &[String]) -> Option<Self> {
        let fields: Vec<&str> = fields.iter().map(String::as_str).collect();
        let queue = |name: &str| is_valid_name(name).then(|| name.to_string());
        let address = |ip: &str| ip.parse().ok().filter(|ip| is_host_address(*ip));
        let port = |name: &str| is_our_port_name(name).then(|| name.to_string());
        Some(match (verb, fields.as_slice()) {
            ("restart-spooler", []) => Task::RestartSpooler,
            ("clear-queue", [q, m, ip]) => Task::ClearQueue { queue: queue(q)?, model: Model::parse(m)?, ip: address(ip)? },
            ("reconnect", [q, m, ip, p]) => {
                Task::Reconnect { queue: queue(q)?, model: Model::parse(m)?, ip: address(ip)?, port: port(p)? }
            }
            ("setup", [name, m, ip, p, driver, kind, inf, scan_kind, scan_inf]) => {
                let model = Model::parse(m)?;
                // Only ever a driver for this very machine.
                model.rank(driver).filter(|_| is_valid_name(driver))?;
                let source = source_of(kind, inf)??;
                let scanner = source_of(scan_kind, scan_inf)?;
                let driver = driver.to_string();
                Task::Setup(Setup { model, ip: address(ip)?, name: queue(name)?, port: port(p)?, driver, source, scanner })
            }
            _ => return None,
        })
    }
}

fn words_of(source: Option<&Source>) -> (&'static str, &str) {
    match source {
        None => ("none", ""),
        Some(Source::Installed) => ("installed", ""),
        Some(Source::Store(inf)) => ("store", inf),
        Some(Source::Package(inf)) => ("package", inf),
    }
}

/// The outer None: not a source at all.
fn source_of(kind: &str, inf: &str) -> Option<Option<Source>> {
    Some(match kind {
        "none" if inf.is_empty() => None,
        "installed" if inf.is_empty() => Some(Source::Installed),
        "store" if is_published_inf(inf) => Some(Source::Store(inf.to_string())),
        "package" if is_local_inf(inf) => Some(Source::Package(inf.to_string())),
        _ => return None,
    })
}

/// A plain file name in Windows' INF folder, which only administrators can write to.
pub fn is_published_inf(name: &str) -> bool {
    let stem = name.strip_suffix(".inf").unwrap_or_default().as_bytes();
    let ok = |b: &u8| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-');
    (1..=60).contains(&stem.len()) && stem.iter().all(ok)
}

/// `C:\folder\name.inf`: absolute, on a drive letter, no `..`, no stream, no device, no network path.
pub fn is_local_inf(path: &str) -> bool {
    let mut parts = path.split('\\');
    let drive = parts.next().unwrap_or_default().as_bytes();
    let drive_ok = matches!(drive, [letter, b':'] if letter.is_ascii_alphabetic());
    let parts: Vec<&str> = parts.collect();
    let part_ok = |p: &&str| {
        !p.is_empty()
            && !p.ends_with(['.', ' '])
            && !p.chars().any(|c| c.is_control() || matches!(c, '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
    };
    let file = parts.last().copied().unwrap_or_default();
    drive_ok && path.encode_utf16().count() < 260 && parts.iter().all(part_ok) && file.to_ascii_lowercase().ends_with(".inf")
}

/// 128 random bits in lower case hex.
fn is_pipe_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The arguments after the program name, ready to be joined with spaces. None when too long.
pub fn encode(caller: &Caller, task: &Task) -> Option<String> {
    let (verb, fields) = task.fields();
    let mut line = format!("{FLAG} {VERSION} {} {} {verb}", caller.pipe, caller.pid);
    for field in fields {
        line.push(' ');
        line.push_str(&escape(&field));
    }
    (line.len() <= MAX_COMMAND_LINE).then_some(line)
}

/// `args` start after `FLAG`. None unless they are exactly what `encode` produces.
pub fn decode(args: &[String]) -> Option<(Caller, Task)> {
    let [version, pipe, pid, verb, fields @ ..] = args else { return None };
    if version != VERSION || !is_pipe_id(pipe) {
        return None;
    }
    let caller = Caller { pipe: pipe.clone(), pid: pid.parse().ok().filter(|pid| *pid != 0)? };
    let fields = fields.iter().map(|f| unescape(f)).collect::<Option<Vec<_>>>()?;
    let task = Task::from_fields(verb, &fields)?;
    let again = encode(&caller, &task)?;
    again.split(' ').skip(1).eq(args.iter().map(String::as_str)).then_some((caller, task))
}

/// Letters, digits, `.` and `-` stay; everything else becomes `~` and four hex digits per UTF-16
/// unit, and an empty field a lone `~`. No quoting rules of any shell or runtime can bite.
fn escape(text: &str) -> String {
    if text.is_empty() {
        return "~".into();
    }
    text.encode_utf16().fold(String::new(), |mut out, unit| {
        match u8::try_from(unit) {
            Ok(b) if b.is_ascii_alphanumeric() || b == b'.' || b == b'-' => out.push(b as char),
            _ => out.push_str(&format!("~{unit:04x}")),
        }
        out
    })
}

fn unescape(text: &str) -> Option<String> {
    if text == "~" {
        return Some(String::new());
    }
    let mut units = Vec::new();
    let mut rest = text.as_bytes();
    while let [first, tail @ ..] = rest {
        if *first == b'~' {
            let hex = std::str::from_utf8(tail.get(..4)?).ok()?;
            units.push(u16::from_str_radix(hex, 16).ok()?);
            rest = &tail[4..];
        } else {
            units.push(u16::from(*first));
            rest = tail;
        }
    }
    let plain = String::from_utf16(&units).ok()?;
    (escape(&plain) == text).then_some(plain)
}

// ----------------------------------------------------------------- report ----

/// One line from the elevated copy to the app. The app shows only its own wording for these;
/// free text can appear nowhere but in `AppError::detail`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Report {
    Step(SetupStepId, CheckOutcome, Note),
    /// The printer is fine, scanning for other programs is not. Setup goes on.
    NoScanner(ErrorCode, String),
    Done,
    Failed(ErrorCode, String),
}

/// Why a step ended the way it did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Note {
    None,
    AlreadyThere,
    Repaired,
}

const STEPS: [(SetupStepId, &str); 4] = [
    (SetupStepId::InstallDriver, "driver"),
    (SetupStepId::CreatePort, "port"),
    (SetupStepId::AddPrinter, "printer"),
    (SetupStepId::InstallScanner, "scanner"),
];
const OUTCOMES: [(CheckOutcome, &str); 3] =
    [(CheckOutcome::Running, "running"), (CheckOutcome::Pass, "pass"), (CheckOutcome::Fail, "fail")];
const NOTES: [(Note, &str); 3] = [(Note::None, "none"), (Note::AlreadyThere, "already"), (Note::Repaired, "repaired")];
const CODES: [(ErrorCode, &str); 8] = [
    (ErrorCode::Internal, "internal"),
    (ErrorCode::NeedsAdmin, "admin"),
    (ErrorCode::DriverMissing, "driver"),
    (ErrorCode::CorruptFile, "corrupt"),
    (ErrorCode::FileAccess, "file"),
    (ErrorCode::NotSupportedHere, "unsupported"),
    (ErrorCode::Timeout, "timeout"),
    (ErrorCode::Cancelled, "cancelled"),
];
const MAX_DETAIL: usize = 400;

fn word<T: PartialEq + Copy>(table: &[(T, &'static str)], value: T) -> &'static str {
    table.iter().find(|(v, _)| *v == value).map_or(table[0].1, |(_, w)| w)
}

fn meaning<T: Copy>(table: &[(T, &'static str)], word: &str) -> Option<T> {
    table.iter().find(|(_, w)| *w == word).map(|(v, _)| *v)
}

fn with_detail(what: &str, code: ErrorCode, detail: &str) -> String {
    format!("{what} {} {}", word(&CODES, code), escape(&detail.chars().take(MAX_DETAIL).collect::<String>()))
}

fn detail_of(field: &str) -> Option<String> {
    let detail = unescape(field)?;
    let clean = detail.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    (detail.chars().count() <= MAX_DETAIL).then_some(clean)
}

impl Report {
    pub fn to_line(&self) -> String {
        match self {
            Report::Step(id, outcome, note) => {
                format!("step {} {} {}", word(&STEPS, *id), word(&OUTCOMES, *outcome), word(&NOTES, *note))
            }
            Report::Done => "done".into(),
            Report::Failed(code, detail) => with_detail("failed", *code, detail),
            Report::NoScanner(code, detail) => with_detail("no-scanner", *code, detail),
        }
    }

    pub fn from_line(line: &str) -> Option<Self> {
        Some(match line.split(' ').collect::<Vec<_>>().as_slice() {
            ["step", id, outcome, note] => {
                Report::Step(meaning(&STEPS, id)?, meaning(&OUTCOMES, outcome)?, meaning(&NOTES, note)?)
            }
            ["done"] => Report::Done,
            ["failed", code, detail] => Report::Failed(meaning(&CODES, code)?, detail_of(detail)?),
            ["no-scanner", code, detail] => Report::NoScanner(meaning(&CODES, code)?, detail_of(detail)?),
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IP: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 57);

    fn caller() -> Caller {
        Caller { pipe: "0123456789abcdef0123456789abcdef".into(), pid: 4242 }
    }
    fn setup(source: Source) -> Task {
        Task::Setup(Setup {
            model: Model::parse("DCP-1610W").unwrap(),
            ip: IP,
            name: "客廳的 Brother DCP-1610W".into(),
            port: "SwiftPrint-0080927AF1C2".into(),
            driver: "Brother DCP-1610W series".into(),
            scanner: Some(source.clone()),
            source,
        })
    }
    /// What the program sees: Windows splits at spaces, there is nothing to unquote.
    fn args(line: &str) -> Vec<String> {
        line.split(' ').skip(1).map(String::from).collect()
    }

    #[test]
    fn every_task_survives_the_command_line() {
        let model = Model::parse("DCP-1610W").unwrap();
        let queue = String::from("Brother \"DCP\" & 印表機 %PATH% ^x").replace('"', "'");
        let tasks = [
            Task::RestartSpooler,
            Task::ClearQueue { queue: queue.clone(), model: model.clone(), ip: IP },
            Task::Reconnect { queue, model, ip: IP, port: "SwiftPrint-192.168.1.57".into() },
            setup(Source::Installed),
            setup(Source::Store("oem12.inf".into())),
            setup(Source::Store("prnbr_cl-1.inf".into())),
            setup(Source::Package("C:\\Users\\小明 & co\\下載\\DCP 1610W\\32_64\\BRPRM14A.INF".into())),
        ];
        let Task::Setup(printer_only) = setup(Source::Installed) else { unreachable!("setup makes a setup") };
        let printer_only = Task::Setup(Setup { scanner: None, ..printer_only });
        for task in tasks.into_iter().chain([printer_only]) {
            let line = encode(&caller(), &task).unwrap();
            assert!(line.bytes().all(|b| b.is_ascii_alphanumeric() || b" -.~".contains(&b)), "{line}");
            assert_eq!(decode(&args(&line)), Some((caller(), task)));
        }
    }

    #[test]
    fn refuses_everything_else() {
        let good = args(&encode(&caller(), &setup(Source::Store("oem12.inf".into()))).unwrap());
        assert!(decode(&good).is_some());
        let with = |i: usize, value: &str| {
            let mut bad = good.clone();
            bad[i] = value.into();
            decode(&bad)
        };
        // version, pipe, pid, verb, name, model, ip, port, driver, kind, inf, scanner's kind, its inf
        for (i, value) in [
            (0, "2"),
            (1, "0123456789ABCDEF0123456789ABCDEF"),
            (1, "..~005c..~005cC$"),
            (1, ""),
            (2, "0"),
            (2, "+4242"),
            (2, "04242"),
            (2, "-1"),
            (3, "run"),
            (3, "Setup"),
            (3, "restart-spooler"),
            (4, "a~002cb"),
            (4, "~005c~005cserver~005cprinter"),
            (4, "~"),
            (4, "~0041"),
            (4, "~00"),
            (4, "~D83D"),
            (4, "~d83d"),
            (4, "a b"),
            (4, "\"x\""),
            (5, "DCP-1610w"),
            (6, "127.0.0.1"),
            (6, "192.168.1.057"),
            (6, "192.168.1.300"),
            (6, "example.com"),
            (6, "~003a~003a1"),
            (7, "LPT1~003a"),
            (7, "SwiftPrint-x"),
            (8, "Brother~0020HL-1210W"),
            (8, "Generic~0020~002f~0020Text~0020Only"),
            (9, "package"),
            (9, "download"),
            (10, "oem12.inf~0020x"),
            (10, "~002e~002e~005coem1.inf"),
            (10, "OEM1.INF"),
            (10, "oem1.exe"),
            (10, ".inf"),
            (10, "C~003a~005cx~005coem1.inf"),
            (9, "none"),
            (11, "none"),
            (11, "installed"),
            (11, "service"),
            (12, "~"),
            (12, "~002e~002e~005coem1.inf"),
        ] {
            assert_eq!(with(i, value), None, "argument {i} = {value}");
        }
        assert_eq!(decode(&good[..good.len() - 1]), None);
        assert_eq!(decode(&[good.clone(), vec!["extra".into()]].concat()), None);
        assert_eq!(decode(&[]), None);
    }

    #[test]
    fn package_paths_are_plain_local_paths() {
        for good in ["C:\\x.inf", "d:\\下載 (1)\\a.b\\X.INF"] {
            assert!(is_local_inf(good), "{good}");
        }
        for bad in [
            "x.inf",
            "C:x.inf",
            "\\x.inf",
            "\\\\server\\share\\x.inf",
            "\\\\?\\C:\\x.inf",
            "\\\\.\\pipe\\x.inf",
            "C:\\..\\x.inf",
            "C:\\a\\..\\x.inf",
            "C:\\a\\.\\x.inf",
            "C:\\\\x.inf",
            "C:\\x.inf:stream.inf",
            "C:/x.inf",
            "C:\\x.exe",
            "C:\\a \\x.inf",
            "C:\\x\0.inf",
            "",
            "C:\\",
        ] {
            assert!(!is_local_inf(bad), "{bad}");
        }
        assert!(!is_local_inf(&format!("C:\\{}\\x.inf", "a".repeat(300))));
    }

    #[test]
    fn a_command_line_that_windows_would_cut_is_refused() {
        let deep = format!("C:\\{}\\x.inf", "資料夾名稱很長".repeat(35));
        assert!(is_local_inf(&deep));
        assert_eq!(encode(&caller(), &setup(Source::Package(deep.repeat(2)))), None);
    }

    #[test]
    fn reports_round_trip_and_junk_is_dropped() {
        let reports = [
            Report::Step(SetupStepId::CreatePort, CheckOutcome::Pass, Note::Repaired),
            Report::Done,
            Report::Failed(ErrorCode::DriverMissing, "0xE000022F 沒有簽章".into()),
            Report::Failed(ErrorCode::Internal, String::new()),
            Report::NoScanner(ErrorCode::Timeout, "WIA 不理人".into()),
        ];
        for report in reports {
            assert_eq!(Report::from_line(&report.to_line()), Some(report));
        }
        // An unlisted code still arrives as a failure.
        let odd = Report::Failed(ErrorCode::PaperJam, "x".into()).to_line();
        assert_eq!(Report::from_line(&odd), Some(Report::Failed(ErrorCode::Internal, "x".into())));
        assert_eq!(Report::from_line("failed internal a~000ab"), Some(Report::Failed(ErrorCode::Internal, "a b".into())));
        for bad in ["", "done ", "Done", "step verify pass none", "step port pass", "failed x y", "failed internal ~zzzz"] {
            assert_eq!(Report::from_line(bad), None, "{bad}");
        }
        let long = Report::Failed(ErrorCode::Internal, "長".repeat(5000)).to_line();
        assert!(long.len() < 2100 && Report::from_line(&long).is_some());
    }
}
