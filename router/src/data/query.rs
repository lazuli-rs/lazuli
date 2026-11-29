//! Port of `src/data/query.ts` (Solid Router 2.0.1): `query`, the cache it reads through, `revalidate`, and the keys
//! (`hashKey`, `matchKey`, `readRevalidateKeys`).
//!
//! A cached function is called with JS's arguments as `Value`s and returns what the TS's returns: a promise
//! (`Flight::Promise` in the `Value`, as lazuli-signals carries a computation's) or the function's own value. What
//! `@solidjs/web` gives it per target is behind [`Hydration`]: the hydration registry a read adopts from
//! (`takeHydrationValue`), the writer a server's read serializes into (`getHydrationWriter`), and `isHydrating`.
//!
//! Not yet (phase 3's later steps): the responses a query may return (`Response`, `respond()`'s envelope, redirects,
//! `X-Revalidate`, cookies: `handleResponse`'s, with `applyServerResponse` and the single-flight consumer), and a
//! server's data-only requests (`dataOnly`). Server functions are Lazuli's (lazuli-server), not `@solidjs/web`'s, so
//! the TS's `GET` declaration is not made here (router/PORTING.md, ledger).
use crate::routing::{getInPreloadFn, getIntent, useRouter};
use crate::types::Intent;
use crate::utils::isServer;
use lazuli::signals::core::core::untrack;
use lazuli::signals::core::owner::{getObserver, getOwner};
use lazuli::signals::core::r#async::{isThenable, Flight};
use lazuli::signals::core::types::{disposable, NodeOptions, WriteArg};
use lazuli::signals::core::R;
use lazuli::signals::signals::{createSignal, onCleanup, Signal};
use port::{Func, Key, Map, Next, Obj, Object, Promise, PropertyKey, Slot, Thrown, TypeError, Value};
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

const PRELOAD_TIMEOUT: f64 = 5000.0;
const CACHE_TIMEOUT: f64 = 180000.0;

/// `CacheEntry`: `[stamp, promise, value, intent, version signal & count]`. A stamp of 0 is a forced miss; a negative
/// one marks a rejection (never fresh, still truthy).
pub struct Entry {
    /// `[0]`: when its fetch started
    pub stamp: Cell<f64>,
    /// `[1]`: what the fetch returned (a promise, or the function's value)
    pub res: Slot<Value>,
    /// `[2]`: what it settled to (`undefined` until then)
    pub value: Slot<Value>,
    /// `[3]`
    pub intent: Cell<Option<Intent>>,
    /// `[4]`: its version, which readers track (a revalidation notifies them)
    pub version: Signal,
    /// `[4].count`: the readers tracking it
    pub count: Cell<i32>,
}
#[cfg(not(limonite))]
impl port::Trace for Entry {
    fn trace(&self, t: &mut gcmodule::Tracer) { self.res.get().trace(t); self.value.get().trace(t); self.version.trace(t) }
    fn is_type_tracked() -> bool { true }
}
impl port::WeakKeyed for Entry {}
pub type CacheEntry = Obj<Entry>;

port::thread_local! {
    /// the client's cache (the forward/back cache)
    static cacheMap: Map<String, CacheEntry> = Map::new();
    /// (a server) the request's cache: `event.router.cache`
    static requestCache: RefCell<Option<Map<String, CacheEntry>>> = const { RefCell::new(None) };
    /// when this client booted: the age of what the hydration registry holds (the server computed it for this page)
    static bootTime: OnceCell<f64> = const { OnceCell::new() };
    /// the sweep of old entries, set once
    static sweepSet: Cell<bool> = const { Cell::new(false) };
    static revalidateHooks: RefCell<Vec<RevalidateHook>> = const { RefCell::new(Vec::new()) };
    static flightHooks: RefCell<Vec<FlightHook>> = const { RefCell::new(Vec::new()) };
    static hydration: RefCell<Option<Hydration>> = const { RefCell::new(None) };
}
fn bootTimeOf() -> f64 { bootTime.with(|b| *b.get_or_init(port::Date::now)) }

/// What the hydration registry holds for a key (`takeHydrationValue`'s entry)
pub enum HydrationValue { Pending(Value), Resolved(Value), Rejected(Thrown) }

