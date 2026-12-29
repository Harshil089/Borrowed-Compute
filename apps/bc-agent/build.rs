//! Builds `sidle-path.dll` (`src/job_path.rs`) for the agent to carry, on Windows only.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=src/job_path.rs");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("sidle-path.dll");
    let status = Command::new(std::env::var_os("RUSTC").unwrap())
        .args(["--edition", "2021", "--crate-name", "sidle_path", "--crate-type", "cdylib", "src/job_path.rs"])
        .args(["-C", "opt-level=s", "-C", "panic=abort", "-C", "strip=symbols", "-C", "target-feature=+crt-static"])
        .arg("--target").arg(std::env::var_os("TARGET").unwrap())
        .arg("-o").arg(&out)
        .status()
        .expect("starting rustc");
    assert!(status.success(), "building sidle-path.dll");
}
