//! `lazuli build --static`: the app as files any host serves as they are (GitHub Pages, a bucket, a CDN), in
//! `target/lazuli/static/`.
//!
//! * An app with a server (server rendering): the server is started, and its pages are fetched from `/`, following
//!   every same-site link, plus the routes the app lists (`[package.metadata.lazuli.static] routes = ["/a", ..]`,
//!   for pages nothing links to). Each page becomes `<path>/index.html`: a typed URL gets its page, with its content
//!   and a 200, and the client hydrates it. `404.html` is the app's page with nothing rendered in it: a URL that
//!   was not rendered ahead (a page nothing links to, or none of the app's) starts the app, which renders it.
//! * An app without one: its page is also `404.html`, so a typed URL starts the app, which routes it (with a 404
//!   status: search engines won't index those URLs; server rendering is what gives each its own page).
//! * `.nojekyll`: GitHub Pages serves every file as it is.
//!
//! What a static host can't do: answer server functions (`#[get]`, `#[post]`). A page's data is in the page
//! (`resource`); what the client asks for later has nowhere to go.
use std::collections::{BTreeSet, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// What the export did
pub struct Exported { pub dir: PathBuf, pub pages: Vec<String>, pub broken: Vec<(String, u16, String)> }

pub fn export(public: &Path, server: Option<&Path>, app_dir: &Path, routes: &[String], out: &Path) -> Result<Exported, String> {
    if out.exists() { std::fs::remove_dir_all(out).map_err(|e| format!("cannot clear {}: {e}", out.display()))? }
    copy_dir(public, out)?;
    std::fs::write(out.join(".nojekyll"), "").map_err(|e| format!("cannot write .nojekyll: {e}"))?;
    let Some(server) = server else {
        // (the app's page answers every path; the client routes it)
        std::fs::copy(out.join("index.html"), out.join("404.html")).map_err(|e| format!("cannot write 404.html: {e}"))?;
        return Ok(Exported { dir: out.to_path_buf(), pages: vec!["/".into()], broken: vec![] });
    };

    // the app's server, on a free port, until the pages are fetched
    let port = TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map(|a| a.port()).map_err(|e| format!("no free port: {e}"))?;
    let mut child = Command::new(server).args(["--port", &port.to_string(), "--assets"]).arg(public).current_dir(app_dir)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().map_err(|e| format!("cannot start {}: {e}", server.display()))?;
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut said = false;
        for l in BufReader::new(stdout).lines().map_while(Result::ok) { if !said && l.starts_with("listening on ") { let _ = tx.send(()); said = true } }
    });
    let stop = |mut child: std::process::Child| { drop(child.stdin.take()); let _ = child.kill(); let _ = child.wait(); };
    if rx.recv_timeout(Duration::from_secs(60)).is_err() { stop(child); return Err("the app's server did not say `listening on ..` within 60 seconds".into()) }

    let result = crawl(port, routes, out);
    stop(child);
    result
}

fn crawl(port: u16, routes: &[String], out: &Path) -> Result<Exported, String> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut queue: VecDeque<(String, String)> = VecDeque::new();
    for r in std::iter::once("/".to_string()).chain(routes.iter().cloned()) {
        let r = normalize(&r).ok_or(format!("[package.metadata.lazuli.static] routes: `{r}` is not a path (`/about`)"))?;
        if seen.insert(r.clone()) { queue.push_back((r, "(listed)".into())) }
    }
    let (mut pages, mut broken) = (vec![], vec![]);
    while let Some((path, from)) = queue.pop_front() {
        if pages.len() > 10_000 { return Err("more than 10,000 pages: stopped (a link that makes new URLs forever?)".into()) }
        let (status, ctype, body) = get(port, &path)?;
        if status != 200 || !ctype.starts_with("text/html") { broken.push((path, status, from)); continue }
        let html = String::from_utf8_lossy(&body).into_owned();
        for link in links(&html) {
            if seen.insert(link.clone()) { queue.push_back((link, path.clone())) }
        }
        let file = if path == "/" { out.join("index.html") } else { out.join(&path[1..]).join("index.html") };
        std::fs::create_dir_all(file.parent().unwrap()).map_err(|e| format!("cannot create {}: {e}", file.display()))?;
        std::fs::write(&file, &body).map_err(|e| format!("cannot write {}: {e}", file.display()))?;
        pages.push(path);
    }
    // 404.html: the app's page without content, so the client renders whatever path it is opened at (a page that
    // was not fetched, or the app's own not-found view); a server's render of one unknown path would be the wrong
    // page to hydrate at another
    let home = std::fs::read_to_string(out.join("index.html")).map_err(|e| format!("cannot read index.html: {e}"))?;
    match empty_app(&home) {
        Some(shell) => std::fs::write(out.join("404.html"), shell).map_err(|e| format!("cannot write 404.html: {e}"))?,
        None => eprintln!("warning: no <div id=app> in the page for `/`: no 404.html (a typed URL of a page not rendered ahead gets the host's own 404)"),
    }
    Ok(Exported { dir: out.to_path_buf(), pages, broken })
}

