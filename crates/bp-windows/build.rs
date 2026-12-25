//! Builds `bp-sti`, the library that Brother's scanner driver needs to reach the machine, and has it
//! embedded: setup writes it to the disk from inside the program, so there is no second file that
//! could be missing or exchanged.
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(scanner_library)");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../bp-sti");
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    // Brother has made the driver for x64 only.
    if var("CARGO_CFG_TARGET_OS") != "windows" || var("CARGO_CFG_TARGET_ARCH") != "x86_64" {
        return;
    }
    let library = PathBuf::from(var("OUT_DIR")).join("swiftprint_sti.dll");
    // The compiler itself instead of cargo: the crate has no dependencies, and a cargo inside cargo
    // would want the other workspace members' packages and wait for locks.
    let mut rustc = Command::new(var("RUSTC"));
    rustc
        .args(["--crate-name", "swiftprint_sti", "--crate-type", "cdylib", "--edition", "2021"])
        .args(["-Copt-level=3", "-Ccodegen-units=1", "-Clto=fat", "-Cstrip=symbols", "--cap-lints", "allow"])
        .args(["--target", &var("TARGET")])
        .arg("-o")
        .arg(&library)
        .arg("../bp-sti/src/lib.rs");
    if var("CARGO_CFG_TARGET_ENV") == "msvc" {
        // The Windows service that loads it cannot count on Microsoft's C runtime being installed.
        rustc.arg("-Ctarget-feature=+crt-static");
    }
    if let Ok(linker) = std::env::var("RUSTC_LINKER") {
        rustc.arg(format!("-Clinker={linker}"));
    }
    let status = rustc.status().expect("start rustc for bp-sti");
    assert!(status.success(), "bp-sti did not compile: {status}");
    println!("cargo:rustc-cfg=scanner_library");
    println!("cargo:rustc-env=BP_STI_LIBRARY={}", library.display());
}