/// `@solidjs/web`'s hydration, per target: Lazuli's page data in an app (lazuli-server's typed queries), Solid's own
/// on the JS edge. `name` is the query's, for a target that decodes by it.
#[derive(Clone)]
pub struct Hydration {
    /// `isHydrating()`
    pub isHydrating: Rc<dyn Fn() -> bool>,
    /// `takeHydrationValue(key)`: the registry's entry, taken (one-shot)
    pub take: Rc<dyn Fn(&str, &str) -> Option<HydrationValue>>,
    /// `serializeForHydration(key, res)`: a server's read ships its entry (the writer decides whether it writes:
    /// an async writer, a hydratable zone, a request not `serverOnly`; the first write per key wins)
    pub write: Rc<dyn Fn(&str, &str, &Value)>,
}
/// Installs the target's hydration
pub fn setHydration(h: Option<Hydration>) { hydration.with(|s| *s.borrow_mut() = h) }
fn hydrationOf() -> Option<Hydration> { hydration.with(|s| s.borrow().clone()) }
fn isHydrating() -> bool { hydrationOf().map(|h| (h.isHydrating)()).unwrap_or_else(lazuli::view::isHydrating) }

/// Every hydratable read ships its entry
fn serializeForHydration(name: &str, key: &str, res: &Value) {
    if let Some(h) = hydrationOf() { (h.write)(name, key, res) }
}

/// (a server) a request begins: its own cache (the TS keeps it on the request event); `false` ends it
pub fn setRequestCache(on: bool) { requestCache.with(|c| *c.borrow_mut() = on.then(Map::new)) }

fn getCache() -> R<Map<String, CacheEntry>> {
    if !isServer() {
        // cleanup forward/back cache (the TS's module-level `setInterval`, set by the first read; unref'd, so a
        // native loop isn't kept alive by it)
        if !sweepSet.with(|s| s.replace(true)) {
            port::set_interval(|| {
                let now = port::Date::now();
                let mut old = vec![];
                cacheMap.with(|m| m.for_each(|k, v| if v.count.get() == 0 && now - v.stamp.get() > CACHE_TIMEOUT { old.push(k) }));
                cacheMap.with(|m| for k in &old { m.delete(k); });
            }, 300000.0).unref();
        }
        return Ok(cacheMap.with(Clone::clone));
    }
    requestCache.with(|c| c.borrow().clone()).ok_or_else(|| Thrown::new(lazuli::signals::core::error::JsError("Cannot find cache context".into())))
}

/// A keyed store taking part in the data protocols (live query channels): revalidated with the cache
pub type RevalidateHook = Rc<dyn Fn(Option<&[String]>, bool)>;
pub fn registerRevalidateHook(hook: RevalidateHook) { revalidateHooks.with(|h| h.borrow_mut().push(hook)) }
/// A keyed store fed a single-flight payload
pub type FlightHook = Rc<dyn Fn(&Object)>;
pub fn registerFlightDataHook(hook: FlightHook) { flightHooks.with(|h| h.borrow_mut().push(hook)) }
/// Fans a single-flight payload out to registered keyed stores (the query cache itself is seeded by the caller via
/// `query.set`)
pub fn deliverFlightData(data: &Object) {
    let hooks: Vec<FlightHook> = flightHooks.with(|h| h.borrow().clone());
    for hook in hooks { hook(data) }
}

/// `revalidate(key?, force = true)`: the given cache entries (all: `None`) refetch for the readers tracking them
pub fn revalidate(key: Option<&[String]>, force: bool) -> R<()> {
    let now = port::Date::now();
    cacheKeyOp(key, |entry| {
        if force { entry.stamp.set(0.0) } // force cache miss
        // retrigger live signals. The version is the entry's fetch stamp, and a signal write of an equal value is a
        // no-op: a sweep must notify unconditionally.
        (entry.version.1)(WriteArg::Update(Func::from_rc(Rc::new(move |v: Value| {
            Ok(Value::with_eq(if v.is::<f64>() && v.get::<f64>() == now { now + 1.0 } else { now }))
        }))))?;
        Ok(())
    })?;
    let hooks: Vec<RevalidateHook> = revalidateHooks.with(|h| h.borrow().clone());
    for hook in hooks { hook(key, force) }
    Ok(())
}

