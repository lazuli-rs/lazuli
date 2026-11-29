//! (natively, with `server`) The handlers `router()` serves, on a free local port: arguments from the path, the
//! query and the JSON body; results and errors on the wire (Dioxus 0.8's form), read back by the same decoding the
//! client uses; a direct call on the server is the function itself.
#![cfg(all(not(limonite), feature = "server"))]
use lazuli_server::{delete, get, post, ServerFnError};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Item { pub id: u32, pub name: String, pub verbose: bool }
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Search { pub text: String, pub limit: Option<u32> }

#[get("/api/items/{id}?verbose")]
async fn item(id: u32, verbose: Option<bool>) -> Result<Item, ServerFnError> {
    if id == 0 { return Err(ServerFnError::status(404, "no item 0")) }
    Ok(Item { id, name: format!("item {id}"), verbose: verbose.unwrap_or(false) })
}
#[post("/api/items")]
async fn add(name: String, tags: Vec<String>) -> Result<Item, ServerFnError> { Ok(Item { id: 9, name: format!("{name} {}", tags.join(",")), verbose: false }) }
#[get("/api/search?{s}")]
async fn search(s: Search) -> Result<String, ServerFnError> { Ok(format!("{} {:?}", s.text, s.limit)) }
#[delete("/api/files/{*path}")]
async fn remove(path: String) -> Result<String, ServerFnError> { Ok(path) }
// a second method on a path another function has
#[post("/api/items/{id}")]
async fn touch(id: u32) -> Result<u32, ServerFnError> { Ok(id + 1) }
// what a response says besides its value: the keys to revalidate, a redirect
#[post("/api/guarded")]
async fn guarded(ok: bool) -> Result<u32, ServerFnError> {
    lazuli_server::revalidate(["items", "search"]);
    if !ok { return Err(lazuli_server::redirect("/login")) }
    Ok(1)
}

fn serve() -> String {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap().block_on(async move {
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            tx.send(l.local_addr().unwrap()).unwrap();
            lazuli_server::axum::serve(l, lazuli_server::router()).await.unwrap();
        })
    });
    format!("http://{}", rx.recv().unwrap())
}

/// (status, body) of a raw request, through port's fetch
async fn raw(base: &str, method: &str, path: &str, body: Option<&str>) -> (u16, String) {
    let mut r = port::Request::new(&format!("{base}{path}")).method(method);
    if let Some(b) = body { r = r.header("content-type", "application/json").body(b) }
    let res = port::fetch(&r).await.unwrap();
    (res.status, res.body)
}

#[test]
fn registered() {
    let got: Vec<_> = lazuli_server::server_functions().iter().map(|f| format!("{} {}", f.method(), f.path())).collect();
    assert_eq!(got, ["DELETE /api/files/{*path}", "POST /api/guarded", "POST /api/items", "GET /api/items/{id}", "POST /api/items/{id}", "GET /api/search"]);
}

#[test]
fn direct_call_on_the_server() {
    let v = tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(item(3, Some(true)));
    assert_eq!(v, Ok(Item { id: 3, name: "item 3".into(), verbose: true }));
}

#[test]
fn over_http() {
    let base = serve();
    port::test_async(async move {
        let (s, b) = raw(&base, "GET", "/api/items/7?verbose=true", None).await;
        assert_eq!((s, b.as_str()), (200, r#"{"id":7,"name":"item 7","verbose":true}"#));
        let (s, b) = raw(&base, "GET", "/api/items/0", None).await;
        assert_eq!((s, b.as_str()), (404, r#"{"message":"error running server function: no item 0","code":404,"data":{"ServerError":{"message":"no item 0","code":404}}}"#));
    });
}

#[test]
fn arguments_and_errors() {
    let base = serve();
    lazuli_server::set_base_url(&base);
    port::test_async(async move {
        use lazuli_server::__private::call;
        assert_eq!(call::<Item>("GET", "/api/items/0".into(), None, None).await, Err(ServerFnError::status(404, "no item 0")));
        assert_eq!(call::<Item>("POST", "/api/items".into(), None, Some(r#"{"name":"n","tags":["a","b"]}"#.into())).await.unwrap().name, "n a,b");
        assert_eq!(call::<String>("GET", "/api/search".into(), Some("text=milk+%26+eggs&limit=5".into()), None).await.unwrap(), "milk & eggs Some(5)");
        assert_eq!(call::<String>("DELETE", "/api/files/a/b%20c.txt".into(), None, Some("{}".into())).await.unwrap(), "a/b c.txt");
        assert_eq!(call::<u32>("POST", "/api/items/4".into(), None, Some("{}".into())).await.unwrap(), 5);
        // arguments the handler cannot decode: an `Args` error with the rejection's status
        let (s, b) = raw(&base, "GET", "/api/items/abc", None).await;
        assert_eq!(s, 400);
        assert!(matches!(call::<Item>("GET", "/api/items/abc".into(), None, None).await, Err(ServerFnError::Args(_))), "{b}");
        assert!(matches!(call::<Item>("POST", "/api/items".into(), None, Some(r#"{"name":1}"#.into())).await, Err(ServerFnError::Args(_))));
        assert!(matches!(call::<String>("GET", "/api/search".into(), Some("limit=x".into()), None).await, Err(ServerFnError::Args(_))));
        // no such route: axum's plain 404, read as a status error
        assert_eq!(call::<String>("GET", "/api/nothing".into(), None, None).await, Err(ServerFnError::ServerError { message: "HTTP 404: ".into(), code: 404, details: None }));
    });
}

#[test]
fn redirects_and_revalidation_on_the_wire() {
    let base = serve();
    port::test_async(async move {
        let post = |body: &'static str| port::Request::new(&format!("{base}/api/guarded")).method("POST").header("content-type", "application/json").body(body);
        // a value, and the keys its response says to revalidate
        let r = port::fetch(&post(r#"{"ok":true}"#)).await.unwrap();
        assert_eq!((r.status, r.body.as_str()), (200, "1"));
        assert_eq!(r.headers.get("x-revalidate"), Some("items,search"));
        assert_eq!(r.headers.get("x-server-function-redirect"), None);
        // a redirect, masked to 200 for the client's transport, with what it revalidates
        let r = port::fetch(&post(r#"{"ok":false}"#)).await.unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(r.headers.get("x-server-function-redirect"), Some("302 /login"));
        assert_eq!(r.headers.get("x-revalidate"), Some("items,search"));
    });
    // called on the server itself (a page's render): the redirect is the function's error
    let v = tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(guarded(false));
    assert_eq!(v, Err(ServerFnError::Redirect { status: 302, location: "/login".into() }));
}
