// Release builds are a window only; without this Windows opens a console next to it.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

/// The same program is started again for two chores, and must then never open a window:
/// converting one Office document, and the part of the setup that needs administrator rights.
#[cfg(desktop)]
fn main() {
    let args = || std::env::args_os().skip(1);
    if let Some(code) = bp_office::run_if_asked(args()).or_else(|| bp_windows::maybe_run_elevated_task(args())) {
        std::process::exit(code);
    }
    if let Ok(program) = std::env::current_exe() {
        bp_office::use_program(program);
    }
    swiftprint_lib::run();
}

/// Android starts the library, not a program.
#[cfg(mobile)]
fn main() {}
