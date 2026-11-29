//! `lazuli`: builds and serves a Lazuli app (lazuli/cli/README.md).
//!
//! ```text
//! lazuli build [--release] [--static]   the client (limonite), its #[wasm] functions, the server: target/lazuli/
//! lazuli serve [--release] [--port N] [--open] [--watch]
//! ```
mod css;
mod jobs;
mod install;
mod minify;
mod deep_links;
mod permissions;
mod platforms;
mod project;
mod serve;
mod statics;
mod ui;

use jobs::{Job, Jobs, Log};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};

const USAGE: &str = "usage: lazuli build [--release] [--static]
       lazuli serve [--release] [--port N] [--open] [--watch]

  build   the client for the browser (limonite), its #[wasm] functions, and the server when the app has one;
          the files the browser loads go to target/lazuli/public
            --static  also the app as files any host serves (GitHub Pages, a bucket): each page rendered
                      ahead (with a server: from `/`, following links), 404.html; target/lazuli/static
  serve   build, then run the app's server (or, without one, serve target/lazuli/public) on 127.0.0.1:N
          (default 8080)
            --open    open the page in the browser
            --watch   rebuild when the app's sources (or the Lazuli crates it uses) change, restart its
                      server, and reload the page; a build that fails keeps the last one running
       lazuli run --platform macos|ios|android [--renderer webview|blitz] [--release]
  run     the app built natively for the platform and started there (this Mac, the iOS simulator, the
          Android emulator), drawn by the platform's webview (the default) or by Blitz
       lazuli css --platform P [--release]
  css     only the app's stylesheet for platform P, what `run` compiles in: target/lazuli/css/P/app.css (native
          tests read it; any platform's, on any machine)";

/// The Limonite release Lazuli is built for (its crates depend on limonite-port of the same series)
const LIMONITE_SERIES: &str = "0.1";

/// Limonite's script: `LIMONITE` (a checkout's `bin/limonite.mjs`, to work on both), else the installed `limonite`
/// command's (`cargo install limonite-cli`), which installs its pinned nightly and its prebuilt backend on first use.
/// Asked once per run (`serve --watch` builds again and again).
fn limonite() -> Result<PathBuf, String> {
    static FOUND: std::sync::OnceLock<Result<PathBuf, String>> = std::sync::OnceLock::new();
    FOUND.get_or_init(|| {
        if let Some(p) = std::env::var_os("LIMONITE") { return Ok(PathBuf::from(p)) }
        let none = || format!("Lazuli builds the browser's client with Limonite, and there is no `limonite` command: `cargo install limonite-cli --version '^{LIMONITE_SERIES}'` (or set LIMONITE to a Limonite checkout's bin/limonite.mjs)");
        let v = std::process::Command::new("limonite").arg("--version").output().map_err(|_| none())?;
        // `limonite 0.1.0 (rustc nightly-..)`
        let out = String::from_utf8_lossy(&v.stdout);
        let ver = out.split_whitespace().nth(1).unwrap_or("").to_string();
        if !(ver == LIMONITE_SERIES || ver.starts_with(&format!("{LIMONITE_SERIES}."))) {
            return Err(format!("this Lazuli needs Limonite {LIMONITE_SERIES}, and `limonite` is {}: `cargo install limonite-cli --version '^{LIMONITE_SERIES}'`", if ver.is_empty() { "something else" } else { &ver }));
        }
        // (the first time, it installs: its messages go to the terminal)
        let h = std::process::Command::new("limonite").arg("home").stderr(std::process::Stdio::inherit()).output().map_err(|_| none())?;
        if !h.status.success() { return Err("limonite could not install itself (above)".into()) }
        Ok(PathBuf::from(String::from_utf8_lossy(&h.stdout).trim()).join("bin/limonite.mjs"))
    }).clone()
}

