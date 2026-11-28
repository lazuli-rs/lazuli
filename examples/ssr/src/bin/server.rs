//! Serves every page rendered here, and the client's files (from target/js, where `limonite build` writes them).
//! `server [--port N] [--assets DIR] [--script URL]`: port 0 is any free port; `--assets` serves the client's files
//! from DIR instead; `--script` adds a module script to every page's head (a check's: it runs before the app's). Prints `listening on http://..`;
//! exits when its standard input closes.
use axum::{extract::Request, http::header, response::{IntoResponse, Response}};
use std::path::PathBuf;

#[tokio::main]
async fn main() {
    let (mut port, mut assets, mut script) = (3000u16, PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/target/js")), None);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--port" => port = args.next().and_then(|p| p.parse().ok()).expect("--port N"),
            "--assets" => assets = args.next().expect("--assets DIR").into(),
            "--script" => script = Some(args.next().expect("--script URL")),
            _ => panic!("server: unknown argument {a}"),
        }
    }
    // stop when whoever started this stops (a test, a script)
    std::thread::spawn(|| { let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink()); std::process::exit(0) });
    let app = axum::Router::new().fallback(move |req: Request| {
        let (assets, script) = (assets.clone(), script.clone());
        async move {
            let path = req.uri().path().to_string();
            if path.ends_with(".js") || path.ends_with(".js.map") {
                let f = assets.join(path.trim_start_matches('/'));
                return match std::fs::read(&f) { Ok(b) => ([(header::CONTENT_TYPE, "text/javascript")], b).into_response(), Err(_) => Response::builder().status(404).body("not found".into()).unwrap() };
            }
            // a page: rendered here (lazuli's thread-locals: the render is synchronous, with no await inside)
            ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], {
                let page = ssr::page(&path);
                match script { Some(s) => page.replace("</head>", &format!("<script type=module src={s}></script></head>")), None => page }
            }).into_response()
        }
    });
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.expect("server: cannot listen");
    println!("listening on http://{}", listener.local_addr().unwrap());
    use std::io::Write;
    std::io::stdout().flush().unwrap();
    axum::serve(listener, app).await.unwrap();
}
