//! Serves every page rendered here, and the client's files from DIR (lazuli-cli: target/lazuli/public).
//! `server [--port N] [--assets DIR] [--script URL]`: port 0 is any free port; `--script` adds a module script to every
//! page's head (a check's). A request with `x-lazuli-shell: 1` gets the page without content (the installed app's
//! service worker asks for it), and `x-lazuli-data` only the page's data (none here) and its status. `GET /__renders`: how many pages it has rendered (a check's). Prints
//! `listening on http://..`; exits when its standard input closes.
use axum::{extract::Request, http::header, response::{IntoResponse, Response}};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

static RENDERS: AtomicUsize = AtomicUsize::new(0);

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
    let app = axum::Router::new().fallback(move |req: Request| {
        let (assets, script) = (assets.clone(), script.clone());
        async move {
            let path = req.uri().path().to_string();
            if path == "/__renders" { return RENDERS.load(Ordering::SeqCst).to_string().into_response() }
            // a path with a file extension is a file (or nothing: /favicon.ico is not a page), anything else a page
            let ext = path.rsplit('/').next().and_then(|n| n.rsplit_once('.')).map(|x| x.1);
            if let Some(ext) = ext {
                let ty = match ext { "js" => "text/javascript", "json" => "application/json", "wasm" => "application/wasm", "css" => "text/css", _ => "application/octet-stream" };
                let name = path.trim_start_matches('/');
                if name.contains('/') || name.starts_with('.') { return Response::builder().status(404).body("not found".into()).unwrap() }
                return match std::fs::read(assets.join(name)) { Ok(b) => ([(header::CONTENT_TYPE, ty)], b).into_response(), Err(_) => Response::builder().status(404).body("not found".into()).unwrap() };
            }
            if req.headers().get("x-lazuli-data").is_some() {
                let (status, text) = install::page_data(&path);
                return (axum::http::StatusCode::from_u16(status).unwrap(), [(header::CONTENT_TYPE, "text/plain; charset=utf-8")], text).into_response();
            }
            let empty = req.headers().get("x-lazuli-shell").is_some();
            if !empty { RENDERS.fetch_add(1, Ordering::SeqCst); }
            let (status, page) = install::page(&path, empty);
            let page = match script { Some(s) => page.replace("</head>", &format!("<script type=module src={s}></script></head>")), None => page };
            (axum::http::StatusCode::from_u16(status).unwrap(), [(header::CONTENT_TYPE, "text/html; charset=utf-8")], page).into_response()
        }
    });
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.expect("server: cannot listen");
    println!("listening on http://{}", listener.local_addr().unwrap());
    use std::io::Write;
    std::io::stdout().flush().unwrap();
    axum::serve(listener, app).await.unwrap();
}
