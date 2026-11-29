//! **Lazuli's, not part of the Solid mirror:** what `routes!` builds on (router/PORTING.md, "What Lazuli adds"). The
//! macro reads the route tree once and gives Solid's route objects (`routes()`), the router's component (`Router`),
//! and a `paths` module of typed constructors over `paths.rs`'s nodes; this module is the code it calls, so what it
//! generates stays small.
use crate::paths::{createPathsProxy, Path};
use crate::routers::factory::{createRouter, RouterConfig, RouterInstance, RouterProps};
use crate::types::{MatchFilters, RouteChildren, RouteComponent, RouteDefinition, RoutePath, RoutePreload, RouteSectionProps};
use lazuli::flow::{Children, Cond};
use lazuli::signals::core::R;
use lazuli::signals::signals::createMemo;
use port::{Func, Object, PropertyKey, Thrown, TypeError, Value};
use std::cell::RefCell;
use std::rc::Rc;

/// What a route's component may be: a page (`fn() -> R<Value>`), a layout or a page that reads its props
/// (`fn(&RouteSectionProps) -> R<Value>`: `props.children` is the matched child's outlet), or a component's children
/// (`lazy!(Page)`, `installed!(..)`, `on!(..)`). `M` tells the kinds apart (each is its own impl).
pub trait IntoRouteComponent<M> { fn into_route_component(self) -> RouteComponent; }
impl<F: Fn() -> R<Value> + Clone + 'static> IntoRouteComponent<()> for F {
    fn into_route_component(self) -> RouteComponent { RouteComponent::Rust(Func::from_rc(Rc::new(move |_: &RouteSectionProps| lazuli::flow::component(self.clone())))) }
}
impl<F: Fn(&RouteSectionProps) -> R<Value> + Clone + 'static> IntoRouteComponent<(RouteSectionProps,)> for F {
    fn into_route_component(self) -> RouteComponent {
        RouteComponent::Rust(Func::from_rc(Rc::new(move |p: &RouteSectionProps| { let (f, p) = (self.clone(), p.clone()); lazuli::flow::component(move || f(&p)) })))
    }
}
impl IntoRouteComponent<Children> for Children {
    fn into_route_component(self) -> RouteComponent { RouteComponent::Rust(Func::from_rc(Rc::new(move |_: &RouteSectionProps| self()))) }
}
impl IntoRouteComponent<RouteComponent> for RouteComponent { fn into_route_component(self) -> RouteComponent { self } }
/// (the macro's) a route's component
pub fn component_of<M>(c: impl IntoRouteComponent<M>) -> RouteComponent { c.into_route_component() }

/// (the macro's) a param's filter that isn't `int`: a list of the values it may be (`["en", "fr"]`), a regex, or a
/// function of the segment
pub fn filter(f: impl Into<FilterOf>) -> crate::types::MatchFilter { f.into().0 }
pub struct FilterOf(crate::types::MatchFilter);
impl<const N: usize> From<[&str; N]> for FilterOf { fn from(v: [&str; N]) -> Self { FilterOf(crate::types::MatchFilter::List(v.iter().map(|s| s.to_string()).collect())) } }
impl From<Vec<String>> for FilterOf { fn from(v: Vec<String>) -> Self { FilterOf(crate::types::MatchFilter::List(v)) } }
impl From<port::RegExp> for FilterOf { fn from(r: port::RegExp) -> Self { FilterOf(crate::types::MatchFilter::RegExp(Rc::new(r))) } }
impl<F: Fn(&str) -> bool + 'static> From<F> for FilterOf { fn from(f: F) -> Self { FilterOf(crate::types::MatchFilter::Fn(Func::from_rc(Rc::new(move |s: &str| Ok(f(s)))))) } }