/// `cacheKeyOp(key, fn)`: `fn` for each of the client cache's entries that `key` names (all: `None`)
pub fn cacheKeyOp(key: Option<&[String]>, mut f: impl FnMut(&CacheEntry) -> R<()>) -> R<()> {
    let mut hit = vec![];
    cacheMap.with(|m| m.for_each(|k, v| if key.is_none_or(|ks| matchKey(&k, ks)) { hit.push(v) }));
    for e in &hit { f(e)? }
    Ok(())
}

/// The function a query caches: JS's arguments in, a promise or a value out
pub type QueryFn = Func<dyn Fn(&[Value]) -> R<Value>>;

/// `CachedFunction`: call it as the query (`call`), `key` its name, `keyFor(..args)` an entry's key
#[derive(Clone)]
pub struct CachedFunction { pub key: String, f: QueryFn }
#[cfg(not(limonite))]
impl port::Trace for CachedFunction {
    fn trace(&self, t: &mut gcmodule::Tracer) { self.f.trace(t) }
    fn is_type_tracked() -> bool { true }
}
impl CachedFunction {
    /// `keyFor(...args)`
    pub fn keyFor(&self, args: &[Value]) -> R<String> { Ok(self.key.clone() + &hashKey(args)?) }
    /// `cachedFn(...args)`
    pub fn call(&self, args: &[Value]) -> R<Value> { read(&self.key, &self.f, args) }
}

/// `query(fn, name)`
pub fn query(f: QueryFn, name: &str) -> CachedFunction {
    bootTimeOf();
    CachedFunction { key: name.to_string(), f }
}

fn version(stamp: f64, key: &str) -> Signal {
    createSignal(Value::with_eq(stamp), Some(&NodeOptions { ownedWrite: true, name: Some(format!("query:{key}")), ..NodeOptions::default() }))
}
fn newEntry(stamp: f64, res: Value, value: Value, intent: Option<Intent>, key: &str) -> CacheEntry {
    Obj::new(Entry { stamp: Cell::new(stamp), res: Slot::new(res), value: Slot::new(value), intent: Cell::new(intent), version: version(stamp, key), count: Cell::new(0) })
}
fn bump(e: &CacheEntry) -> R<()> { (e.version.1)(WriteArg::Value(Value::with_eq(e.stamp.get()))).map(|_| ()) }
fn track(e: &CacheEntry) -> R<()> {
    e.count.set(e.count.get() + 1);
    e.version.0.get().map(|_| ())
}