pub(crate) struct Built { project: project::Project, public: PathBuf, server: Option<PathBuf> }

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first().map(String::as_str) else { eprintln!("{USAGE}"); std::process::exit(2) };
    let release = args.iter().any(|a| a == "--release");
    let port = args.iter().position(|a| a == "--port").map(|i| args.get(i + 1).and_then(|p| p.parse::<u16>().ok()).unwrap_or_else(|| fail("--port needs a number")));
    let theme = ui::Theme::detect();
    let open = args.iter().any(|a| a == "--open");
    let watch = args.iter().any(|a| a == "--watch");
    match cmd {
        "build" => {
            let b = build(release, &theme);
            if args.iter().any(|a| a == "--static") { static_site(&b, &theme) }
        }
        "serve" => { let b = build(release, &theme); serve::run(b, port.unwrap_or(8080), release, open, watch, &theme) }
        "run" => {
            let platform = args.iter().position(|a| a == "--platform").and_then(|i| args.get(i + 1)).cloned().unwrap_or_else(|| fail("run needs --platform macos|ios|android"));
            let dir = std::env::current_dir().unwrap_or_else(|_| fail("no current folder"));
            let p = project::load(&dir).unwrap_or_else(|e| fail(&e));
            let renderer = args.iter().position(|a| a == "--renderer").and_then(|i| args.get(i + 1)).cloned().unwrap_or_else(|| "webview".into());
            // the app's stylesheet for this platform (css.rs), compiled into the build
            let css = platform_css(&p, &platform, release);
            let t = platforms::Target { dir: &p.dir, name: &p.name, bin: &p.client_bin, target: &p.target, release, renderer: &renderer, css: css.as_deref(), permissions: &p.permissions, deep_links: &p.deep_links };
            platforms::run(&platform, &t).unwrap_or_else(|e| fail(&e))
        }
        "css" => {
            let platform = args.iter().position(|a| a == "--platform").and_then(|i| args.get(i + 1)).cloned().unwrap_or_else(|| fail("css needs --platform P"));
            let dir = std::env::current_dir().unwrap_or_else(|_| fail("no current folder"));
            let p = project::load(&dir).unwrap_or_else(|e| fail(&e));
            match platform_css(&p, &platform, release) {
                Some(out) => println!("\n  {} {}", paint(&theme, theme.lazuli_light, "stylesheet"), paint(&theme, theme.dim, &rel(&out, &p.dir))),
                None => fail("this app has no stylesheet ([package.metadata.lazuli.css] in its Cargo.toml)"),
            }
        }
        "help" | "--help" | "-h" => println!("{USAGE}"),
        _ => { eprintln!("lazuli: unknown command {cmd}\n{USAGE}"); std::process::exit(2) }
    }
}

/// The app's stylesheet for `platform` (css.rs), when it has one: target/lazuli/css/<platform>/app.css
fn platform_css(p: &project::Project, platform: &str, release: bool) -> Option<PathBuf> {
    p.css.as_ref().map(|c| {
        let out = p.target.join("lazuli/css").join(platform).join("app.css");
        css::build(c, platform, &p.target, &out, release).map(|_| out).unwrap_or_else(|e| fail(&e))
    })
}

/// `lazuli build --static` (statics.rs)
fn static_site(b: &Built, th: &ui::Theme) {
    let out = b.project.target.join("lazuli/static");
    let e = statics::export(&b.public, b.server.as_deref(), &b.project.dir, &b.project.static_routes, &out).unwrap_or_else(|e| fail(&e));
    println!("\n  {} {}", paint(th, th.lazuli_light, "static site"), paint(th, th.dim, &rel(&e.dir, &b.project.dir)));
    if b.server.is_some() {
        println!("  {} pages rendered ahead: {}", e.pages.len(), e.pages.iter().take(8).cloned().collect::<Vec<_>>().join(" ") + if e.pages.len() > 8 { " .." } else { "" });
        println!("  {}", paint(th, th.dim, "(a static host doesn't answer server functions: what a page loads with it is in the page; what the client asks for later fails)"));
    } else {
        println!("  {}", paint(th, th.dim, "(no server: index.html is also 404.html, so every URL starts the app; with server rendering each page would be its own file)"));
    }
    for (p, status, from) in &e.broken { println!("  warning: {p} answered {status} (linked from {from}): not in the site") }
}