/// The page with its `#app` element emptied (the server's render and the data it carries removed)
fn empty_app(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let at = ["id=app", "id=\"app\"", "id='app'"].iter().filter_map(|k| lower.find(k)).min()?;
    let open = lower[..at].rfind("<div")?;
    let start = open + lower[open..].find('>')? + 1;
    // (to the `</div>` that closes it: divs counted)
    let (mut depth, mut i) = (1usize, start);
    while depth > 0 {
        let next_open = lower[i..].find("<div").map(|j| i + j);
        let next_close = lower[i..].find("</div").map(|j| i + j)?;
        match next_open {
            Some(o) if o < next_close && lower[o + 4..].starts_with([' ', '>', '/', '\t', '\n']) => { depth += 1; i = o + 4 }
            _ => { depth -= 1; i = next_close + 5; if depth == 0 { return Some(format!("{}{}", &html[..start], &html[next_close..])) } }
        }
    }
    None
}

/// `/a/b/` and `/a/b?x#y` -> `/a/b`; a file (`/app.js`), another site or not a path -> None
fn normalize(href: &str) -> Option<String> {
    let p = href.split(['#', '?']).next()?;
    if !p.starts_with('/') || p.starts_with("//") { return None }
    let p = p.trim_end_matches('/');
    let last = p.rsplit('/').next().unwrap_or("");
    if last.contains('.') { return None }
    Some(if p.is_empty() { "/".into() } else { p.to_string() })
}

/// The same-site page links of a page (`href="/..."`)
fn links(html: &str) -> Vec<String> {
    let mut out = vec![];
    let mut rest = html;
    while let Some(i) = rest.find("href=") {
        rest = &rest[i + 5..];
        let v = match rest.chars().next() {
            Some(q @ ('"' | '\'')) => rest[1..].split(q).next().unwrap_or(""),
            _ => rest.split(|c: char| c.is_whitespace() || c == '>').next().unwrap_or(""),
        };
        if let Some(p) = normalize(&v.replace("&amp;", "&")) { out.push(p) }
    }
    out
}

/// `GET path` from the app's server: status, content type, body
fn get(port: u16, path: &str) -> Result<(u16, String, Vec<u8>), String> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).map_err(|e| format!("cannot reach the app's server: {e}"))?;
    s.set_read_timeout(Some(Duration::from_secs(60))).ok();
    write!(s, "GET {path} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\naccept: text/html\r\nconnection: close\r\n\r\n").map_err(|e| format!("GET {path}: {e}"))?;
    let mut raw = vec![];
    s.read_to_end(&mut raw).map_err(|e| format!("GET {path}: {e}"))?;
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or(format!("GET {path}: no HTTP answer"))?;
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let body = &raw[split + 4..];
    let status = head.split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    let header = |name: &str| head.lines().find_map(|l| { let (k, v) = l.split_once(':')?; k.trim().eq_ignore_ascii_case(name).then(|| v.trim().to_string()) });
    let ctype = header("content-type").unwrap_or_default();
    let body = if header("transfer-encoding").is_some_and(|t| t.eq_ignore_ascii_case("chunked")) { crate::serve::unchunk(body) } else { body.to_vec() };
    Ok((status, ctype, body))
}

fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("cannot create {}: {e}", to.display()))?;
    for e in std::fs::read_dir(from).map_err(|e| format!("cannot read {}: {e}", from.display()))?.flatten() {
        let (src, dst) = (e.path(), to.join(e.file_name()));
        if src.is_dir() { copy_dir(&src, &dst)? } else { std::fs::copy(&src, &dst).map_err(|e| format!("cannot copy {}: {e}", src.display()))?; }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn page_links() {
        assert_eq!(normalize("/a/b/?x=1#top").as_deref(), Some("/a/b"));
        assert_eq!(normalize("/").as_deref(), Some("/"));
        assert_eq!(normalize("/app.js"), None);
        assert_eq!(normalize("//cdn.example/x"), None);
        assert_eq!(normalize("https://example.com/"), None);
        let html = r#"<a href="/todos/3">3</a><a href='/about#team'>x</a><a href=/plain>y</a><link href="/app.css"><a href="mailto:a@b">m</a>"#;
        assert_eq!(links(html), ["/todos/3", "/about", "/plain"]);
        let page = r#"<html><head><title>x</title></head><body><div id=app><!--[--><div class="a"><div>1</div></div><script type="text/plain" id="lazuli-data">{}</script><!--]--></div><script src=/a.js></script></body></html>"#;
        assert_eq!(empty_app(page).as_deref(), Some(r#"<html><head><title>x</title></head><body><div id=app></div><script src=/a.js></script></body></html>"#));
        assert_eq!(empty_app("<body><p>no app</p></body>"), None);
    }
}