/// `cachedFn(...args)`
fn read(name: &str, f: &QueryFn, args: &[Value]) -> R<Value> {
    let cache = getCache()?;
    // The intent is a fact about the moment of this read (which navigation, if any, is asking), not a dependency of
    // the value: tracked here, every consumer memo would re-run as each navigation starts and lands.
    let intent = untrack(getIntent, None)?;
    let inPreloadFn = getInPreloadFn();
    let owner = getOwner();
    // (the router's navigator: what a response's redirect navigates with)
    let router = if owner.is_some() { Some(useRouter()?) } else { None };
    let navigate = match &router { Some(r) => Some((r.navigatorFactory)(None)?), None => None };
    let rc = ReadCtx { router, navigate };
    let now = port::Date::now();
    let key = format!("{name}{}", hashKey(args)?);
    let mut cached = cache.get(&key);
    // (a server's data-only request answers from `event.router.data`: a later step)
    // `onCleanup(() => cached[4].count--)`: the entry this read ends up with
    let ended: Rc<RefCell<Option<CacheEntry>>> = Rc::new(RefCell::new(None));
    let tracking = getObserver().is_some() && !isServer();
    if tracking {
        let e = ended.clone();
        onCleanup(disposable(move || { if let Some(c) = e.borrow().as_ref() { c.count.set(c.count.get() - 1) } Ok(()) }))?;
    }

    // A read with no navigation in flight while hydrating is claiming server DOM, so it takes the cached entry at
    // any age (a boundary resuming long after boot, once the entry was adopted and its first reader disposed).
    if let Some(c) = cached.clone().filter(|c| {
        let s = c.stamp.get();
        s != 0.0 && (isServer() || (intent.is_none() && isHydrating())
            || (s > 0.0 && (intent == Some(Intent::Native) || c.count.get() > 0 || port::Date::now() - s < PRELOAD_TIMEOUT)))
    }) {
        *ended.borrow_mut() = Some(c.clone());
        // A read consumes a preloaded entry once: bump the stamp and update the version signal before this read
        // tracks it, so the handoff notifies other consumers but not the reader itself.
        let handed = c.intent.get() == Some(Intent::Preload) && intent != Some(Intent::Preload);
        if handed {
            c.stamp.set(now);
            c.intent.set(intent);
            if !isServer() && intent == Some(Intent::Navigate) { bump(&c)? } // update version
        }
        if tracking { track(&c)? }
        let mut res = c.res.get();
        if intent != Some(Intent::Preload) {
            res = settle(&c, res, &rc)?;
            if !handed && !isServer() && intent == Some(Intent::Navigate) { bump(&c)? } // update version
        }
        if inPreloadFn { quiet(&res) }
        if isServer() { serializeForHydration(name, &key, &res) }
        return Ok(res);
    }
    let mut res = None;
    let mut adopted = false;
    // Flight entries stay consumable past hydration `done` on purpose (a boundary inside a deferred claim scope, a
    // lazy route module, can make its first read after hydration reads as done, and must adopt the promise the
    // server DOM was rendered from). Outside a navigation DOM consistency wins at any age; a back/forward restore
    // honors the payload within the cache's retention window; an active navigation (or its preload) only while a
    // real preload of the same age would still satisfy it.
    let boot = bootTimeOf();
    if !isServer() && (intent.is_none() || now - boot < if intent == Some(Intent::Native) { CACHE_TIMEOUT } else { PRELOAD_TIMEOUT }) {
        if let Some(h) = hydrationOf() {
            if let Some(entry) = (h.take)(name, &key) {
                adopted = true;
                // (the TS takes the global `Promise` at module load, as a hydration trace swaps it for a mock; port's
                // promise is its own)
                res = Some(match entry {
                    HydrationValue::Pending(p) => p,
                    HydrationValue::Resolved(v) => Value::new(Flight::Promise(Promise::resolve(v))),
                    HydrationValue::Rejected(e) => Value::new(Flight::Promise(Promise::reject(e))),
                });
            }
        }
        // A payload too old for this intent stays in the registry: a later claim read (no intent) may still need it.
    }
    let mut res = match res.take() { Some(r) => r, None => f(args)? };

    // Adopted entries are stamped at boot (when their data was actually fetched), not at consumption.
    let stamp = if adopted { boot } else { now };
    let c = match cached.take() {
        Some(c) => {
            c.stamp.set(stamp);
            c.res.set(res.clone());
            c.intent.set(intent);
            if !isServer() && intent == Some(Intent::Navigate) { bump(&c)? } // update version
            c
        }
        None => {
            let c = newEntry(stamp, res.clone(), Value::undefined(), intent, &key);
            cache.set(key.clone(), c.clone());
            c
        }
    };
    *ended.borrow_mut() = Some(c.clone());
    if tracking { track(&c)? }
    if intent != Some(Intent::Preload) { res = settle(&c, res, &rc)? }
    if inPreloadFn { quiet(&res) }
    if isServer() { serializeForHydration(name, &key, &res) }
    Ok(res)
}

/// `inPreloadFn && "then" in res && res.catch(() => {})`
fn quiet(res: &Value) {
    if isThenable(res) { if let Flight::Promise(p) = res.get::<Flight>() { let _ = p.catch(|_| Ok(Next::Value(Value::undefined()))); } }
}

/// `cached[1] === source`
fn same(a: &Value, b: &Value) -> bool {
    match (isThenable(a), isThenable(b)) {
        (true, true) => a.get::<Flight>().same(&b.get::<Flight>()),
        (false, false) => Key::key(a) == Key::key(b),
        _ => false,
    }
}

/// What a read's response handling navigates with
#[derive(Clone)]
struct ReadCtx { router: Option<crate::routing::RouterContext>, navigate: Option<crate::types::Navigator> }

