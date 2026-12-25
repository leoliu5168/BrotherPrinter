fn main() {
    // Windows looks for a program's libraries in the program's own folder first. SwiftPrint lies in a
    // folder the user can write to, and part of it runs with admin rights during setup, so its
    // libraries must come from System32 only (0x800 = LOAD_LIBRARY_SEARCH_SYSTEM32). This covers
    // those loaded before `main`; `bp_windows::maybe_run_elevated_task` takes care of the rest.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    }
    tauri_build::build();
}
