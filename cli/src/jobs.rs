//! The builds, each a child process read by a thread: how far it is (units done of the total, from cargo's unit
//! graph) and what it says (warnings, errors), for the display.
use serde_json::Value;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// the nightly limonite builds with (bin/limonite.mjs); also what counts a native build's units (`--unit-graph`)
pub const NIGHTLY: &str = "+nightly-2026-11-24";

/// The platform the browser's build is for, and its server's (a server renders what the browser shows): lazuli's
/// `platform="..."` and `#[platform(..)]` read it (lazuli/macros, platform.rs). rustc flags, as cargo's
/// CARGO_ENCODED_RUSTFLAGS separates them.
pub const PLATFORM_WEB: &str = "--cfg=lazuli_set\x1f--cfg=lazuli_platform=\"web\"";

#[derive(Clone, Copy, PartialEq)]
pub enum Status { Waiting, Running, Done(Duration), Failed(Duration) }

pub struct Job {
    pub label: &'static str,
    pub done: usize,
    pub total: Option<usize>,
    /// the unit cargo finished last
    pub unit: String,
    pub status: Status,
    pub started: Instant,
}
impl Job {
    pub fn new(label: &'static str) -> Job { Job { label, done: 0, total: None, unit: String::new(), status: Status::Waiting, started: Instant::now() } }
    pub fn ratio(&self) -> f64 {
        match (self.status, self.total) {
            (Status::Done(_), _) => 1.0,
            (_, Some(t)) if t > 0 => (self.done as f64 / t as f64).min(1.0),
            _ => 0.0,
        }
    }
    pub fn finished(&self) -> bool { matches!(self.status, Status::Done(_) | Status::Failed(_)) }
    fn start(&mut self) { if self.status == Status::Waiting { self.status = Status::Running; self.started = Instant::now() } }
    fn finish(&mut self, ok: bool) {
        if self.finished() { return }
        if self.status == Status::Waiting { self.started = Instant::now() }
        let t = self.started.elapsed();
        self.status = if ok { Status::Done(t) } else { Status::Failed(t) };
    }
}

pub type Jobs = Arc<Mutex<Vec<Job>>>;

/// A line for the log above the bars
pub enum Log { Line(String) }

/// cargo's own status lines (`Compiling x`): the bars say this already
fn is_status(l: &str) -> bool {
    let t = l.trim_start();
    ["Compiling ", "Finished ", "Blocking ", "Updating ", "Locking ", "Adding ", "Downloaded ", "Downloading ", "Fresh ", "Checking ", "Running ", "Building ", "Packaging ", "Unpacking "].iter().any(|s| t.starts_with(s)) && l.starts_with(' ')
}

/// The client: `limonite build`, its JS phase into job `js` and its `#[wasm]` phase into job `wasm` (when there is one)
pub fn client(limonite: &Path, dir: &Path, release: bool, jobs: Jobs, js: usize, wasm: Option<usize>, log: Sender<Log>) -> std::thread::JoinHandle<bool> {
    let mut cmd = Command::new("node");
    cmd.arg(limonite).arg("build").current_dir(dir).env("LIMONITE_PROGRESS", "1").env("LIMONITE_RUSTFLAGS", PLATFORM_WEB).stdout(Stdio::piped()).stderr(Stdio::piped());
    // (limonite builds with cargo's release profile either way; a debug build has source maps: the browser's developer
    // tools show the Rust it came from)
    if !release { cmd.env("LIMONITE_SOURCE_MAP", "1"); } else { cmd.env_remove("LIMONITE_SOURCE_MAP"); }
    std::thread::spawn(move || {
        jobs.lock().unwrap()[js].start();
        let mut child = match cmd.spawn() { Ok(c) => c, Err(e) => { let _ = log.send(Log::Line(format!("error: cannot run node (limonite): {e}"))); jobs.lock().unwrap()[js].finish(false); return false } };
        let out = child.stdout.take().unwrap();
        let out_log = log.clone();
        // (stdout: what limonite wrote, which the summary shows)
        let _ = out_log;
        let t = std::thread::spawn(move || for _ in BufReader::new(out).lines().map_while(Result::ok) {});
        let mut phase = js;
        for l in BufReader::new(child.stderr.take().unwrap()).lines().map_while(Result::ok) {
            if let Some(p) = l.strip_prefix("limonite:progress ") {
                let Ok(v) = serde_json::from_str::<Value>(p) else { continue };
                let mut j = jobs.lock().unwrap();
                if v["phase"] == "wasm" { if let Some(w) = wasm { if phase != w { j[js].finish(true); phase = w } } }
                let job = &mut j[phase];
                job.start();
                job.done = v["done"].as_u64().unwrap_or(0) as usize;
                job.total = v["total"].as_u64().map(|t| t as usize);
                if let Some(u) = v["unit"].as_str() { job.unit = u.to_string() }
                continue
            }
            if is_status(&l) { continue }
            if l.starts_with("limonite: wrote") || l.starts_with("limonite: building") || l.starts_with("wrote ") { continue }
            let _ = log.send(Log::Line(l));
        }
        let ok = child.wait().map(|s| s.success()).unwrap_or(false);
        let _ = t.join();
        let mut j = jobs.lock().unwrap();
        j[js].finish(ok);
        if let Some(w) = wasm { if j[w].status == Status::Waiting && ok { j[w].finish(true) } else { j[w].finish(ok) } }
        ok
    })
}

/// The server: its binary with only the `server` feature, natively (`cargo +stable build`), in a target directory of
/// its own (so it does not rebuild what the client's native build has)
pub fn server(dir: &Path, bin: &str, target: &Path, release: bool, jobs: Jobs, i: usize, log: Sender<Log>) -> std::thread::JoinHandle<bool> {
    let mut args: Vec<String> = ["build", "--no-default-features", "--features", "server", "--bin", bin].map(String::from).to_vec();
    if release { args.push("--release".into()) }
    let (dir, target) = (dir.to_path_buf(), target.to_path_buf());
    std::thread::spawn(move || {
        jobs.lock().unwrap()[i].start();
        let total = unit_count(&dir, &args, &target);
        jobs.lock().unwrap()[i].total = total;
        let child: Result<Child, _> = Command::new("cargo").arg("+stable").args(&args).arg("--message-format=json-render-diagnostics")
            .env("CARGO_TARGET_DIR", &target).env("CARGO_ENCODED_RUSTFLAGS", PLATFORM_WEB).current_dir(&dir).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
        let mut child = match child { Ok(c) => c, Err(e) => { let _ = log.send(Log::Line(format!("error: cannot run cargo: {e}"))); jobs.lock().unwrap()[i].finish(false); return false } };
        let err = child.stderr.take().unwrap();
        let err_log = log.clone();
        let t = std::thread::spawn(move || for l in BufReader::new(err).lines().map_while(Result::ok) { if !is_status(&l) { let _ = err_log.send(Log::Line(l)); } });
        for l in BufReader::new(child.stdout.take().unwrap()).lines().map_while(Result::ok) {
            if !l.contains("\"reason\":\"compiler-artifact\"") && !l.contains("\"reason\":\"build-script-executed\"") { continue }
            let Ok(v) = serde_json::from_str::<Value>(&l) else { continue };
            let mut j = jobs.lock().unwrap();
            j[i].done += 1;
            j[i].unit = package_name(v["package_id"].as_str().unwrap_or_default());
        }
        let ok = child.wait().map(|s| s.success()).unwrap_or(false);
        let _ = t.join();
        jobs.lock().unwrap()[i].finish(ok);
        ok
    })
}

/// how many units a build has (cargo's unit graph: nightly only; `None` without it)
fn unit_count(dir: &Path, args: &[String], target: &Path) -> Option<usize> {
    let out = Command::new("cargo").arg(NIGHTLY).arg(&args[0]).arg("--unit-graph").args(["-Z", "unstable-options"]).args(&args[1..])
        .env("CARGO_TARGET_DIR", target).current_dir(dir).stderr(Stdio::null()).output().ok()?;
    let v: Value = serde_json::from_slice(&out.stdout).ok()?;
    v["units"].as_array().map(|u| u.len())
}

/// `<source>#<name>@<version>` or `<source>/<name>#<version>`: the name
fn package_name(id: &str) -> String {
    let (src, v) = id.split_once('#').unwrap_or((id, ""));
    match v.split_once('@') { Some((n, _)) => n.to_string(), None => src.rsplit('/').next().unwrap_or_default().to_string() }
}