/// a settled read: the response handling applied to the value or the promise. (A value that is not a thenable
/// settles as a value; the TS's `"then" in v` throws on a primitive: router/PORTING.md, ledger.)
fn settle(c: &CacheEntry, v: Value, rc: &ReadCtx) -> R<Value> {
    if !isThenable(&v) {
        // (`handleResponse` is async: its result a promise, its effects at once when it has nothing to await)
        let p = match handleResponse(c, false, &v, Ok(v.clone()), rc) { Ok(Next::Value(x)) => Promise::resolve(x), Ok(Next::Promise(p)) => p, Err(e) => Promise::reject(e) };
        return Ok(Value::new(Flight::Promise(p)));
    }
    let Flight::Promise(p) = v.get::<Flight>() else { unreachable!() };
    let (ok, err, src, src2, rc1, rc2) = (c.clone(), c.clone(), v.clone(), v, rc.clone(), rc.clone());
    let read = p.then(
        move |x| handleResponse(&ok, false, &src, Ok(x), &rc1),
        move |e| handleResponse(&err, true, &src2, Err(e), &rc2),
    );
    Ok(Value::new(Flight::Promise(read)))
}

/// What a query's function or a mutation may return (or throw) besides a value: a response (Solid's `Response`:
/// `redirect()`, `reload()`), or `respond()`'s envelope, a value beside the response's metadata
#[derive(Clone)]
pub struct ServerResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    /// the envelope's value (`respond(value, ..)`)
    pub envelope: Option<Value>,
    /// whether it has a body (the transport's codec decodes it)
    pub hasBody: bool,
    /// the response itself: what a read returns whole when nothing decodes it
    pub raw: Value,
}
impl std::fmt::Debug for ServerResponse { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "ServerResponse({})", self.status) } }
#[cfg(not(limonite))]
impl port::Trace for ServerResponse { fn trace(&self, t: &mut gcmodule::Tracer) { self.envelope.trace(t); self.raw.trace(t) } fn is_type_tracked() -> bool { true } }
impl ServerResponse {
    /// its metadata, as `applyServerResponse` reads it
    pub fn meta(&self) -> R<port::Response> {
        let mut headers = port::Headers::new();
        for (k, v) in &self.headers { headers.append(k, v)? }
        Ok(port::Response { status: self.status, status_text: String::new(), url: String::new(), headers, body: String::new() })
    }
}

/// The transport's side of responses, per target (`@solidjs/web`'s on the JS edge; lazuli-server's in an app):
/// recognizing one (`isResponseEnvelope(v)`, `v instanceof Response`), and decoding a body (`rpc.decodeResponse`,
/// for an action `decodeResponsePayload`: its value and any single-flight data)
#[derive(Clone)]
pub struct Responses {
    pub of: Rc<dyn Fn(&Value) -> Option<ServerResponse>>,
    pub decode: Rc<dyn Fn(&ServerResponse) -> Option<Promise<Value>>>,
    pub decodePayload: Rc<dyn Fn(&ServerResponse) -> Option<Promise<(Value, Option<Object>)>>>,
    /// (a server) a read's response headers onto the document's response (its cookies once per entry and document)
    pub forward: Option<Rc<dyn Fn(&ServerResponse, &CacheEntry)>>,
}
port::thread_local! { static responses: RefCell<Option<Responses>> = const { RefCell::new(None) }; }
pub fn setResponses(r: Option<Responses>) { responses.with(|s| *s.borrow_mut() = r) }
pub(crate) fn responsesOf() -> Option<Responses> { responses.with(|s| s.borrow().clone()) }
/// `v` as a response, if it is one (a Rust app's: a `ServerResponse` value; else the target's)
pub fn responseOf(v: &Value) -> Option<ServerResponse> {
    if v.is::<ServerResponse>() { return Some(v.get::<ServerResponse>()) }
    if v.is::<Thrown>() { let t = v.get::<Thrown>(); if let Some(r) = t.downcast_ref::<ServerResponse>() { return Some(r.clone()) } }
    responsesOf().and_then(|r| (r.of)(v))
}

