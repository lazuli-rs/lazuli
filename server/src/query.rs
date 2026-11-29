//! **Lazuli's, not part of the Solid mirror:** typed queries over the router's query cache (Solid Router's `query`,
//! `lazuli_router::data::query`). A [`Query`] caches a load (usually a server function) by its name and arguments:
//!
//! ```text
//! let get_todo = query("todo", |id: i64| api::get_todo(id));
//! view! { <h2>{move || match get_todo.get(params().map(|p| p.id).unwrap_or(0)) { Loaded::Ready(t) => t.title, .. }}</h2> }
//! ```
//!
//! What it gives over a plain load is the cache's: a read within a few seconds of a preload (a route's `preload`,
//! a link's hover) is that preload's fetch; `revalidate(keys)` makes every view reading them load again; a key read
//! by several views loads once. As [`crate::resource`] did:
//! * on a server, `render_to_string_async` waits for what a render started and renders again with it, and the page
//!   carries it (lazuli's page data, JSON text by key);
//! * the client that hydrates that page starts with it (the cache adopts it: no second fetch, no mismatch);
//! * later (a link, a new argument) the client loads in the background and shows `Loading` until it lands.
//!
//! Arguments and values travel as JSON (this crate's codec): the arguments are the key (`name` and the arguments'
//! JSON, plain objects' keys sorted: `hashKey`), so `A` and `T` are serde types.
use crate::data::Loaded;
use crate::json;
use lazuli::signals::core::r#async::Flight;
use lazuli::{signal, Signal};
use lazuli_router::data::query as q;
use port::{Func, Promise, Thrown, Value};
use serde::{de::DeserializeOwned, Serialize};
use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::fmt::Display;
use std::future::Future;
use std::marker::PhantomData;
use std::rc::Rc;

/// A load's error, as text (it may have crossed from a server as text)
#[derive(Debug)]
pub struct LoadFailed(pub String);

/// a load's failure: its server function's redirect, or its error as text
pub(crate) enum Failure { Redirect(u16, String), Text(String) }
pub(crate) fn failure<E: Display + 'static>(e: E) -> Failure {
    match (&e as &dyn std::any::Any).downcast_ref::<crate::ServerFnError>() {
        Some(crate::ServerFnError::Redirect { status, location }) => Failure::Redirect(*status, location.clone()),
        _ => Failure::Text(e.to_string()),
    }
}
/// what a typed fetch settles with: its value's JSON text; or, when its server function's response said more (a
/// redirect, keys to revalidate), a response the router applies (an envelope of the text)
pub(crate) fn settled(json: Result<String, Failure>, keys: Option<String>) -> Result<Value, Thrown> {
    let mut headers = vec![];
    if let Some(k) = keys { headers.push((q::REVALIDATE_HEADER.to_string(), k)) }
    let resp = |headers, envelope| Value::new(q::ServerResponse { status: 200, headers, envelope, hasBody: false, raw: Value::undefined() });
    match json {
        Ok(text) if headers.is_empty() => Ok(Value::with_eq(text)),
        Ok(text) => Ok(resp(headers, Some(Value::with_eq(text)))),
        Err(Failure::Redirect(status, location)) => { headers.push((q::REDIRECT_HEADER.to_string(), format!("{status} {location}"))); Ok(resp(headers, None)) }
        Err(Failure::Text(e)) => Err(Thrown::new(LoadFailed(e))),
    }
}
/// the text a fetch's value carries (a response's envelope); `None` for a response with none (a redirect)
fn text_of(v: &Value) -> Option<String> {
    match q::responseOf(v) { Some(r) => r.envelope.and_then(|e| e.as_string()), None => Some(v.as_string().unwrap_or_default()) }
}

/// A typed query: `get(args)` what it has for those arguments (see the module's documentation)
pub struct Query<A, T> { cf: q::CachedFunction, _t: PhantomData<fn(A) -> T> }
impl<A, T> Clone for Query<A, T> { fn clone(&self) -> Self { Query { cf: self.cf.clone(), _t: PhantomData } } }

