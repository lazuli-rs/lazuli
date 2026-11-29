//! The client side of a server function: the route's URL, the arguments as a query string and a JSON body, the
//! request through port's `fetch` (JS's on the web, ureq natively), and the response decoded as Dioxus 0.8 does.
use crate::error::{ErrorDetails, ErrorPayload, RequestError, ServerFnError};
use serde::{de::DeserializeOwned, Serialize};
use std::sync::RwLock;
// the JSON text is serde_json's on both targets; on the web without serde_json's text machinery (json.rs)
#[cfg(limonite)]
use crate::json::{from_str, to_string};
#[cfg(not(limonite))]
use serde_json::{from_str, to_string};

static BASE_URL: RwLock<Option<String>> = RwLock::new(None);

/// Where the server is (`"http://127.0.0.1:3000"`): requests go to this followed by the route's path. On the web the
/// default is the page's origin (the path alone, which `fetch` resolves against the page); natively there is no
/// default but the `LAZULI_SERVER_URL` environment variable.
pub fn set_base_url(url: &str) { *BASE_URL.write().unwrap() = Some(url.trim_end_matches('/').to_string()) }

/// The base URL in use (`""` on the web by default: the page's origin)
pub fn base_url() -> Result<String, ServerFnError> {
    if let Some(u) = BASE_URL.read().unwrap().clone() { return Ok(u) }
    #[cfg(limonite)]
    { Ok(String::new()) }
    #[cfg(not(limonite))]
    match std::env::var("LAZULI_SERVER_URL") {
        Ok(u) => Ok(u.trim_end_matches('/').to_string()),
        Err(_) => Err(ServerFnError::Request(RequestError::Builder(
            "no server URL: natively, call lazuli_server::set_base_url(\"http://host:port\") or set LAZULI_SERVER_URL".into(),
        ))),
    }
}

/// Makes the request and decodes the answer: a 2xx body is the function's value (an empty one is `null`); any other
/// status carries an `ErrorPayload` whose `data` is the `ServerFnError` (else its message and status, or the body
/// as text when it is not JSON)
pub async fn call<T: DeserializeOwned>(method: &str, path: String, query: Option<String>, body: Option<String>) -> Result<T, ServerFnError> {
    let (status, body) = request(method, path, query, body).await?;
    decode(status, &body)
}

port::thread_local! {
    /// the keys the last response said to revalidate (`X-Revalidate`), for the query or action that called it
    static REVALIDATE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}
/// (a query or an action, just after its server function returned) the keys its response said to revalidate. The
/// response's metadata is read as the call returns, and taken here in the same step: nothing else runs in between.
pub fn take_revalidate() -> Option<String> { REVALIDATE.with(|r| r.borrow_mut().take()) }

/// (not generic: once for every function) the request, and the response's status and body. A masked redirect
/// (`X-Server-Function-Redirect: <status> <location>`) is the function's `Err(Redirect)`; its `X-Revalidate` keys
/// are kept for [`take_revalidate`].
async fn request(method: &str, path: String, query: Option<String>, body: Option<String>) -> Result<(u16, String), ServerFnError> {
    let (status, body, headers) = fetch(method, path, query, body).await?;
    REVALIDATE.with(|r| *r.borrow_mut() = headers.get("x-revalidate").map(str::to_string));
    if let Some((code, location)) = headers.get("x-server-function-redirect").and_then(|h| h.split_once(' ')) {
        return Err(ServerFnError::Redirect { status: code.parse().unwrap_or(302), location: location.to_string() });
    }
    Ok((status, body))
}
async fn fetch(method: &str, path: String, query: Option<String>, body: Option<String>) -> Result<(u16, String, port::Headers), ServerFnError> {
    let mut url = base_url()?;
    url.push_str(&path);
    if let Some(q) = query.filter(|q| !q.is_empty()) { url.push('?'); url.push_str(&q) }
    let mut req = port::Request::new(&url).method(method).header("accept", "application/json");
    if let Some(b) = body { req = req.header("content-type", "application/json").body(b) }
    match port::fetch(&req).await {
        Ok(r) => Ok((r.status, r.body, r.headers)),
        Err(e) => Err(ServerFnError::Request(RequestError::Request(e.js_message().unwrap_or_else(|| format!("{e:?}"))))),
    }
}

/// (the response's status and body) as the function's result
pub fn decode<T: DeserializeOwned>(status: u16, body: &str) -> Result<T, ServerFnError> {
    if !(200..300).contains(&status) { return Err(decode_error(status, body)) }
    from_json(if body.is_empty() { "null" } else { body })
}
/// (not generic) an error response as the `ServerFnError` it carries: its `data`, else its message and status
/// with `data` as the details, else (not an `ErrorPayload`) the status and the body as text
#[inline(never)]
fn decode_error(status: u16, body: &str) -> ServerFnError {
    if let Ok(p) = from_str::<ErrorPayload<ErrorDetails>>(body) {
        if let Some(e) = p.data.as_ref().and_then(|d| from_str::<ServerFnError>(d.json()).ok()) { return e }
        return ServerFnError::ServerError { message: p.message, code: p.code, details: p.data }
    }
    ServerFnError::ServerError { message: format!("HTTP {status}: {body}"), code: status, details: None }
}

/// `value` as JSON (the web's codec or serde_json, the same text)
pub(crate) fn to_json<T: ?Sized + Serialize>(value: &T) -> Result<String, ServerFnError> {
    to_string(value).map_err(|e| ServerFnError::Serialization(e.to_string()))
}
/// JSON as a `T`
pub(crate) fn from_json<T: DeserializeOwned>(text: &str) -> Result<T, ServerFnError> {
    from_str::<T>(text).map_err(|e| ServerFnError::Deserialization(e.to_string()))
}

/// the query parameters as `a=1&b=x` (`None` fields left out)
pub fn query_string<Q: Serialize>(q: &Q) -> Result<String, ServerFnError> {
    serde_urlencoded::to_string(q).map_err(|e| ServerFnError::Serialization(e.to_string()))
}
/// the body arguments as a JSON object
pub fn json_body<B: Serialize>(b: &B) -> Result<String, ServerFnError> { to_json(b) }

/// a path parameter (its `Display` text), percent-encoded as one segment
pub fn push_segment(out: &mut String, v: &impl std::fmt::Display) { encode(out, &v.to_string(), false) }
/// a wildcard path parameter: its `/`s stay
pub fn push_wildcard(out: &mut String, v: &impl std::fmt::Display) { encode(out, &v.to_string(), true) }
fn encode(out: &mut String, s: &str, keep_slash: bool) {
    const H: &[u8; 16] = b"0123456789ABCDEF";
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) || (keep_slash && b == b'/') { out.push(b as char) }
        else { out.push('%'); out.push(H[(b >> 4) as usize] as char); out.push(H[(b & 15) as usize] as char) }
    }
}