/// `handleResponse(error, source)(v)`: a response's routing metadata applied (a redirect navigates, and the read stays
/// pending on the client: the navigation unmounts this consumer, and resolving `undefined` instead hands a missing
/// value to whatever renders before the transition commits; the server keeps resolving), its envelope's value or its
/// decoded body read; then the value kept, or the error rethrown
fn handleResponse(c: &CacheEntry, error: bool, source: &Value, v: Result<Value, Thrown>, rc: &ReadCtx) -> R<Next<Value>> {
    let value = match &v { Ok(x) => x.clone(), Err(e) => Value::new(e.clone()) };
    if let Some(resp) = responseOf(&value) {
        if isServer() { if let Some(f) = responsesOf().and_then(|r| r.forward) { f(&resp, c) } }
        if applyServerResponse(Some(&resp.meta()?), rc.router.as_ref(), rc.navigate.as_ref(), false, None)? {
            return Ok(if isServer() { Next::Value(Value::undefined()) } else { Next::Promise(Promise::new(|_| {})) });
        }
        if let Some(e) = resp.envelope { return finish(c, error, source, Ok(e)) }
        if resp.hasBody {
            // responses the transport hands over whole carry a codec-encoded body; anything else (a raw Response
            // of the app's) stays whole
            if let Some(p) = responsesOf().and_then(|r| (r.decode)(&resp)) {
                let (c, source, raw) = (c.clone(), source.clone(), v);
                return Ok(Next::Promise(p.then(
                    move |d| finish(&c, error, &source, if d.is_undefined() { raw } else if error { Err(Thrown::new(d)) } else { Ok(d) }),
                    |e| Err(e),
                )));
            }
        }
    }
    finish(c, error, source, v)
}
fn finish(c: &CacheEntry, error: bool, source: &Value, v: Result<Value, Thrown>) -> R<Next<Value>> {
    if error {
        // Hydration still needs the original rejection to claim the server fallback. A negative stamp marks it
        // rejected: never fresh, still truthy.
        if !isServer() && same(&c.res.get(), source) { c.stamp.set(-1.0) }
        return Err(match v { Err(e) => e, Ok(x) => if x.is::<Thrown>() { x.get::<Thrown>() } else { Thrown::new(x) } });
    }
    let v = match v { Ok(x) => x, Err(e) => Value::new(e) };
    // a superseded fetch or a `query.set` since must not overwrite the newer value
    if same(&c.res.get(), source) { c.value.set(v.clone()) }
    Ok(Next::Value(v))
}

/// (Lazuli's) the entry for `key`, if the cache has one (an error where there's no cache: a server outside a request)
pub fn entryOf(key: &str) -> R<Option<CacheEntry>> { Ok(getCache()?.get(&key.to_string())) }

/// `query.get(key)`: what the entry settled to (throws for a key with no entry, as the TS's `cached[2]` does)
pub fn queryGet(key: &str) -> R<Value> {
    match getCache()?.get(&key.to_string()) {
        Some(c) => Ok(c.value.get()),
        None => Err(Thrown::new(TypeError("Cannot read properties of undefined (reading '2')".into()))),
    }
}
/// `query.set(key, value)`: a value (not a promise) for the key, as a preload's
pub fn querySet(key: &str, value: Value) -> R<()> {
    let cache = getCache()?;
    let now = port::Date::now();
    let res = Value::new(Flight::Promise(Promise::resolve(value.clone())));
    match cache.get(&key.to_string()) {
        Some(c) => { c.stamp.set(now); c.res.set(res); c.value.set(value); c.intent.set(Some(Intent::Preload)) }
        None => cache.set(key.to_string(), newEntry(now, res, value, Some(Intent::Preload), key)),
    }
    Ok(())
}
/// `query.delete(key)`
pub fn queryDelete(key: &str) -> R<bool> { Ok(getCache()?.delete(&key.to_string())) }
/// `query.clear()`
pub fn queryClear() -> R<()> { getCache()?.clear(); Ok(()) }