fn fail(msg: &str) -> ! { eprintln!("error: {msg}"); std::process::exit(1) }

fn build(release: bool, theme: &ui::Theme) -> Built { try_build(release, theme).unwrap_or_else(|e| fail(&e)) }

/// The build (see `build`), or why it failed (what failed is printed above)
pub(crate) fn try_build(release: bool, theme: &ui::Theme) -> Result<Built, String> {
    let dir = std::env::current_dir().map_err(|_| "no current folder".to_string())?;
    let p = project::load(&dir)?;
    let (tx, rx) = mpsc::channel();
    if p.server_bin.is_some() && !p.hydrates {
        let _ = tx.send(Log::Line("warning: the app has a server, but its client is built without lazuli's `hydrate` feature, so it renders over the server's pages instead of adopting them".into()));
        let _ = tx.send(Log::Line("  = help: add \"lazuli/hydrate\" to the client's feature (`app = [\"lazuli/blitz\", \"lazuli/hydrate\"]`)".into()));
    }
    let mut list = vec![Job::new("client")];
    let wasm = p.wasm.then(|| { list.push(Job::new("wasm")); list.len() - 1 });
    let server = p.server_bin.as_ref().map(|_| { list.push(Job::new("server")); list.len() - 1 });
    let jobs: Jobs = Arc::new(Mutex::new(list));
    let server_target = p.target.join("lazuli/server-build");
    let mut threads = vec![jobs::client(&limonite()?, &p.dir, release, jobs.clone(), 0, wasm, tx.clone())];
    if let (Some(i), Some(bin)) = (server, &p.server_bin) { threads.push(jobs::server(&p.dir, bin, &server_target, release, jobs.clone(), i, tx.clone())) }
    drop(tx);
    let title = format!("building {} · {}", p.name, if release { "release" } else { "debug" });
    ui::run(&title, &jobs, &rx, theme);
    let ok = threads.into_iter().map(|t| t.join().unwrap_or(false)).fold(true, |a, b| a && b);
    if !ok { return Err("the build failed (above)".into()) }

    // the files the browser loads, in one folder
    let public = p.target.join("lazuli/public");
    if public.exists() { std::fs::remove_dir_all(&public).map_err(|e| format!("cannot clear {}: {e}", public.display()))? }
    std::fs::create_dir_all(&public).map_err(|e| format!("cannot create {}: {e}", public.display()))?;
    let js = p.target.join("js");
    let script = format!("{}.js", p.client_bin);
    if !js.join(&script).exists() { return Err(format!("limonite wrote no {script}")) }
    // release: the script and the modules it imports as one, minified (minify.rs)
    let inlined = if release {
        let b = minify::bundle(&js, &script).map_err(|e| format!("cannot minify the client: {e}"))?;
        std::fs::write(public.join(&script), b.main).map_err(|e| format!("cannot write {script}: {e}"))?;
        let mut done = b.inlined;
        for (f, code) in b.chunks { std::fs::write(public.join(&f), code).map_err(|e| format!("cannot write {f}: {e}"))?; done.push(f) }
        done
    } else { vec![] };
    for e in std::fs::read_dir(&js).map_err(|_| "limonite wrote no target/js".to_string())?.flatten() {
        let path = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if inlined.contains(&name) { continue }
        // (a module's source map only beside the module it maps: a release build's modules are minified, without one)
        let map_of = name.strip_suffix(".map").filter(|m| !release && !inlined.iter().any(|i| i == *m));
        if matches!(path.extension().and_then(|x| x.to_str()), Some("js" | "wasm")) && !name.ends_with(".d.ts") || map_of.is_some() {
            std::fs::copy(&path, public.join(&name)).map_err(|e| format!("cannot copy {}: {e}", path.display()))?;
        }
    }
    // the stylesheet (css.rs): `<client>.css` beside the script
    let sheet = format!("{}.css", p.client_bin);
    if let Some(c) = &p.css { css::build(c, "web", &p.target, &public.join(&sheet), release)? }
    if p.server_bin.is_none() {
        // the page: the app's own index.html, or one that loads the script into #app (and links the stylesheet)
        let link = if p.css.is_some() { format!("<link rel=stylesheet href=/{sheet}>") } else { String::new() };
        let page = std::fs::read_to_string(p.dir.join("index.html")).unwrap_or_else(|_| format!(
            "<!doctype html>\n<html><head><meta charset=utf-8><meta name=viewport content=\"width=device-width, initial-scale=1\"><title>{}</title>{link}</head>\n<body><div id=app></div><script type=module src=/{script}></script></body></html>\n", p.name));
        std::fs::write(public.join("index.html"), page).map_err(|e| format!("cannot write index.html: {e}"))?;
    }
    // the service worker and its manifest (install.rs), for an app that asks to be installed
    // (an app whose code registers the worker: lazuli::install, which asks for "/sw.js")
    let installs = std::fs::read_to_string(public.join(&script)).is_ok_and(|t| t.contains("\"/sw.js\"")) || std::fs::read_dir(&public).map(|d| d.flatten().any(|e| e.file_name().to_string_lossy().ends_with(".js") && std::fs::read_to_string(e.path()).is_ok_and(|t| t.contains("\"/sw.js\"")))).unwrap_or(false);
    install::write(&public, installs).map_err(|e| format!("cannot write the service worker: {e}"))?;
    let server = p.server_bin.as_ref().map(|b| server_target.join(if release { "release" } else { "debug" }).join(b));
    summary(&p, &public, &script, server.as_deref(), release, theme);
    Ok(Built { project: p, public, server })
}

