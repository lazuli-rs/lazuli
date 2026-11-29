//! Data a view loads (lazuli-server's `resource`), kept here as JSON text by key, so a server's render and the
//! client that hydrates it see the same:
//!
//! * a render that needs data not loaded yet starts loading it: on a server, as a load the render waits for
//!   ([`crate::render_to_string_async`]: render, wait for what it started, render again with it), on the client in
//!   the background;
//! * the server's page carries what it loaded (`<script type="text/plain" id="lazuli-data">`), and the client puts it
//!   here before hydrating, so its first render has it too (no second fetch, no mismatch).
use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;

type Load = Pin<Box<dyn Future<Output = Result<String, String>>>>;

port::thread_local! {
    static CACHE: RefCell<Vec<(String, Result<String, String>)>> = const { RefCell::new(Vec::new()) };
    /// (a server's render) loads it started, to wait for
    static PENDING: RefCell<Vec<(String, Load)>> = const { RefCell::new(Vec::new()) };
    /// (a server's render) the keys it read, for the page
    static USED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// What is loaded for `key`: its JSON text, or the error it failed with (`None`: not loaded)
pub fn cached(key: &str) -> Option<Result<String, String>> {
    if crate::view::rendering_for_server() { USED.with(|u| { let mut u = u.borrow_mut(); if !u.iter().any(|k| k == key) { u.push(key.to_string()) } }) }
    CACHE.with(|c| c.borrow().iter().find(|e| e.0 == key).map(|e| e.1.clone()))
}
/// (the client) What is loaded for `key`, taken: a cache that adopts it (the router's query cache, hydrating) holds
/// it from then on, and a later load of the key is a new fetch
pub fn take(key: &str) -> Option<Result<String, String>> {
    CACHE.with(|c| { let mut c = c.borrow_mut(); let i = c.iter().position(|e| e.0 == key)?; Some(c.remove(i).1) })
}
/// Keeps what was loaded for `key`
pub fn put(key: &str, v: Result<String, String>) {
    CACHE.with(|c| { let mut c = c.borrow_mut(); match c.iter_mut().find(|e| e.0 == key) { Some(e) => e.1 = v, None => c.push((key.to_string(), v)) } })
}
/// Whether this render is a server's (its loads are waited for: [`wait_for`]), not the client's
pub fn for_server() -> bool { crate::view::rendering_for_server() }
/// (a server's render) a load to wait for before rendering again
pub fn wait_for(key: &str, load: impl Future<Output = Result<String, String>> + 'static) {
    PENDING.with(|p| { let mut p = p.borrow_mut(); if !p.iter().any(|e| e.0 == key) { p.push((key.to_string(), Box::pin(load))) } })
}
#[cfg_attr(not(all(not(limonite), feature = "ssr")), allow(dead_code))]
pub(crate) fn take_pending() -> Vec<(String, Load)> { PENDING.with(|p| p.borrow_mut().drain(..).collect()) }
/// (a server) a new page: nothing loaded, nothing used
#[cfg_attr(not(all(not(limonite), feature = "ssr")), allow(dead_code))]
pub(crate) fn reset() { CACHE.with(|c| c.borrow_mut().clear()); PENDING.with(|p| p.borrow_mut().clear()); USED.with(|u| u.borrow_mut().clear()) }

/// (a server) what the page's render read, for its client: a line per key, `key\tok\tjson` or `key\terr\tmessage`
/// (no `<` in it: a script's text ends at `</script`)
#[cfg_attr(not(all(not(limonite), feature = "ssr")), allow(dead_code))]
pub(crate) fn page_text() -> String {
    let used: Vec<String> = USED.with(|u| u.borrow().clone());
    let mut out = String::new();
    for k in used {
        let Some(v) = CACHE.with(|c| c.borrow().iter().find(|e| e.0 == k).map(|e| e.1.clone())) else { continue };
        let clean = |s: &str| s.replace('<', "\\u003c").replace(['\n', '\t'], " ");
        let (tag, body) = match v { Ok(j) => ("ok", j), Err(e) => ("err", e) };
        out += &[clean(&k).as_str(), tag, &clean(&body)].join("\t");
        out.push('\n');
    }
    out
}
/// (the client, mount) what the page carries, into the cache (the app's root found here, not passed: this module is
/// in the program only when something else of it is used, `js:weak`)
#[cfg(limonite)]
pub(crate) fn seed_from_page() {
    if let Some(root) = lazuli_web::element("#app").or_else(|| lazuli_web::element("body")) { seed(&lazuli_web::take_data(&root)) }
}
/// (the client) what a server's page carried (or an installed app's service worker put in it), into the cache
#[cfg_attr(not(limonite), allow(dead_code))]
pub(crate) fn seed(text: &str) {
    for line in text.lines() {
        let mut p = line.splitn(3, '\t');
        let (Some(k), Some(tag), Some(body)) = (p.next(), p.next(), p.next()) else { continue };
        // (the server wrote `<` as \u003c inside JSON strings, where it reads back the same)
        put(k, if tag == "ok" { Ok(body.to_string()) } else { Err(body.to_string()) });
    }
}