/// The reserved `X-Revalidate` key meaning every entry
pub const REVALIDATE_ALL: &str = "*";
/// `@solidjs/web`'s `REVALIDATE_HEADER`: the keys a response revalidates
pub const REVALIDATE_HEADER: &str = "X-Revalidate";
/// `@solidjs/web`'s `REDIRECT_HEADER`: the transport masks redirects to 200 and carries their target here
pub const REDIRECT_HEADER: &str = "X-Server-Function-Redirect";
const REDIRECT_STATUSES: [u16; 5] = [301, 302, 303, 307, 308];

/// `decodeRedirectHeaderValue(value)`: the URL a redirect carrier names. The transport's, per target (server
/// functions are lazuli-server's): none installed, a carrier is not read.
pub type RedirectDecoder = Rc<dyn Fn(&str) -> Option<String>>;
port::thread_local! {
    static redirectDecoder: RefCell<Option<RedirectDecoder>> = const { RefCell::new(None) };
    /// `flightApplications`: how many times the single-flight consumer applied a response (an action compares it
    /// across its mutation to learn whether its metadata was applied already)
    pub static flightApplications: Cell<u64> = const { Cell::new(0) };
}
pub fn setRedirectDecoder(d: Option<RedirectDecoder>) { redirectDecoder.with(|r| *r.borrow_mut() = d) }