fn rel(p: &Path, base: &Path) -> String { p.strip_prefix(base).map(|r| r.display().to_string()).unwrap_or_else(|_| p.display().to_string()) }
fn kb(n: usize) -> String { format!("{:.1} KB", n as f64 / 1024.0) }
fn brotli_len(b: &[u8]) -> usize {
    let mut out = vec![];
    let _ = brotli::BrotliCompress(&mut std::io::Cursor::new(b), &mut out, &brotli::enc::BrotliEncoderParams { quality: 11, ..Default::default() });
    out.len()
}

pub(crate) fn paint(theme: &ui::Theme, rgb: ratatui::style::Color, s: &str) -> String {
    use ratatui::style::Color;
    match rgb { Color::Rgb(r, g, b) if theme.color => format!("\x1b[38;2;{r};{g};{b}m{s}\x1b[0m"), Color::Indexed(i) if theme.color => format!("\x1b[38;5;{i}m{s}\x1b[0m"), _ => s.to_string() }
}

fn summary(p: &project::Project, public: &Path, script: &str, server: Option<&Path>, release: bool, th: &ui::Theme) {
    let mut files: Vec<_> = std::fs::read_dir(public).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    files.sort();
    // the app's script first
    files.sort_by_key(|f| f.file_name().is_none_or(|n| n != script));
    for f in &files {
        let Ok(b) = std::fs::read(f) else { continue };
        let name = rel(f, &p.dir);
        let fname = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if fname == "sw.js" || fname == "lazuli.json" || fname.ends_with(".map") { continue }
        let size = if f.extension().is_some_and(|x| x == "html") { String::new() } else { format!("{:>9}  {}", kb(b.len()), paint(th, th.lazuli_light, &format!("{} brotli", kb(brotli_len(&b))))) };
        println!("  {} {size}", paint(th, th.dim, &format!("{name:<44}")));
    }
    if let Some(s) = server { println!("  {} {:>9}", paint(th, th.dim, &format!("{:<44}", rel(s, &p.dir))), "the server") }
    if !release {
        println!("  {}", paint(th, th.dim, "(sizes before minifying: --release minifies; source maps beside each module)"));
        println!("  {}", paint(th, th.dim, "(to see Rust values as Rust in DevTools, turn on custom formatters: Chrome, Settings → Preferences → Console)"));
    }
}

