//! `lazuli run --platform macos`: the app on this Mac, in a window drawn by a webview (WKWebView, through wry) or by
//! Blitz (`--renderer blitz`)
//!
//! 1. build: `cargo +stable build` for this Mac, the app's client binary, with the platform and renderer cfgs
//!    (`super::rustflags("macos", ..)`), in `<target>/lazuli/macos-build/<renderer>`;
//! 2. run it here, in the foreground: what it prints is in this terminal, and Ctrl-C (or closing its window) ends it.
//!
//! The binary is not bundled into an `.app`: macOS runs it as it is. With `LAZULI_WEBVIEW_TEST` set (lazuli-webview's
//! test hook) the app gets it, as it gets the rest of this environment.
use super::Target;
use std::path::PathBuf;
use std::process::Command;

pub fn run(t: &Target) -> Result<(), String> {
    if !cfg!(target_os = "macos") { return Err("macos: runs on a Mac".into()) }
    let exe = build(t)?;
    // (no bundle, so no Info.plist: macOS asks on behalf of the app that started it, as for any program run from it)
    if !t.permissions.is_empty() {
        println!("macos: the app runs unbundled, so its permissions' descriptions are not used: macOS asks the user on behalf of this terminal");
    }
    println!("running {} ({})", t.name, exe.display());
    let status = Command::new(&exe).current_dir(t.dir).status().map_err(|e| format!("macos: cannot run {}: {e}", exe.display()))?;
    if status.success() { Ok(()) } else { Err(format!("macos: {} ended with {status}", t.name)) }
}

/// The app's client binary; cargo's output goes straight to the terminal
fn build(t: &Target) -> Result<PathBuf, String> {
    let mut cmd = Command::new("cargo");
    cmd.args(["+stable", "build", "--bin", t.bin]);
    if t.release { cmd.arg("--release"); }
    // (a target directory per renderer: their rustflags differ, and one shared would rebuild everything each time)
    let target = t.target.join("lazuli/macos-build").join(t.renderer);
    cmd.env("CARGO_TARGET_DIR", &target).env("CARGO_ENCODED_RUSTFLAGS", super::rustflags("macos", t.renderer)).env("LAZULI_CSS", super::css_env(t)).current_dir(t.dir);
    println!("building {} for macOS (renderer {})", t.name, t.renderer);
    let status = cmd.status().map_err(|e| format!("cannot run cargo: {e}"))?;
    if !status.success() { return Err(format!("macos: the build of {} failed", t.name)) }
    let exe = target.join(if t.release { "release" } else { "debug" }).join(t.bin);
    if !exe.exists() { return Err(format!("macos: the build made no {}", exe.display())) }
    Ok(exe)
}