/// the document's address, where a redirect's URL resolves: `window.location.href` on the web; natively the
/// renderer's base
fn documentHref() -> String {
    #[cfg(limonite)]
    {
        #[allow(improper_ctypes)]
        unsafe extern "C" { #[link_name = "js:= String(globalThis.location.href)"] fn href() -> String; }
        unsafe { href() }
    }
    #[cfg(not(limonite))]
    lazuli::universal::claims::root_events().map(|e| e.host().base_uri()).unwrap_or_else(|| "http://localhost/".into())
}

/// `applyServerResponse(v, router, navigate, mutation, e, flightData)`: a response's routing metadata, shared by
/// query reads and the single-flight consumer. The redirect carrier (or a real redirect status's `Location`)
/// navigates (softly within the router base, otherwise as a document load), and `X-Revalidate` keys are invalidated
/// before the navigation (so the destination's preloads miss and fetch fresh) and swept after it, so surviving
/// consumers refetch. Flight data, when delivered, seeds the cache between the two. A read declares nothing by
/// default; a mutation with no header revalidates everything. Returns whether the response redirected. (`e`, a
/// server's request event whose status a redirect sets, is lazuli-server's: phase 3c.)
pub fn applyServerResponse(v: Option<&port::Response>, router: Option<&crate::routing::RouterContext>, navigate: Option<&crate::types::Navigator>, mutation: bool, flightData: Option<&Object>) -> R<bool> {
    use crate::types::{NavigateOptions, NavigateTo};
    let mut url = v.and_then(|r| r.headers.get("Location").map(str::to_string));
    let mut carried = false;
    let mut declared: Option<String> = None;
    // The transport masks redirects to 200 and carries their target in a header. A local Location only redirects on
    // an actual redirect status.
    if let Some(v) = v.filter(|_| !isServer()) {
        let c = v.headers.get(REDIRECT_HEADER).and_then(|h| redirectDecoder.with(|d| d.borrow().clone()).and_then(|d| d(h)));
        carried = c.is_some();
        url = c.or(if REDIRECT_STATUSES.contains(&v.status) { url } else { None });
        declared = v.headers.get(REVALIDATE_HEADER).map(str::to_string);
    }
    if url.is_none() && !mutation { return Ok(false) }
    let sweep = mutation || declared.is_some();
    let keys = declared.as_deref().and_then(readRevalidateKeys);
    if sweep { cacheKeyOp(keys.as_deref(), |e| { e.stamp.set(0.0); Ok(()) })? }
    if let Some(url) = &url {
        if !isServer() {
            let here = documentHref();
            let target = port::URL::new(url, Some(&here))?;
            let same = port::URL::new(&here, None).map(|h| h.origin() == target.origin()).unwrap_or(false);
            match (navigate, router) {
                (Some(navigate), Some(router)) if same => {
                    // A carried redirect or a local leading slash is a full logical path (the base is never added).
                    // Other URLs need the integration's parser (hash history), and must round-trip to the same
                    // document URL. Either way it navigates softly only under the base.
                    let local = carried || (url.starts_with('/') && !url.starts_with("//"));
                    let resolved = target.pathname() + &target.search() + &target.hash();
                    let path = if local { resolved } else { (router.parsePath)(&resolved)? };
                    if crate::utils::isUnderBase(&path, &(router.base.path)()?)
                        && (local || port::URL::new(&(router.renderPath)(&path), Some(&here))?.href() == target.href())
                    {
                        navigate(NavigateTo::Path(path), Some(NavigateOptions { replace: Some(true), resolve: Some(false), ..Default::default() }))?;
                    } else { crate::routing::leaveApp(&target.href())? }
                }
                _ => crate::routing::leaveApp(&target.href())?,
            }
        } else if let (Some(navigate), true) = (navigate, url.starts_with('/')) {
            navigate(NavigateTo::Path(url.clone()), Some(NavigateOptions { replace: Some(true), ..Default::default() }))?;
        }
    }
    // seed the cache, and fan the payload out to other keyed stores
    if let Some(fd) = flightData {
        for k in fd.keys()? { if let Some(name) = k.as_str() { querySet(&name, fd.get(&k)?)?; } }
        deliverFlightData(fd);
    }
    if sweep { revalidate(keys.as_deref(), false)? }
    Ok(url.is_some())
}

/// `readRevalidateKeys(value)`: an `X-Revalidate` header value as the keys the cache ops take. Named keys are
/// prefix-matched; an empty declaration yields `[""]`, which matches nothing; `*` yields `None` (everything).
pub fn readRevalidateKeys(value: &str) -> Option<Vec<String>> {
    let keys: Vec<String> = value.split(',').map(str::to_string).collect();
    if keys.iter().any(|k| k == REVALIDATE_ALL) { None } else { Some(keys) }
}

/// `matchKey(key, keys)`: a key starts with one of `keys` (an empty one matches nothing)
pub fn matchKey(key: &str, keys: &[String]) -> bool { keys.iter().any(|k| !k.is_empty() && key.starts_with(k.as_str())) }

/// `hashKey(args)`: the arguments as JSON, plain objects' keys sorted (modified from TanStack Query, MIT). The TS's
/// replacer copies each plain object with its keys sorted; here the JSON text is written that way directly. (A plain
/// object inside a value that isn't one, a class instance's field, is written as `JSON.stringify` writes it, unsorted:
/// router/PORTING.md, ledger.)
pub fn hashKey(args: &[Value]) -> R<String> {
    let mut out = String::from("[");
    for (i, a) in args.iter().enumerate() {
        if i > 0 { out.push(',') }
        // (in an array, what JSON can't write is `null`)
        out += &json(a)?.unwrap_or_else(|| "null".into());
    }
    out.push(']');
    Ok(out)
}
/// `v` as JSON, plain objects' keys sorted (`None`: what JSON leaves out, `undefined` or a function)
fn json(v: &Value) -> R<Option<String>> {
    let Some(o) = Object::from_value(v).filter(|_| !v.is_function()) else { return port::json::stringify(v) };
    if o.is_array() {
        let len = o.get(&PropertyKey::str("length"))?;
        let len = if len.is::<f64>() { len.get::<f64>() as usize } else { 0 };
        let mut parts = Vec::with_capacity(len);
        for i in 0..len { parts.push(json(&o.get(&PropertyKey::str(&i.to_string()))?)?.unwrap_or_else(|| "null".into())) }
        return Ok(Some(format!("[{}]", parts.join(","))));
    }
    if !isPlainObject(&o)? || o.get(&PropertyKey::str("toJSON"))?.is_function() { return port::json::stringify(v) }
    let mut keys: Vec<String> = o.keys()?.iter().filter_map(|k| k.as_str()).collect();
    keys.sort();
    let mut parts = vec![];
    for k in keys {
        if let Some(text) = json(&o.get(&PropertyKey::str(&k))?)? {
            parts.push(format!("{}:{text}", port::json::stringify(&Value::with_eq(k))?.unwrap_or_default()));
        }
    }
    Ok(Some(format!("{{{}}}", parts.join(","))))
}
fn isPlainObject(o: &Object) -> R<bool> {
    Ok(match o.get_prototype_of()? { None => true, Some(p) => p == Object::object_prototype() })
}
