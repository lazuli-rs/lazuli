//! `lazuli run --platform ios`: the app in the iOS simulator, drawn by a webview (WKWebView, through wry) or by Blitz
//! (`--renderer blitz`: winit on iOS)
//!
//! 1. build: `cargo +stable build --target aarch64-apple-ios-sim` (`x86_64-apple-ios` on an Intel Mac), the app's
//!    client binary, with the platform and renderer cfgs (`super::rustflags("ios", ..)`: webview or blitz), in
//!    `<target>/lazuli/ios-build/<renderer>`;
//! 2. bundle: `<target>/lazuli/ios/<name>.app`: the binary and an `Info.plist` (assets/ios/Info.plist, adapted from
//!    the Dioxus CLI's: see assets/ios/NOTICE), signed ad hoc (the simulator needs no more);
//! 3. a simulator: `LAZULI_IOS_SIMULATOR` (a name or UDID), else one already booted, else the iPhone booted last
//!    (else the first iPhone) of the newest iOS runtime; booted with `simctl boot`;
//! 4. `simctl install`, then `simctl launch --console-pty`: Simulator.app's window shows the device, and the app's
//!    output is printed here until it exits (bundle id `dev.lazuli.<name>`).
//!
//! With `LAZULI_WEBVIEW_TEST` set (lazuli-webview's test hook) the simulator stays headless, the script is passed to
//! the app (`SIMCTL_CHILD_...`), and no `lazuli-test:` line by the time it exits is an error.
//!
//! Blitz in the simulator: it builds, installs and starts, then panics in wgpu: vello needs
//! `DownlevelFlags(INDIRECT_EXECUTION)`, which the simulator's Metal does not have. It needs a real device (not done
//! here) or Blitz's CPU renderer; `--renderer webview` (the default) works in the simulator.
//!
//! Real devices (signing with a team's identity and provisioning profile, `devicectl`) are not done.
use super::Target;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const INFO_PLIST: &str = include_str!("../../assets/ios/Info.plist");
/// the oldest iOS the bundle says it runs on (rustc's own minimum for the simulator targets is lower)
const MIN_OS: &str = "14.0";

pub fn run(t: &Target) -> Result<(), String> {
    if !cfg!(target_os = "macos") { return Err("ios: needs a Mac with Xcode".into()) }
    let triple = if cfg!(target_arch = "x86_64") { "x86_64-apple-ios" } else { "aarch64-apple-ios-sim" };
    tool_check(triple)?;
    let exe = build(t, triple)?;
    let id = bundle_id(t.name);
    let app = bundle(t, &exe, &id)?;
    let sim = simulator()?;
    boot(&sim)?;
    println!("installing {} in {} ({})", app.display(), sim.name, sim.udid);
    simctl(&["install", &sim.udid, path_str(&app)?])?;
    launch(&sim, &id, t.renderer)
}

/// what goes wrong with Blitz in the simulator (see the module's doc)
const BLITZ_IN_SIMULATOR: &str = "Blitz does not run in the iOS simulator: vello (through wgpu) needs DownlevelFlags(INDIRECT_EXECUTION), which the simulator's Metal does not have; use `--renderer webview` (the default) there";

/// xcrun, and the Rust target (installed with rustup: we do not install it)
fn tool_check(triple: &str) -> Result<(), String> {
    let ok = Command::new("xcrun").args(["simctl", "help"]).stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false);
    if !ok { return Err("ios: `xcrun simctl` does not run: install Xcode (and select it: `xcode-select -s /Applications/Xcode.app`)".into()) }
    let out = Command::new("rustc").args(["+stable", "--print", "sysroot"]).output().map_err(|e| format!("cannot run rustc: {e}"))?;
    let sysroot = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    if !sysroot.join("lib/rustlib").join(triple).exists() {
        return Err(format!("ios: the Rust target {triple} is not installed (`rustup +stable target add {triple}`)"));
    }
    Ok(())
}

/// The app's client binary for the simulator; cargo's output goes straight to the terminal
fn build(t: &Target, triple: &str) -> Result<PathBuf, String> {
    let mut cmd = Command::new("cargo");
    cmd.args(["+stable", "build", "--target", triple, "--bin", t.bin]);
    if t.release { cmd.arg("--release"); }
    // (a target directory per renderer: their rustflags differ, and one shared would rebuild everything each time)
    let target = t.target.join("lazuli/ios-build").join(t.renderer);
    cmd.env("CARGO_TARGET_DIR", &target).env("CARGO_ENCODED_RUSTFLAGS", super::rustflags("ios", t.renderer)).env("LAZULI_CSS", super::css_env(t)).current_dir(t.dir);
    println!("building {} for the iOS simulator ({triple}, renderer {})", t.name, t.renderer);
    let status = cmd.status().map_err(|e| format!("cannot run cargo: {e}"))?;
    if !status.success() { return Err(format!("ios: the build of {} failed", t.name)) }
    let exe = target.join(triple).join(if t.release { "release" } else { "debug" }).join(t.bin);
    if !exe.exists() { return Err(format!("ios: the build made no {}", exe.display())) }
    Ok(exe)
}

