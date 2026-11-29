//! (feature `server`) Forms posted without a script, as Solid answers them: a server function a browser's own form
//! posted to answers `303` back to the page it came from, the outcome in a one-shot flash cookie; the next render
//! reads it ([`flash_of`]: the router's submissions start with it, and the page's data carries it to the client), and
//! its response clears it ([`CLEAR_FLASH`]).
//!
//! The cookie is the submission as JSON (`url`: the function's path; `input`: the form's fields; `result`: the
//! value's JSON text, or `error`: its message), base64url-encoded, `HttpOnly`, `SameSite=Lax`, for a minute. It is
//! the user's own submission in their own browser, so it is not encrypted (Solid encrypts its own: router/PORTING.md,
//! ledger); an outcome too large for a cookie keeps its url and result but drops its input (`truncated`).
use crate::error::ServerFnError;
use crate::server::FormPost;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Serialize;

/// The flash cookie's name
pub const FLASH_COOKIE: &str = "lazuli-flash";
/// The `Set-Cookie` that clears it (a page's response, once it has read it)
pub const CLEAR_FLASH: &str = "lazuli-flash=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0";

/// the answer to a browser's form post: back to the page (or to where the function redirects), with the outcome
pub(crate) fn answer<T: Serialize>(form: FormPost, r: Result<T, ServerFnError>) -> Response {
    let back = form.referer.clone().unwrap_or_else(|| "/".into());
    let (result, error) = match r {
        Err(ServerFnError::Redirect { location, .. }) => return see_other(&location, None),
        Ok(v) => (serde_json::to_string(&v).ok(), None),
        Err(e) => (None, Some(e.to_string())),
    };
    let input: serde_json::Map<String, serde_json::Value> = form.fields.into_iter().map(|(k, v)| (k, serde_json::Value::String(v))).collect();
    let mut flash = serde_json::json!({ "url": form.path, "input": [input], "result": result, "error": error });
    let mut value = encode(flash.to_string().as_bytes());
    // (a cookie holds about 4 KB: an outcome too large keeps what happened and where, not the input)
    if value.len() > 3800 {
        flash["input"] = serde_json::json!([]);
        flash["truncated"] = serde_json::json!(true);
        if flash["result"].as_str().is_some_and(|r| r.len() > 2000) { flash["result"] = serde_json::Value::Null }
        value = encode(flash.to_string().as_bytes());
    }
    see_other(&back, Some(format!("{FLASH_COOKIE}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age=60")))
}

fn see_other(location: &str, cookie: Option<String>) -> Response {
    let mut r = StatusCode::SEE_OTHER.into_response();
    if let Ok(v) = HeaderValue::from_str(location) { r.headers_mut().insert(header::LOCATION, v); }
    if let Some(c) = cookie.and_then(|c| HeaderValue::from_str(&c).ok()) { r.headers_mut().insert(header::SET_COOKIE, c); }
    r
}

/// (a server rendering a page) the flash a form posted without a script left, from the request's `Cookie` header:
/// the submission's JSON, for `lazuli_router::app::set_request_flash`
pub fn flash_of(cookie_header: Option<&str>) -> Option<String> {
    let value = cookie_header?.split(';').map(str::trim).find_map(|c| c.strip_prefix(FLASH_COOKIE)?.strip_prefix('='))?;
    if value.is_empty() { return None }
    String::from_utf8(decode(value)?).ok()
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
/// base64url, unpadded
fn encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
        for i in 0..chunk.len() + 1 { out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char) }
    }
    out
}
fn decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut n, mut bits) = (0u32, 0);
    for c in text.bytes() {
        n = n << 6 | ALPHABET.iter().position(|&a| a == c)? as u32;
        bits += 6;
        if bits >= 8 { bits -= 8; out.push((n >> bits) as u8); n &= (1 << bits) - 1 }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64url_round_trips() {
        for s in ["", "a", "ab", "abc", "abcd", "{\"url\":\"/api/todos\",\"input\":[{\"title\":\"milk & <eggs>\"}]}"] {
            assert_eq!(super::decode(&super::encode(s.as_bytes())).unwrap(), s.as_bytes());
        }
        assert_eq!(super::encode(b"hello"), "aGVsbG8");
    }
    #[test]
    fn the_cookie_is_read_back() {
        let v = super::encode(b"{\"url\":\"/x\"}");
        assert_eq!(super::flash_of(Some(&format!("other=1; lazuli-flash={v}; more=2"))).as_deref(), Some("{\"url\":\"/x\"}"));
        assert_eq!(super::flash_of(Some("other=1")), None);
        assert_eq!(super::flash_of(None), None);
    }
}
