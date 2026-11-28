//! (natively, without `server`) What the macro's client sends and how it reads answers: functions declared with
//! `#[get]`/`#[post]`/`#[put]`/`#[delete]` call a small HTTP server in this process, which answers with the request
//! it saw (method, path with query, content type, body) or with a scripted error.
#![cfg(all(not(limonite), not(feature = "server")))]
use lazuli_server::{delete, get, post, put, ServerFnError};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Search { pub text: String, pub limit: Option<u32> }

// each returns what the server saw: "METHOD /path?query content-type body"
#[get("/api/todos/{id}?verbose&page=p")]
async fn todo(id: String, verbose: Option<bool>, p: u32) -> Result<String, ServerFnError> { unreachable!() }
#[get("/api/search?{s}")]
async fn search(s: Search) -> Result<String, ServerFnError> { unreachable!() }
#[post("/api/todos")]
async fn add(title: String, tags: Vec<String>) -> Result<String, ServerFnError> { unreachable!() }
#[put("/api/todos/{id}")]
async fn rename(id: u32, title: String) -> Result<String, ServerFnError> { unreachable!() }
#[delete("/api/files/{*path}")]
async fn remove(path: String) -> Result<String, ServerFnError> { unreachable!() }
#[post("/api/fail")]
async fn fail() -> Result<String, ServerFnError> { unreachable!() }
#[get("/api/text-error")]
async fn text_error() -> Result<String, ServerFnError> { unreachable!() }
#[get("/api/not-json")]
async fn not_json() -> Result<u32, ServerFnError> { unreachable!() }

fn server() -> String {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    std::thread::spawn(move || for s in l.incoming() {
        let Ok(mut s) = s else { continue };
        std::thread::spawn(move || {
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            let mut p = line.split_whitespace();
            let (method, target) = (p.next().unwrap().to_string(), p.next().unwrap().to_string());
            let (mut len, mut ctype) = (0usize, String::new());
            loop {
                let mut h = String::new();
                r.read_line(&mut h).unwrap();
                if h.trim().is_empty() { break }
                let (k, v) = h.split_once(':').unwrap();
                match k.to_ascii_lowercase().as_str() { "content-length" => len = v.trim().parse().unwrap(), "content-type" => ctype = v.trim().into(), _ => {} }
            }
            let mut body = vec![0; len];
            r.read_exact(&mut body).unwrap();
            let seen = format!("{method} {target} {ctype} {}", String::from_utf8(body).unwrap());
            let (status, out) = match target.as_str() {
                "/api/fail" => ("418 I'm a teapot", r#"{"message":"teapot","code":418,"data":{"ServerError":{"message":"short and stout","code":418}}}"#.to_string()),
                "/api/text-error" => ("500 Internal Server Error", "it broke".to_string()),
                "/api/not-json" => ("200 OK", "\"seven\"".to_string()),
                _ => ("200 OK", serde_json::to_string(&seen).unwrap()),
            };
            let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len());
        });
    });
    format!("http://{addr}")
}

#[test]
fn requests_and_answers() {
    // natively there is no page to be relative to: a call before a base URL is set says so
    port::test_async(async { assert!(matches!(todo("1".into(), None, 1).await, Err(ServerFnError::Request(_)))) });
    lazuli_server::set_base_url(&(server() + "/"));
    port::test_async(async {
        assert_eq!(todo("a b/7".into(), Some(true), 2).await.unwrap(), "GET /api/todos/a%20b%2F7?verbose=true&page=2  ", "path segment encoded; `page=p` renames");
        assert_eq!(todo("7".into(), None, 1).await.unwrap(), "GET /api/todos/7?page=1  ", "a None query parameter is left out");
        assert_eq!(search(Search { text: "milk & eggs".into(), limit: Some(5) }).await.unwrap(), "GET /api/search?text=milk+%26+eggs&limit=5  ");
        assert_eq!(add("Buy milk".into(), vec!["home".into()]).await.unwrap(), r#"POST /api/todos application/json {"title":"Buy milk","tags":["home"]}"#);
        assert_eq!(rename(3, "x".into()).await.unwrap(), r#"PUT /api/todos/3 application/json {"title":"x"}"#);
        assert_eq!(remove("a/b c.txt".into()).await.unwrap(), "DELETE /api/files/a/b%20c.txt application/json {}");
        assert_eq!(fail().await, Err(ServerFnError::ServerError { message: "short and stout".into(), code: 418, details: None }), "the payload's ServerFnError");
        assert_eq!(text_error().await, Err(ServerFnError::ServerError { message: "HTTP 500: it broke".into(), code: 500, details: None }));
        assert!(matches!(not_json().await, Err(ServerFnError::Deserialization(_))));
    });
    // a server that is not there
    lazuli_server::set_base_url("http://127.0.0.1:1");
    port::test_async(async { assert!(matches!(fail().await, Err(ServerFnError::Request(_)))) });
}