/// `dev.lazuli.<name>`: a bundle id has only letters, digits, `-` and `.`
fn bundle_id(name: &str) -> String {
    let n: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' }).collect();
    format!("dev.lazuli.{n}")
}

/// `<target>/lazuli/ios/<name>.app`, made anew: the binary, Info.plist, an ad-hoc signature
fn bundle(t: &Target, exe: &Path, id: &str) -> Result<PathBuf, String> {
    let app = t.target.join("lazuli/ios").join(format!("{}.app", t.name));
    let io = |what: &str, e: std::io::Error| format!("ios: {what} {}: {e}", app.display());
    if app.exists() { std::fs::remove_dir_all(&app).map_err(|e| io("cannot remove the old", e))?; }
    std::fs::create_dir_all(&app).map_err(|e| io("cannot make", e))?;
    std::fs::copy(exe, app.join(t.bin)).map_err(|e| io("cannot copy the binary into", e))?;
    let plist = INFO_PLIST
        .replace("{{display_name}}", &xml_escape(t.name))
        .replace("{{executable}}", &xml_escape(t.bin))
        .replace("{{bundle_id}}", id)
        .replace("{{version}}", &xml_escape(&version(t.dir)))
        .replace("{{platform}}", "iPhoneSimulator")
        .replace("{{min_os}}", MIN_OS)
        .replace("{{permissions}}", &(t.permissions.plist_xml(crate::permissions::Apple::Ios) + &t.deep_links.plist_xml(id)?));
    std::fs::write(app.join("Info.plist"), plist).map_err(|e| io("cannot write Info.plist in", e))?;
    let out = Command::new("codesign").args(["--force", "--sign", "-"]).arg(&app).output().map_err(|e| format!("cannot run codesign: {e}"))?;
    if !out.status.success() { return Err(format!("ios: codesign failed:\n{}", String::from_utf8_lossy(&out.stderr))) }
    Ok(app)
}

/// the package's version (CFBundleVersion: numbers and dots), from its Cargo.toml; 0.1.0 if it has none
fn version(dir: &Path) -> String {
    let toml = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap_or_default();
    toml.lines()
        .find_map(|l| { let l = l.trim(); l.strip_prefix("version")?.trim_start().strip_prefix('=').map(|v| v.trim().trim_matches('"').to_string()) })
        .map(|v| v.split(|c: char| !(c.is_ascii_digit() || c == '.')).next().unwrap_or("").to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "0.1.0".into())
}

fn xml_escape(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") }

fn path_str(p: &Path) -> Result<&str, String> { p.to_str().ok_or_else(|| format!("ios: a path that is not UTF-8: {}", p.display())) }

struct Sim { udid: String, name: String, booted: bool }

/// The simulator to run in (see the module's doc)
fn simulator() -> Result<Sim, String> {
    let out = Command::new("xcrun").args(["simctl", "list", "devices", "available", "-j"]).output().map_err(|e| format!("cannot run xcrun: {e}"))?;
    if !out.status.success() { return Err(format!("ios: `simctl list` failed:\n{}", String::from_utf8_lossy(&out.stderr))) }
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|e| format!("ios: `simctl list`: {e}"))?;
    // (runtime, device) for the iOS runtimes, newest runtime first
    let mut runtimes: Vec<(Vec<u32>, &Vec<serde_json::Value>)> = json["devices"].as_object().into_iter().flatten()
        .filter_map(|(rt, devs)| {
            let v = rt.strip_prefix("com.apple.CoreSimulator.SimRuntime.iOS-")?;
            Some((v.split('-').filter_map(|n| n.parse().ok()).collect(), devs.as_array()?))
        })
        .collect();
    runtimes.sort_by(|a, b| b.0.cmp(&a.0));
    let devices: Vec<&serde_json::Value> = runtimes.iter().flat_map(|(_, d)| d.iter()).collect();
    if devices.is_empty() { return Err("ios: no iOS simulators (add an iOS runtime and a device in Xcode: Settings > Components)".into()) }
    let sim = |d: &serde_json::Value| Sim {
        udid: d["udid"].as_str().unwrap_or_default().to_string(),
        name: d["name"].as_str().unwrap_or_default().to_string(),
        booted: d["state"].as_str() == Some("Booted"),
    };
    if let Ok(want) = std::env::var("LAZULI_IOS_SIMULATOR") {
        return devices.iter().find(|d| d["udid"].as_str() == Some(want.as_str())).or_else(|| devices.iter().find(|d| d["name"].as_str() == Some(want.as_str())))
            .map(|d| sim(d)).ok_or_else(|| format!("ios: no simulator `{want}` (LAZULI_IOS_SIMULATOR; `xcrun simctl list devices available` lists them)"));
    }
    if let Some(d) = devices.iter().find(|d| d["state"].as_str() == Some("Booted")) { return Ok(sim(d)) }
    let newest = runtimes[0].1;
    let iphone = |d: &&serde_json::Value| d["name"].as_str().is_some_and(|n| n.starts_with("iPhone"));
    let d = newest.iter().filter(|d| d["lastBootedAt"].is_string()).filter(iphone).max_by_key(|d| d["lastBootedAt"].as_str().map(str::to_string))
        .or_else(|| newest.iter().find(iphone))
        .unwrap_or(devices[0]);
    Ok(sim(d))
}

