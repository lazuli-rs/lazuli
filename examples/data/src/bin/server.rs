//! The server functions (`/api/..`), every page rendered with its data, and the client's files from DIR.
//! `server [--port N] [--assets DIR] [--script URL]` (`--script`: a module script in every page's head, a check's);
//! prints `listening on http://..`; exits when its standard input closes. For an installed app (lazuli-cli's service
//! worker): `x-lazuli-shell: 1` gets the page without content, `x-lazuli-data: <version>` only the page's data (and
//! `x-lazuli-version`, this build's). `GET /__stats`: pages rendered and data answered (a check's).
//!
//! A page renders on a blocking thread: Lazuli's state is the thread's own (not `Send`), so the render runs there,
//! on the runtime's handle (its server functions may await I/O).
use lazuli_server::axum::{self, extract::Request, http::header, response::{IntoResponse, Response}};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

static PAGES: AtomicUsize = AtomicUsize::new(0);
static DATA: AtomicUsize = AtomicUsize::new(0);

#[tokio::main]
async fn main() {
    let (mut port, mut assets, mut script) = (3000u16, PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/target/lazuli/public")), None);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--port" => port = args.next().and_then(|p| p.parse().ok()).expect("--port N"),
            "--assets" => assets = args.next().expect("--assets DIR").into(),
            "--script" => script = Some(args.next().expect("--script URL")),
            _ => panic!("server: unknown argument {a}"),
        }
    }
    std::thread::spawn(|| { let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink()); std::process::exit(0) });
    let app = lazuli_server::router().fallback(move |req: Request| {
        let (assets, script) = (assets.clone(), script.clone());
        async move {
            let path = req.uri().path().to_string();
            if path == "/__stats" { return format!("pages {} data {}", PAGES.load(Ordering::SeqCst), DATA.load(Ordering::SeqCst)).into_response() }
            // a path with a file extension is a file (or nothing), anything else a page
            if let Some(ext) = path.rsplit('/').next().and_then(|n| n.rsplit_once('.')).map(|x| x.1) {
                let ty = match ext { "js" => "text/javascript", "json" => "application/json", "wasm" => "application/wasm", _ => "application/octet-stream" };
                let name = path.trim_start_matches('/');
                if name.contains('/') || name.starts_with('.') { return Response::builder().status(404).body("not found".into()).unwrap() }
                return match std::fs::read(assets.join(name)) { Ok(b) => ([(header::CONTENT_TYPE, ty)], b).into_response(), Err(_) => Response::builder().status(404).body("not found".into()).unwrap() };
            }
            let handle = tokio::runtime::Handle::current();
            let add = |p: String| match &script { Some(s) => p.replace("</head>", &format!("<script type=module src={s}></script></head>")), None => p };
            if req.headers().get("x-lazuli-shell").is_some() { return ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], add(data::shell(""))).into_response() }
            if req.headers().get("x-lazuli-data").is_some() {
                DATA.fetch_add(1, Ordering::SeqCst);
                let (status, text) = tokio::task::spawn_blocking(move || handle.block_on(data::page_data(&path))).await.expect("server: the render panicked");
                // (this build's version, from the client's manifest: an installed app on another updates)
                let version = std::fs::read_to_string(assets.join("lazuli.json")).ok().and_then(|j| j.split("\"version\":\"").nth(1).and_then(|r| r.split('"').next()).map(String::from)).unwrap_or_default();
                return (axum::http::StatusCode::from_u16(status).unwrap(), [(header::CONTENT_TYPE, "text/plain; charset=utf-8".to_string()), (header::HeaderName::from_static("x-lazuli-version"), version)], text).into_response();
            }
            PAGES.fetch_add(1, Ordering::SeqCst);
            // (a form posted without a script left its outcome: the page shows it, and its response clears it)
            let flash = lazuli_server::flash_of(req.headers().get(header::COOKIE).and_then(|c| c.to_str().ok()));
            let had_flash = flash.is_some();
            let (status, page, location) = tokio::task::spawn_blocking(move || handle.block_on(data::page(&path, flash))).await.expect("server: the render panicked");
            if let Some(to) = location { return Response::builder().status(status).header(header::LOCATION, to).body("".into()).unwrap() }
            let page = add(page);
            if had_flash { return (axum::http::StatusCode::from_u16(status).unwrap(), [(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::SET_COOKIE, lazuli_server::CLEAR_FLASH)], page).into_response() }
            (axum::http::StatusCode::from_u16(status).unwrap(), [(header::CONTENT_TYPE, "text/html; charset=utf-8")], page).into_response()
        }
    });
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.expect("server: cannot listen");
    println!("listening on http://{}", listener.local_addr().unwrap());
    use std::io::Write;
    std::io::stdout().flush().unwrap();
    axum::serve(listener, app).await.unwrap();
}
