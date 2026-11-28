//! The server: every server function (`lazuli_server::router()`), and the limonite-built client app with its page, so the
//! page's origin is the API's.
//!
//! `server [--port N] [--assets DIR] [--until-stdin-closes]`: port 3000 by default (0: any free port); the client's
//! files from DIR (by default this example's target/js, where `limonite build` writes them), with DIR/index.html as the
//! page if there is one; `--until-stdin-closes` exits when its standard input closes (a test or script that started
//! it stops it, even if it dies). Prints `listening on http://..` once it is.
use lazuli_server::axum::{self, extract::Request, http::{header, StatusCode}, response::{IntoResponse, Response}};
use std::path::PathBuf;
// the crate declaring the server functions must be linked into this binary for `router()` to find them (inventory);
// nothing here calls it otherwise
use serverfn as _;

const INDEX: &str = "<!doctype html><meta charset=utf-8><title>Lazuli server functions</title><body><div id=app></div><script type=module src=/serverfn.js></script>";

#[tokio::main]
async fn main() {
    let (mut port, mut assets, mut until_stdin) = (3000u16, PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/target/js")), false);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--port" => port = args.next().and_then(|p| p.parse().ok()).expect("--port N"),
            "--assets" => assets = args.next().expect("--assets DIR").into(),
            "--until-stdin-closes" => until_stdin = true,
            other => { eprintln!("server: unknown argument {other}"); std::process::exit(2) }
        }
    }
    if until_stdin {
        std::thread::spawn(|| { let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink()); std::process::exit(0) });
    }
    let app = lazuli_server::router().fallback(move |req: Request| { let assets = assets.clone(); async move { file(&assets, req.uri().path()) } });
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.expect("server: cannot listen");
    for f in lazuli_server::server_functions() { eprintln!("  {} {}", f.method(), f.path()) }
    println!("listening on http://{}", listener.local_addr().unwrap());
    use std::io::Write;
    std::io::stdout().flush().unwrap();
    axum::serve(listener, app).await.unwrap();
}

/// the page (`/`) or one of the client's files: a plain name in the assets folder, nothing else
fn file(assets: &std::path::Path, path: &str) -> Response {
    if path == "/" {
        let page = std::fs::read_to_string(assets.join("index.html")).unwrap_or_else(|_| INDEX.into());
        return ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], page).into_response();
    }
    let name = path.trim_start_matches('/');
    let plain = !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) && !name.starts_with('.');
    let kind = match name.rsplit('.').next() { Some("js") => "text/javascript", Some("css") => "text/css", Some("html") => "text/html; charset=utf-8", Some("json" | "map") => "application/json", _ => "" };
    match std::fs::read(assets.join(name)) {
        Ok(bytes) if plain && !kind.is_empty() => ([(header::CONTENT_TYPE, kind)], bytes).into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}
