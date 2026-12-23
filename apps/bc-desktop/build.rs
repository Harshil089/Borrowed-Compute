fn main() {
    // `macos-proxy` uses a Network framework function that macOS 13 lacks. Linked weakly,
    // the app still opens there; `reader.rs` does not use it before macOS 14.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg-bins=-Wl,-weak_framework,Network");
    }
    tauri_build::build()
}
