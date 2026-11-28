//! `lazuli serve`: the app on 127.0.0.1:N, through its server or, without one, from its files; `--open` opens it in
//! the browser; `--watch` rebuilds when its sources change.
//!
//! With `--watch`, lazuli is in front: it answers on N and passes each request to the app's server on another port
//! (or serves the files itself), adding a line to every HTML page that reloads it when lazuli says so
//! (`/__lazuli/reload`, an event stream). A change to the app or to a crate it uses from a path (Lazuli's own, while
//! you work on it) rebuilds; a build that works restarts the server and reloads the open pages, one that fails
//! prints why and leaves the last one running.
use crate::{paint, try_build, ui, Built};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

/// what a page gets, with `--watch`: reload when lazuli says so
const RELOAD: &str = "<script>new EventSource(\"/__lazuli/reload\").onmessage = () => location.reload();</script>";

fn fail(msg: &str) -> ! { eprintln!("error: {msg}"); std::process::exit(1) }

pub fn run(b: Built, port: u16, release: bool, open: bool, watch: bool, th: &ui::Theme) {
    let url = format!("http://127.0.0.1:{port}");
    let what = if b.server.is_some() { "the app's server" } else { "its files" };
    let name = b.project.name.clone();
    let ready = || {
        println!("\n {} serving {} at {}  {}\n", paint(th, th.lazuli_light, "▶"), name, paint(th, th.pyrite, &url),
            paint(th, th.dim, &format!("({what}{}; Ctrl-C stops)", if watch { ", rebuilt when its sources change" } else { "" })));
        if open { open_browser(&url) }
    };
    if watch { return watching(b, port, release, th, ready) }
    match &b.server {
        Some(bin) => {
            let mut child = start_server(bin, port, &b);
            let id = child.id();
            let _ = ctrlc::set_handler(move || { let _ = Command::new("kill").arg(id.to_string()).status(); std::process::exit(0) });
            let out = child.stdout.take().unwrap();
            let mut said = false;
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                if !said && l.starts_with("listening on ") { ready(); said = true; continue }
                println!("{l}");
            }
            let s = child.wait().ok();
            if !s.is_some_and(|s| s.success()) { fail("the server stopped") }
        }
        None => {
            let listener = TcpListener::bind(("127.0.0.1", port)).unwrap_or_else(|e| fail(&format!("cannot listen on {url}: {e}")));
            let _ = ctrlc::set_handler(|| std::process::exit(0));
            ready();
            for s in listener.incoming().flatten() { let dir = b.public.clone(); std::thread::spawn(move || static_file(s, &dir, false)); }
        }
    }
}

fn start_server(bin: &Path, port: u16, b: &Built) -> Child {
    Command::new(bin).args(["--port", &port.to_string(), "--assets"]).arg(&b.public).current_dir(&b.project.dir)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap_or_else(|e| fail(&format!("cannot start {}: {e}", bin.display())))
}

/// `open` (macOS), `xdg-open` (Linux), `start` (Windows): the page in the default browser
fn open_browser(url: &str) {
    let r = if cfg!(target_os = "macos") { Command::new("open").arg(url).status() }
        else if cfg!(windows) { Command::new("cmd").args(["/C", "start", "", url]).status() }
        else { Command::new("xdg-open").arg(url).status() };
    if r.is_err() { eprintln!("(cannot open a browser: go to {url})") }
}

// ---- --watch

/// What lazuli has running: the app's server (on its own port) and the pages listening for a reload
struct Live { server: Option<Child>, server_port: u16, public: PathBuf, pages: Vec<TcpStream> }