/// A fetch's outcome: what each key's current fetch settled to (`None`: not yet), so a read can answer at once
type Outcome = (Value, Option<Result<String, String>>);
port::thread_local! {
    static OUTCOMES: RefCell<HashMap<String, Outcome>> = RefCell::new(HashMap::new());
    /// (the client, hydrating) what the page carried for a key, as the cache adopted it
    static HYDRATED: RefCell<HashMap<String, Result<String, String>>> = RefCell::new(HashMap::new());
    /// bumped when any fetch lands: every read follows it, so a view showing one asks again
    static LANDED: OnceCell<Signal<u32>> = const { OnceCell::new() };
}
fn landed() -> Signal<u32> {
    LANDED.with(|c| *c.get_or_init(|| lazuli::signals::core::core::runWithOwner(None, || Ok(signal(0u32))).expect("lazuli-server: queries")))
}

/// The router's cache hydrates from lazuli's page data
fn install() {
    port::thread_local! { static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
    if DONE.with(|d| d.replace(true)) { return }
    q::setHydration(Some(q::Hydration {
        isHydrating: Rc::new(lazuli::view::isHydrating),
        take: Rc::new(|_name, key| {
            let r = lazuli::data::take(key)?;
            HYDRATED.with(|h| h.borrow_mut().insert(key.to_string(), r.clone()));
            Some(match r {
                Ok(text) => q::HydrationValue::Resolved(Value::with_eq(text)),
                Err(e) => q::HydrationValue::Rejected(Thrown::new(LoadFailed(e))),
            })
        }),
        // (a server's page carries what its render waited for: `render_to_string_async`, lazuli's page data)
        write: Rc::new(|_, _, _| {}),
    }));
    // a server function's masked redirect, `<status> <location>`
    q::setRedirectDecoder(Some(Rc::new(|h: &str| h.split_once(' ').map(|(_, u)| u.to_string()))));
}

pub(crate) fn message(e: &Thrown) -> String {
    e.downcast_ref::<LoadFailed>().map(|f| f.0.clone()).or_else(|| e.js_message()).unwrap_or_else(|| format!("{e:?}"))
}
/// the arguments as the JSON value the key is made of (and the load reads them back from)
pub(crate) fn args_value<A: Serialize>(args: &A) -> Result<Value, String> {
    let text = json::to_string(args).map_err(|e| e.to_string())?;
    port::json::parse(&text).map_err(|e| message(&e))
}

/// `query(name, load)`: a typed query (see the module's documentation)
pub fn query<A, T, F, E>(name: &str, load: impl Fn(A) -> F + 'static) -> Query<A, T>
where
    A: Serialize + DeserializeOwned + 'static,
    T: Serialize + DeserializeOwned + Clone + PartialEq + 'static,
    F: Future<Output = Result<T, E>> + 'static,
    E: Display + 'static,
{
    install();
    let name_ = name.to_string();
    let f: q::QueryFn = Func::from_rc(Rc::new(move |args: &[Value]| {
        let text = port::json::stringify(args.first().unwrap_or(&Value::null()))?.unwrap_or_else(|| "null".into());
        let fut = json::from_str::<A>(&text).map(&load).map_err(|e| e.to_string());
        let (p, r) = Promise::<Value>::with_resolvers();
        let server = lazuli::data::for_server();
        let fetch = async move {
            let v = match fut { Ok(f) => f.await.map_err(failure), Err(e) => Err(Failure::Text(e)) };
            let v = v.and_then(|v| json::to_string(&v).map_err(|e| Failure::Text(e.to_string())));
            // (the keys its response said to revalidate, read as the call returned: none in a server's render)
            let keys = if server { None } else { crate::client::take_revalidate() };
            // (a server's render: a redirect is the page's)
            if server { if let Err(Failure::Redirect(_, to)) = &v { lazuli_router::app::record_redirect(to) } }
            let text = match &v { Ok(t) => Ok(t.clone()), Err(Failure::Redirect(_, to)) => Err(["redirect to ", to].concat()), Err(Failure::Text(e)) => Err(e.clone()) };
            match settled(v, keys) { Ok(x) => r.resolve(x), Err(e) => r.reject(e) }
            text
        };
        // (a server's render awaits the load itself, `render_to_string_async`, and renders again with it; the
        // client's runs on port's event loop)
        if server { lazuli::data::wait_for(&[name_.as_str(), &q::hashKey(args)?].concat(), fetch) }
        else { port::spawn_local(async move { let _ = fetch.await; }) }
        Ok(Value::new(Flight::Promise(p)))
    }));
    Query { cf: q::query(f, name), _t: PhantomData }
}

impl<A: Serialize + 'static, T: DeserializeOwned + 'static> Query<A, T> {
    /// the query's name: what `revalidate` takes for every entry of it
    pub fn key(&self) -> &str { &self.cf.key }
    /// the entry's key for these arguments (`revalidate` takes it for that one)
    pub fn key_for(&self, args: &A) -> Result<String, String> { self.cf.keyFor(&[args_value(args)?]).map_err(|e| message(&e)) }

    /// What it has for `args` now; in a view or computation, also a dependency (the entry's revalidation, its fetch
    /// landing). A first read loads; a read within a few seconds of a preload of the same arguments is that preload's.
    pub fn get(&self, args: A) -> Loaded<T> {
        match self.read(&args) {
            Ok(Some(Ok(text))) => match json::from_str::<T>(&text) {
                Ok(v) => Loaded::Ready(v),
                Err(e) => Loaded::Failed(["the data for ", self.key(), " does not read back: ", &e.to_string()].concat()),
            },
            Ok(Some(Err(e))) | Err(e) => Loaded::Failed(e),
            Ok(None) => Loaded::Loading,
        }
    }

    /// Starts loading `args` (a route's `preload`: under a preload intent, the cache keeps it for the navigation's
    /// read), without reading it
    pub fn preload(&self, args: A) {
        let _ = lazuli::signals::core::core::untrack(|| { let _ = self.read(&args); Ok(()) }, None);
    }

    /// the read: the cache's, then what its current fetch settled to
    fn read(&self, args: &A) -> Result<Option<Result<String, String>>, String> {
        let argv = args_value(args)?;
        let key = self.cf.keyFor(&[argv.clone()]).map_err(|e| message(&e))?;
        if lazuli::data::for_server() {
            // (a request's cache, if its server made none)
            if q::entryOf(&key).is_err() { q::setRequestCache(true) }
            // what the render waited for (the page carries what this render read), else the read starts the load
            if let Some(r) = lazuli::data::cached(&key) { return Ok(Some(r)) }
            self.cf.call(&[argv]).map_err(|e| message(&e))?;
            return Ok(None);
        }
        let _ = landed().get();
        let res = self.cf.call(&[argv]).map_err(|e| message(&e))?;
        // (the settled read is a promise of its own; its rejection is the fetch's, answered below)
        quiet(&res);
        let Some(entry) = q::entryOf(&key).ok().flatten() else { return Ok(None) };
        let fetch = entry.res.get();
        let current = OUTCOMES.with(|o| o.borrow().get(&key).filter(|(f, _)| same(f, &fetch)).map(|(_, r)| r.clone()));
        if let Some(r) = current { return Ok(r) }
        // a new fetch: what the page carried for it (hydrating) answers at once; else it lands later
        if let Some(r) = HYDRATED.with(|h| h.borrow_mut().remove(&key)) {
            OUTCOMES.with(|o| o.borrow_mut().insert(key, (fetch, Some(r.clone()))));
            return Ok(Some(r));
        }
        OUTCOMES.with(|o| o.borrow_mut().insert(key.clone(), (fetch.clone(), None)));
        let Flight::Promise(p) = (if fetch.is::<Flight>() { fetch.get::<Flight>() } else { Flight::Promise(Promise::resolve(fetch.clone())) }) else {
            return Err("lazuli-server: a query's fetch is not a promise".into());
        };
        let (k, f) = (key.clone(), fetch.clone());
        let landed_at = move |r: Result<String, String>| {
            let mine = OUTCOMES.with(|o| { let mut o = o.borrow_mut(); match o.get_mut(&k) { Some(e) if same(&e.0, &f) => { e.1 = Some(r.clone()); true } _ => false } });
            if mine { landed().update(|n| *n = n.wrapping_add(1)) }
            r
        };
        let settled: Promise<Result<String, String>> = p.then(
            { let l = landed_at.clone(); move |v: Value| Ok(port::Next::Value(match text_of(&v) { Some(t) => l(Ok(t)), None => Err(String::new()) })) },
            move |e: Thrown| Ok(port::Next::Value(landed_at(Err(message(&e))))),
        );
        let _ = settled;
        Ok(None)
    }
}

fn quiet(v: &Value) {
    if v.is::<Flight>() { if let Flight::Promise(p) = v.get::<Flight>() { let _ = p.catch(|_| Ok(port::Next::Value(Value::undefined()))); } }
}
fn same(a: &Value, b: &Value) -> bool {
    a.is::<Flight>() && b.is::<Flight>() && a.get::<Flight>().same(&b.get::<Flight>())
}