/// (the macro's) `#[preload(f)]`: the route's preload (`f(&RoutePreloadArgs)`, what it returns is the page's `data`)
pub fn preload_of(f: impl Fn(&crate::types::RoutePreloadArgs) -> R<Value> + 'static) -> RoutePreload { RoutePreload::Rust(Func::from_rc(Rc::new(f))) }

/// `#[when(cond)] #[fallback(F)]`: the route's component while `cond` holds, else `fallback` (reactively)
pub fn when(cond: Cond, view: RouteComponent, fallback: RouteComponent) -> RouteComponent {
    RouteComponent::Rust(Func::from_rc(Rc::new(move |p: &RouteSectionProps| {
        let (on, v, f, p) = (cond.clone(), view.clone(), fallback.clone(), p.clone());
        let shown = createMemo(Func::from_rc(Rc::new(move |_| Ok(Value::with_eq(on())))), None)?;
        Ok(Value::new::<lazuli::signals::signals::Accessor>(Func::from_rc(Rc::new(move || {
            let c = if shown.get()?.get::<bool>() { v.clone() } else { f.clone() };
            let p = p.clone();
            lazuli::signals::core::core::untrack(move || render(&c, &p), None)
        }))))
    })))
}
fn render(c: &RouteComponent, p: &RouteSectionProps) -> R<Value> {
    match c {
        RouteComponent::Rust(f) => f(p),
        RouteComponent::Value(_) => Err(Thrown::new(TypeError("lazuli-router: a route component that is a value is the JS edge's".into()))),
    }
}

/// The marker `#[not_found]` puts in a route's `info`: the app's page for a path nothing else matches (a server sends
/// it with status 404, as it does a path no route matches)
#[derive(Clone, Copy)]
pub struct NotFound;
#[cfg(not(limonite))]
impl port::Trace for NotFound { fn is_type_tracked() -> bool { false } }

/// A route definition (the macro's), its `key` a fresh object (a route's identity)
pub fn route(path: Option<&str>, matchFilters: Option<MatchFilters>, component: Option<RouteComponent>, children: Vec<RouteDefinition>, preload: Option<RoutePreload>, info: Option<Value>) -> RouteDefinition {
    RouteDefinition {
        key: Object::new().to_value(),
        path: path.map(|p| RoutePath::One(p.to_string())),
        matchFilters,
        preload,
        children: if children.is_empty() { None } else { Some(RouteChildren::Many(children)) },
        component,
        search: None,
        info,
    }
}
/// `#[not_found]`'s `info`
pub fn not_found_info() -> Option<Value> { Some(Value::new(NotFound)) }

// The app's router: one per app (the TS's rule; a second instance would fight the first over the session). Its paths
// root is what `paths::..` builds on (the history's `renderPath`, the base).
port::thread_local! { static ROUTER: RefCell<Option<RouterInstance>> = const { RefCell::new(None) }; }

/// The app's router, made the first time (`config` with `routes` filled in), and the same one after
pub fn instance(config: impl FnOnce() -> RouterConfig, routes: fn() -> Vec<RouteDefinition>) -> R<RouterInstance> {
    if let Some(i) = ROUTER.with(|r| r.borrow().clone()) { return Ok(i) }
    let mut c = config();
    c.routes = routes();
    // (an app's forms post to its server functions' own paths: every POST form is the router's to look up)
    if c.actionBase.is_none() { c.actionBase = Some("/".into()) }
    // natively, an in-app history the platform's events reach: a deep link navigates to its path, the back button
    // goes back while there is somewhere to go (else the host leaves the app)
    #[cfg(not(limonite))]
    if c.history.is_none() && !crate::utils::isServer() {
        let h = crate::routers::history::memoryHistory("/");
        c.history = Some(h.history.clone());
        let (set, back, can, can2) = (h.history.set.clone(), h.back.clone(), h.canGoBack.clone(), h.canGoBack.clone());
        lazuli::universal::claims::set_app_events(lazuli::universal::claims::AppEvents {
            opened: Some(Rc::new(move |url: &str| {
                let Some(path) = deep_link_path(url) else { return port::console::error(&format!("lazuli-router: the app was opened with {url}, which is no path in it"), &[]) };
                let change = crate::types::LocationChange { value: path, ..Default::default() };
                if let Err(e) = set(&change) { port::console::error("lazuli-router: a deep link's navigation failed:", &[Value::new(e)]) }
            })),
            back: Some(Rc::new(move || { if !can() { return false } back().is_ok() })),
            can_go_back: Some(Rc::new(move || can2())),
        });
    }
    let i = createRouter(c)?;
    ROUTER.with(|r| *r.borrow_mut() = Some(i.clone()));
    Ok(i)
}
/// `<Router/>`: the app's router rendering its routes, `layout` (the tree's root block) around them
pub fn mount(config: impl FnOnce() -> RouterConfig, routes: fn() -> Vec<RouteDefinition>, layout: Option<RouteComponent>) -> R<Value> {
    let i = instance(config, routes)?;
    (i.component)(RouterProps { children: layout, url: None })
}
/// The paths root of the app's router (before one is made: no base, no `renderPath`)
pub fn paths_root() -> Path { ROUTER.with(|r| r.borrow().as_ref().map(|i| i.paths.clone())).unwrap_or_else(|| createPathsProxy(None, "")) }

/// The path in the app a deep link names: an app link's (`https://example.com/todos/3`) is its path; a custom
/// scheme's (`myapp://todos/3`) its host and path together, `/todos/3`; with the search and hash either way
pub fn deep_link_path(url: &str) -> Option<String> {
    let u = port::URL::new(url, None).ok()?;
    let tail = u.search() + &u.hash();
    match u.protocol().as_str() {
        "http:" | "https:" => Some(u.pathname() + &tail),
        _ => {
            let host = u.hostname();
            let path = u.pathname();
            let joined = if host.is_empty() { path } else { format!("/{host}{}", if path == "/" { "" } else { path.as_str() }) };
            Some((if joined.is_empty() { "/".to_string() } else if joined.starts_with('/') { joined } else { format!("/{joined}") }) + &tail)
        }
    }
}

/// (a server rendering a request) the URL the app's router renders: `render_to_string` after it gives that page. A
/// new request: the query cache starts empty (the TS keeps it on the request event).
pub fn set_request_url(url: &str) {
    crate::routers::factory::set_request_url(Some(url.to_string()));
    crate::data::query::setRequestCache(true);
    // (a navigation while rendering, a query's redirect: the response's redirect, for `redirect_of`)
    REDIRECT.with(|r| *r.borrow_mut() = None);
    FLASH.with(|f| *f.borrow_mut() = None);
    crate::routing::set_server_redirect(Some(Rc::new(|href: &str| { record_redirect(href); Ok(()) })));
}

port::thread_local! {
    static REDIRECT: RefCell<Option<String>> = const { RefCell::new(None) };
    /// (a server rendering a request) the flash a form posted without a script left: the submission's JSON
    static FLASH: RefCell<Option<String>> = const { RefCell::new(None) };
}
/// The page data's key for the flash submission a server's page carries to its client
const FLASH_KEY: &str = "lazuli-router:flash";

/// (a server rendering a request) the flash a form posted without a script left (`lazuli_server::flash_of(cookie)`:
/// `{ url, input, result, error }`): the router's submissions start with it, as Solid's do from its flash cookie, and
/// the page carries it to the client, whose hydration starts with it too. Set it after [`set_request_url`].
pub fn set_request_flash(json: Option<String>) { FLASH.with(|f| *f.borrow_mut() = json) }

/// `initSubmissions()`: what a router's submissions start with: a server render's flash; a hydrating client's, from
/// the page; else none
pub(crate) fn initialSubmissions() -> port::Array<Value> {
    let out = port::Array::new();
    let json = if crate::utils::isServer() {
        let j = FLASH.with(|f| f.borrow().clone());
        // (the page carries it: its client's first render shows the same)
        if let Some(j) = &j { lazuli::data::put(FLASH_KEY, Ok(j.clone())); let _ = lazuli::data::cached(FLASH_KEY); }
        j
    } else if lazuli::view::isHydrating() { lazuli::data::take(FLASH_KEY).and_then(Result::ok) } else { None };
    if let Some(s) = json.and_then(|j| flashSubmission(&j)) { out.push(Value::new(s)) }
    out
}
fn flashSubmission(json: &str) -> Option<crate::types::Submission> {
    let o = Object::from_value(&port::json::parse(json).ok()?)?;
    let get = |k: &str| o.get(&PropertyKey::str(k)).ok().filter(|v| !v.is_undefined() && !v.is_null());
    let input = get("input").and_then(|a| Object::from_value(&a)).map(|a| {
        let n = a.get(&PropertyKey::str("length")).map(|l| l.to_number() as usize).unwrap_or(0);
        (0..n).filter_map(|i| a.get(&PropertyKey::str(&i.to_string())).ok()).collect()
    }).unwrap_or_default();
    let noop: Func<dyn Fn() -> R<()>> = Func::from_rc(Rc::new(|| Ok(())));
    Some(crate::types::Submission {
        id: 0, input, url: get("url")?.as_string()?, result: get("result"), error: get("error"), clear: noop,
        retry: Func::from_rc(Rc::new(|| Ok(port::Promise::resolve(Value::undefined())))),
    })
}
/// (a server rendering a request) the page redirects to `location` (a navigation while rendering, a query's
/// server function returning `redirect(..)`): the first one wins
pub fn record_redirect(location: &str) { REDIRECT.with(|r| { let mut r = r.borrow_mut(); if r.is_none() { *r = Some(location.to_string()) } }) }
/// (a server, after rendering a request) where the page redirects, if it does: the server answers with it (302 and
/// `Location`) instead of the page
pub fn redirect_of() -> Option<String> { REDIRECT.with(|r| r.borrow().clone()) }

/// The HTTP status of `url` (a server sends it with the page it rendered): 404 when no route matches it, or the one
/// that does is the app's `#[not_found]` page; else 200. Before the app's router is made: 200.
pub fn status_of(url: &str) -> R<u16> {
    let Some(i) = ROUTER.with(|r| r.borrow().clone()) else { return Ok(200) };
    let matches = (i.r#match)(url)?;
    Ok(match matches.last() { None => 404, Some(m) if m.info.as_ref().is_some_and(|v| v.is::<NotFound>()) => 404, Some(_) => 200 })
}

/// A route's params as a struct (`routes!` makes one per route with params: `paths::TodosParams { id: i64 }`)
pub trait RouteParams: Sized + 'static {
    /// from the matched params (strings), parsed as the route's filters type them
    fn from_params(params: &Object) -> R<Self>;
}
/// The current route's params, typed: a reactive read (`move || params().map(|p| p.id)`)
pub fn use_params<P: RouteParams>() -> R<Func<dyn Fn() -> R<P>>> {
    let params = crate::routing::useParams()?;
    Ok(Func::from_rc(Rc::new(move || P::from_params(&params))))
}
/// A param as text (the macro's `from_params`)
pub fn param_text(params: &Object, name: &str) -> R<String> {
    let v = params.get(&PropertyKey::str(name))?;
    v.as_string().ok_or_else(|| Thrown::new(TypeError(format!("lazuli-router: this route has no `{name}` param"))))
}
/// An `int` param (the macro's `from_params`): its filter made sure it is an integer
pub fn param_int(params: &Object, name: &str) -> R<i64> {
    let s = param_text(params, name)?;
    s.parse().map_err(|_| Thrown::new(TypeError(format!("lazuli-router: the `{name}` param is not an integer: {s:?}"))))
}