fn watching(b: Built, port: u16, release: bool, th: &ui::Theme, ready: impl FnOnce()) {
    let listener = TcpListener::bind(("127.0.0.1", port)).unwrap_or_else(|e| fail(&format!("cannot listen on 127.0.0.1:{port}: {e}")));
    let live = Arc::new(Mutex::new(Live { server: None, server_port: 0, public: b.public.clone(), pages: vec![] }));
    if let Some(bin) = &b.server { restart(&live, bin, &b) }
    {
        let live = live.clone();
        let _ = ctrlc::set_handler(move || {
            if let Some(mut c) = live.lock().unwrap().server.take() { let _ = c.kill(); }
            std::process::exit(0)
        });
    }
    {
        let live = live.clone();
        std::thread::spawn(move || for s in listener.incoming().flatten() { let live = live.clone(); std::thread::spawn(move || front(s, &live)); });
    }
    ready();
    let sources = b.project.sources.clone();
    let mut seen = snapshot(&sources);
    loop {
        std::thread::sleep(Duration::from_millis(400));
        let now = snapshot(&sources);
        if now == seen { continue }
        // (let a save finish: wait until the files stop changing)
        std::thread::sleep(Duration::from_millis(250));
        seen = snapshot(&sources);
        println!("{}", paint(th, th.dim, "  (a source changed: building)"));
        match try_build(release, th) {
            Ok(b) => {
                if let Some(bin) = &b.server { restart(&live, bin, &b) }
                live.lock().unwrap().public = b.public.clone();
                let pages = std::mem::take(&mut live.lock().unwrap().pages);
                let n = pages.len();
                for mut p in pages { let _ = p.write_all(b"data: reload\n\n"); }
                println!("{}", paint(th, th.dim, &format!("  (built: {n} open page{} reloaded)", if n == 1 { "" } else { "s" })));
            }
            Err(e) => eprintln!("{}", paint(th, th.fail, &format!("  {e}: the last build keeps running"))),
        }
    }
}

/// (re)starts the app's server on a free port, and waits until it listens
fn restart(live: &Arc<Mutex<Live>>, bin: &Path, b: &Built) {
    if let Some(mut c) = live.lock().unwrap().server.take() { let _ = c.kill(); let _ = c.wait(); }
    let port = TcpListener::bind(("127.0.0.1", 0)).and_then(|l| l.local_addr()).map(|a| a.port()).unwrap_or(0);
    let mut child = start_server(bin, port, b);
    let out = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut said = false;
        for l in BufReader::new(out).lines().map_while(Result::ok) {
            if !said && l.starts_with("listening on ") { let _ = tx.send(()); said = true; continue }
            println!("{l}");
        }
    });
    let _ = rx.recv_timeout(Duration::from_secs(30));
    let mut l = live.lock().unwrap();
    l.server = Some(child);
    l.server_port = port;
}

/// every source file's time and size (the app's and its path crates', not what builds write)
fn snapshot(dirs: &[PathBuf]) -> Vec<(PathBuf, SystemTime, u64)> {
    let mut out = vec![];
    fn walk(d: &Path, out: &mut Vec<(PathBuf, SystemTime, u64)>) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if name == "target" || name.starts_with('.') || name == "node_modules" { continue }
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() { walk(&p, out); continue }
            if !matches!(p.extension().and_then(|x| x.to_str()), Some("rs" | "toml" | "css" | "html" | "js")) { continue }
            out.push((p, m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len()));
        }
    }
    for d in dirs { walk(d, &mut out) }
    out.sort();
    out
}

/// One connection to lazuli's port: the reload stream, or a request passed on to the app's server (or its files)
fn front(mut s: TcpStream, live: &Arc<Mutex<Live>>) {
    let Ok(clone) = s.try_clone() else { return };
    let mut r = BufReader::new(clone);
    let mut head = String::new();
    loop { let mut l = String::new(); if r.read_line(&mut l).map(|n| n == 0).unwrap_or(true) { return } head += &l; if l == "\r\n" { break } }
    let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
    if path == "/__lazuli/reload" {
        let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\n\r\n: lazuli\n\n");
        live.lock().unwrap().pages.push(s);
        return;
    }
    let (server_port, public) = { let l = live.lock().unwrap(); (l.server.as_ref().map(|_| l.server_port), l.public.clone()) };
    let Some(sp) = server_port else { return static_file_after(s, &head, &public) };
    // the request, as it came (its body by its length), to the app's server
    let len: usize = header(&head, "content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    let mut body = vec![0; len];
    if r.read_exact(&mut body).is_err() { return }
    let Ok(mut up) = TcpStream::connect(("127.0.0.1", sp)) else { let _ = s.write_all(b"HTTP/1.1 502 Bad Gateway\r\ncontent-length: 25\r\nconnection: close\r\n\r\nthe app's server is not up"); return };
    let mut req = String::new();
    for (i, l) in head.split("\r\n").enumerate() {
        let lower = l.to_ascii_lowercase();
        if i > 0 && (lower.starts_with("connection:") || lower.starts_with("accept-encoding:") || lower.starts_with("keep-alive:")) { continue }
        if l.is_empty() { break }
        req += l; req += "\r\n";
    }
    req += "connection: close\r\n\r\n";
    if up.write_all(req.as_bytes()).and_then(|_| up.write_all(&body)).is_err() { return }
    let mut resp = vec![];
    if up.read_to_end(&mut resp).is_err() { return }
    let _ = s.write_all(&with_reload(resp));
}

/// a header's value in a request or response head
fn header(head: &str, name: &str) -> Option<String> {
    head.split("\r\n").find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string()))
}

