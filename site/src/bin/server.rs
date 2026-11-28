//! Renders the site's pages and serves its files. `server [--port N] [--assets DIR]`: port 0 is any free port;
//! `--assets` is where the client's files are (`lazuli serve` passes target/lazuli/public). Prints
//! `listening on http://..`; exits when its standard input closes.
use axum::{extract::Request, http::{header, StatusCode}, response::IntoResponse};
use std::path::PathBuf;

#[tokio::main]
async fn main() {
    let (mut port, mut assets) = (3000u16, PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/target/lazuli/public")));
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--port" => port = args.next().and_then(|p| p.parse().ok()).expect("--port N"),
            "--assets" => assets = args.next().expect("--assets DIR").into(),
            _ => panic!("server: unknown argument {a}"),
        }
    }
    // stop when whoever started this stops (lazuli)
    std::thread::spawn(|| { let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink()); std::process::exit(0) });
    let app = axum::Router::new().fallback(move |req: Request| {
        let assets = assets.clone();
        async move {
            let path = req.uri().path().to_string();
            // a file of the client's (a path with an extension), else a page
            if path.rsplit('/').next().is_some_and(|last| last.contains('.')) {
                let f = assets.join(path.trim_start_matches('/'));
                let ty = match f.extension().and_then(|x| x.to_str()) { Some("js") => "text/javascript", Some("css") => "text/css", Some("map" | "json") => "application/json", Some("wasm") => "application/wasm", _ => "application/octet-stream" };
                return match std::fs::read(&f) { Ok(b) => ([(header::CONTENT_TYPE, ty)], b).into_response(), Err(_) => (StatusCode::NOT_FOUND, "not found").into_response() };
            }
            // (lazuli's thread-locals: the render is synchronous, with no await inside)
            let (status, html) = site::page(&path);
            (StatusCode::from_u16(status).unwrap_or(StatusCode::OK), [(header::CONTENT_TYPE, "text/html; charset=utf-8")], html).into_response()
        }
    });
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.expect("server: cannot listen");
    println!("listening on http://{}", listener.local_addr().unwrap());
    use std::io::Write;
    std::io::stdout().flush().unwrap();
    axum::serve(listener, app).await.unwrap();
}