/// Boots it (without Simulator.app's window: `launch` opens that when the app is to be seen), and waits until it has booted
fn boot(sim: &Sim) -> Result<(), String> {
    if !sim.booted {
        println!("booting the simulator {} ({})", sim.name, sim.udid);
        let out = Command::new("xcrun").args(["simctl", "boot", &sim.udid]).output().map_err(|e| format!("cannot run xcrun: {e}"))?;
        // (booted meanwhile: "Unable to boot device in current state: Booted")
        if !out.status.success() && !String::from_utf8_lossy(&out.stderr).contains("current state: Booted") {
            return Err(format!("ios: cannot boot {}:\n{}", sim.name, String::from_utf8_lossy(&out.stderr)));
        }
    }
    simctl(&["bootstatus", &sim.udid, "-b"]).map(|_| ())
}

/// `xcrun simctl <args>`: its stdout, or why it failed
fn simctl(args: &[&str]) -> Result<String, String> {
    let out = Command::new("xcrun").arg("simctl").args(args).output().map_err(|e| format!("cannot run xcrun: {e}"))?;
    if !out.status.success() { return Err(format!("ios: `simctl {}` failed:\n{}", args[0], String::from_utf8_lossy(&out.stderr))) }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Starts the app (a running one is stopped first). With the test hook, stays on its console until it exits.
fn launch(sim: &Sim, id: &str, renderer: &str) -> Result<(), String> {
    let test = std::env::var("LAZULI_WEBVIEW_TEST").ok();
    let mut cmd = Command::new("xcrun");
    cmd.args(["simctl", "launch", "--terminate-running-process"]);
    if test.is_some() { cmd.arg("--console-pty"); }
    cmd.args([sim.udid.as_str(), id]);
    let Some(script) = test else {
        // to be seen: Simulator.app's window, on this device; then the app's console here until it exits (Ctrl-C
        // leaves it running)
        let _ = Command::new("open").args(["-a", "Simulator", "--args", "-CurrentDeviceUDID", &sim.udid]).status();
        cmd.arg("--console-pty");
        println!("starting {id} in {} ({}); its output follows (Ctrl-C stops following it)", sim.name, sim.udid);
        let status = cmd.status().map_err(|e| format!("cannot run xcrun: {e}"))?;
        if !status.success() {
            let hint = if renderer == "blitz" { format!("\n  ({BLITZ_IN_SIMULATOR})") } else { String::new() };
            return Err(format!("ios: {id} ended with {status}{hint}"));
        }
        return Ok(());
    };
    // the app gets SIMCTL_CHILD_X as X
    cmd.env("SIMCTL_CHILD_LAZULI_WEBVIEW_TEST", script).stdout(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("cannot run xcrun: {e}"))?;
    let (mut done, mut indirect) = (false, false);
    for line in BufReader::new(child.stdout.take().unwrap()).lines().map_while(Result::ok) {
        // (the pty's line ends are \r\n)
        let line = line.trim_end_matches('\r');
        done |= line.starts_with("lazuli-test: ");
        indirect |= line.contains("INDIRECT_EXECUTION");
        println!("{line}");
    }
    let status = child.wait().map_err(|e| format!("ios: simctl launch: {e}"))?;
    if !status.success() { return Err(format!("ios: `simctl launch` failed ({status})")) }
    if !done {
        let hint = if indirect { format!(" ({BLITZ_IN_SIMULATOR})") } else { String::new() };
        return Err(format!("ios: the app exited before its test called __lazuliTestDone{hint}"));
    }
    Ok(())
}