/// A response from the app's server: an HTML page gets the reload line (its body read whole: chunked or not)
fn with_reload(resp: Vec<u8>) -> Vec<u8> {
    let Some(at) = resp.windows(4).position(|w| w == b"\r\n\r\n") else { return resp };
    let head = String::from_utf8_lossy(&resp[..at]).to_string();
    if !header(&head, "content-type").is_some_and(|t| t.starts_with("text/html")) { return resp }
    let mut body = resp[at + 4..].to_vec();
    if header(&head, "transfer-encoding").is_some_and(|t| t.eq_ignore_ascii_case("chunked")) { body = unchunk(&body) }
    let mut html = String::from_utf8_lossy(&body).to_string();
    match html.rfind("</body>") { Some(i) => html.insert_str(i, RELOAD), None => html += RELOAD }
    let mut out = String::new();
    for (i, l) in head.split("\r\n").enumerate() {
        let lower = l.to_ascii_lowercase();
        if i > 0 && (lower.starts_with("content-length:") || lower.starts_with("transfer-encoding:") || lower.starts_with("connection:")) { continue }
        out += l; out += "\r\n";
    }
    out += &format!("content-length: {}\r\nconnection: close\r\n\r\n", html.len());
    let mut v = out.into_bytes();
    v.extend(html.into_bytes());
    v
}
pub(crate) fn unchunk(b: &[u8]) -> Vec<u8> {
    let (mut out, mut i) = (vec![], 0);
    while i < b.len() {
        let Some(e) = b[i..].windows(2).position(|w| w == b"\r\n") else { break };
        let n = usize::from_str_radix(String::from_utf8_lossy(&b[i..i + e]).split(';').next().unwrap_or("0").trim(), 16).unwrap_or(0);
        i += e + 2;
        if n == 0 || i + n > b.len() { break }
        out.extend_from_slice(&b[i..i + n]);
        i += n + 2;
    }
    out
}

/// One request for a file of `dir` (the head already read); a path without one is the page (`index.html`: the app
/// routes it). `reload`: an HTML page gets the reload line.
fn static_file_after(mut s: TcpStream, head: &str, dir: &Path) {
    let path = head.split_whitespace().nth(1).unwrap_or("/").split(['?', '#']).next().unwrap_or("/").to_string();
    let _ = s.write_all(&file_response(&path, dir, true));
}
fn static_file(mut s: TcpStream, dir: &Path, reload: bool) {
    let mut line = String::new();
    let mut r = BufReader::new(match s.try_clone() { Ok(c) => c, Err(_) => return });
    if r.read_line(&mut line).is_err() { return }
    loop { let mut h = String::new(); if r.read_line(&mut h).map(|n| n == 0).unwrap_or(true) || h == "\r\n" { break } }
    let path = line.split_whitespace().nth(1).unwrap_or("/").split(['?', '#']).next().unwrap_or("/").to_string();
    let _ = s.write_all(&file_response(&path, dir, reload));
}
fn file_response(path: &str, dir: &Path, reload: bool) -> Vec<u8> {
    let file = if path.split('/').any(|c| c == "..") { None } else {
        let f = dir.join(path.trim_start_matches('/'));
        if f.is_file() { Some(f) } else if Path::new(path).extension().is_none() { Some(dir.join("index.html")) } else { None }
    };
    match file.and_then(|f| std::fs::read(&f).ok().map(|b| (f, b))) {
        Some((f, mut b)) => {
            let ext = f.extension().and_then(|x| x.to_str());
            if reload && ext == Some("html") { let mut h = String::from_utf8_lossy(&b).to_string(); match h.rfind("</body>") { Some(i) => h.insert_str(i, RELOAD), None => h += RELOAD } b = h.into_bytes() }
            let ty = match ext { Some("html") => "text/html; charset=utf-8", Some("js") => "text/javascript", Some("wasm") => "application/wasm", Some("css") => "text/css", Some("json" | "map") => "application/json", Some("svg") => "image/svg+xml", Some("png") => "image/png", _ => "application/octet-stream" };
            let mut r = format!("HTTP/1.1 200 OK\r\ncontent-type: {ty}\r\ncontent-length: {}\r\ncache-control: no-cache\r\nconnection: close\r\n\r\n", b.len()).into_bytes();
            r.extend(b);
            r
        }
        None => b"HTTP/1.1 404 Not Found\r\ncontent-length: 9\r\nconnection: close\r\n\r\nnot found".to_vec(),
    }
}
