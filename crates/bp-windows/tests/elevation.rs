//! The elevated copy, tested as a real process. This test has its own `main` because the program
//! that asks for admin rights is started again and must look at its arguments first, exactly like
//! the app does.
//!
//! Always (harmless, on any system): wrong arguments are refused before anything happens.
//! With `--ignored` on a CI machine: a real round trip that restarts the print spooler.
use std::ffi::OsString;

const FLAG: &str = "--swiftprint-elevated";

fn main() {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if let Some(code) = bp_windows::maybe_run_elevated_task(args.clone()) {
        let _ = std::fs::write(marker(), code.to_string());
        std::process::exit(code);
    }
    refuses_wrong_arguments();
    if args.iter().any(|a| a == "--ignored" || a == "--include-ignored") {
        round_trip();
    } else {
        println!("round trip skipped: it restarts the print spooler and runs on CI only");
    }
    println!("elevation: ok");
}

/// Written by the elevated copy, as proof that there was one.
fn marker() -> std::path::PathBuf {
    std::env::current_exe().unwrap().with_extension("elevated")
}

fn run(args: &[&str]) -> Option<i32> {
    bp_windows::maybe_run_elevated_task(args.iter().map(OsString::from))
}

fn refuses_wrong_arguments() {
    // Ordinary starts go on.
    for ordinary in [&[][..], &["document.pdf"], &["document.pdf", FLAG], &["--swiftprint-elevate"]] {
        assert_eq!(run(ordinary), None, "{ordinary:?}");
    }
    if !bp_windows::SUPPORTED {
        return;
    }
    const PIPE: &str = "0123456789abcdef0123456789abcdef";
    let wrong: [&[&str]; 9] = [
        &[],
        &["1"],
        &["1", PIPE, "1"],
        &["1", PIPE, "1", "run", "cmd.exe"],
        &["1", PIPE, "1", "restart-spooler", "extra"],
        &["1", "..~005cevil", "1", "restart-spooler"],
        &["2", PIPE, "1", "restart-spooler"],
        &["1", PIPE, "1", "clear-queue", "~005c~005cserver~005cq", "DCP-1610W", "192.0.2.1"],
        &["1", PIPE, "1", "RESTART-SPOOLER"],
    ];
    for args in wrong {
        let all = [&[FLAG], args].concat();
        assert_eq!(run(&all), Some(160), "{all:?}");
    }
    // Right in form, but nobody listens on that pipe: no work without a caller.
    let code = run(&[FLAG, "1", PIPE, "1", "restart-spooler"]);
    assert!(matches!(code, Some(161 | 162)), "{code:?}");
}

/// App -> UAC (silent on a CI machine) -> elevated copy -> spooler -> report -> app.
fn round_trip() {
    let on = |name: &str, value: &str| std::env::var(name).is_ok_and(|v| v == value);
    assert!(
        on("GITHUB_ACTIONS", "true") && on("SWIFTPRINT_SYSTEM_TESTS", "change-this-machine"),
        "refused: this test restarts the print spooler and is for CI machines only"
    );
    if !bp_windows::SUPPORTED {
        return;
    }
    // The CI user is an administrator already; without this the work would be done in place.
    std::env::set_var("SWIFTPRINT_FORCE_RELAUNCH", "1");
    let _ = std::fs::remove_file(marker());
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    runtime.block_on(bp_windows::apply_fix(bp_types::FixId::RestartSpooler, None)).expect("elevated round trip");
    assert_eq!(std::fs::read_to_string(marker()).expect("an elevated copy ran"), "0");
    let _ = std::fs::remove_file(marker());
    println!("round trip: ok");
}
