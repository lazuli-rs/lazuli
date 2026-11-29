//! Port of `src/routers/factory.tsx` (Solid Router 2.0.1): `createRouter`, the router instance and its component.
//!
//! Not here yet: single-flight data (`setupFlightDataConsumer`, the data layer's, phase 3). `defineRoutes`/
//! `defineRoute` are TypeScript's typing devices (identity functions).
use super::components::{provide, Root, Routes};
use super::history::RouterHistory;
#[cfg(not(limonite))]
use super::history::memoryHistory;
use crate::routing::{createBranches, createRouterContext, getRouteMatches, resolveLocationWrite, RouterContext, RouterContextObj, RouterContextOptions};
use crate::types::{Branch, HistoryValue, LocationChange, LocationWrite, Params, RouteComponent, RouteDefinition, RoutePreload, RouterIntegration, RouterUtilsPartial};
use crate::utils::{isServer, mockBase};
use lazuli::signals::core::core::{runWithOwner, untrack};
use lazuli::signals::core::owner::getOwner;
use lazuli::signals::core::types::{NodeOptions, WriteArg, N};
use lazuli::signals::core::R;
use lazuli::signals::signals::{createSignal, onCleanup, onSettled};
use port::{Func, Value, URL};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

/// `RouterConfig`
#[derive(Clone, Default)]
pub struct RouterConfig {
    pub routes: Vec<RouteDefinition>,
    /// the path the app is served under
    pub base: Option<String>,
    /// the history for client navigation: on the web `browserHistory()` by default; natively the in-app
    /// `memoryHistory("/")` (a platform's adapter replaces it, phase 4)
    pub history: Option<RouterHistory>,
    /// the router's own preload (its result is the root layout's `data`)
    pub preload: Option<RoutePreload>,
    pub singleFlight: Option<bool>,
    pub transformUrl: Option<Func<dyn Fn(&str) -> String>>,
    /// only anchors with a `link` attribute are the router's
    pub explicitLinks: bool,
    /// where server-function actions post (`"/_server"`): a form under it is the router's
    pub actionBase: Option<String>,
    /// a links plugin: more state on claimed anchors (`pendingLinks`: `data-pending`)
    pub links: Option<crate::claims::LinksPlugin>,
    /// explicit scroll restoration for back/forward navigation (`routers/scrollRestoration`): on by default where
    /// the history is the browser's default one (no `history` given, on the web); natively it is the browser's and
    /// says so
    pub scrollRestoration: Option<bool>,
    /// link preload strategies (`intentPreload(..)`, `tapPreload(..)`, `viewportPreload(..)`, `eagerPreload(..)`):
    /// none by default, so nothing preloads
    pub preloadLinks: Vec<crate::types::LinkPreload>,
}

/// `RouterProps`
#[derive(Clone, Default)]
pub struct RouterProps {
    /// the root layout: `<Router>{props => <Layout>{props.children}</Layout>}</Router>`
    pub children: Option<RouteComponent>,
    /// (a server render outside a request) the page's URL
    pub url: Option<String>,
}

/// `OutputMatch`: `Router.match(url)`'s answer
#[derive(Clone)]
pub struct OutputMatch { pub path: String, pub pattern: String, pub r#match: String, pub params: Params, pub info: Option<Value> }

/// `RouterInstance`: the router's component, its routes and config, and matching without rendering
#[derive(Clone)]
pub struct RouterInstance {
    pub component: Func<dyn Fn(RouterProps) -> R<Value>>,
    pub config: RouterConfig,
    /// `match(url)`: the routes a URL matches, outermost first
    pub r#match: Func<dyn Fn(&str) -> R<Vec<OutputMatch>>>,
    /// the typed paths' root node (`routes!` builds its typed constructors on it); `Router.paths`
    pub paths: crate::paths::Path,
}

// The URL a server render is for: lazuli-server sets it for the request (the TS's request event); the provider's
// `url` prop is the fallback for renders outside a request
port::thread_local! { static REQUEST_URL: RefCell<Option<String>> = const { RefCell::new(None) }; }
/// (a server rendering a request) the request's URL, which the router renders
pub fn set_request_url(url: Option<String>) { REQUEST_URL.with(|u| *u.borrow_mut() = url) }
fn serverPage(url: Option<&str>) -> R<Option<URL>> {
    let source = REQUEST_URL.with(|u| u.borrow().clone()).or(url.map(String::from));
    source.map(|s| URL::new(&s, Some(mockBase))).transpose()
}

port::thread_local! { static WRITE_ID: Cell<u64> = const { Cell::new(0) }; }
fn nextId() -> u64 { WRITE_ID.with(|w| { w.set(w.get() + 1); w.get() }) }

#[derive(Clone)]
struct Change(LocationChange);
#[cfg(not(limonite))]
impl port::Trace for Change { fn trace(&self, t: &mut gcmodule::Tracer) { self.0.trace(t) } fn is_type_tracked() -> bool { true } }

/// `createIntegration(history, match)`: the location signal over a history. A navigation write is committed to the
/// history when the transition that carries it lands (`onSettled`).
fn createIntegration(history: RouterHistory) -> R<RouterIntegration> {
    let committing = Rc::new(Cell::new(false));
    // Writes whose transition has landed (see `RouterIntegration.settled`).
    let settled: Rc<RefCell<HashSet<u64>>> = Rc::new(RefCell::new(HashSet::new()));
    let wrap = |value: HistoryValue| match value { HistoryValue::Path(p) => LocationChange { value: p, ..Default::default() }, HistoryValue::Change(c) => c };
    let equals: lazuli::signals::core::types::EqualsFn = Func::from_rc(Rc::new(|a: &Value, b: &Value| {
        let (a, b) = (a.get::<Change>().0, b.get::<Change>().0);
        let same_state = match (&a.state, &b.state) { (None, None) => true, (Some(x), Some(y)) => x.same(y), _ => false };
        Ok(a.value == b.value && same_state && a._navigation == b._navigation)
    }));
    let (read, write) = createSignal(Value::new(Change(wrap((history.get)()?))), Some(&NodeOptions { equals: Some(Some(equals)), ownedWrite: true, name: Some("router.location".into()), ..Default::default() }));
    let r1 = read.clone();
    let get: Func<dyn Fn() -> R<LocationChange>> = Func::from_rc(Rc::new(move || Ok(r1.get()?.get::<Change>().0)));

    let (r2, hs, cm, st) = (read.clone(), history.clone(), committing.clone(), settled.clone());
    let set: Func<dyn Fn(LocationWrite) -> R<()>> = Func::from_rc(Rc::new(move |next: LocationWrite| {
        // What the write resolved to, or None when there was nothing to write (see `resolveLocationWrite`).
        let written: Rc<RefCell<Option<LocationChange>>> = Rc::new(RefCell::new(None));
        let (w2, n2) = (written.clone(), next.clone());
        // The functional updater is the one channel that serves an unflushed write of this same tick (A28): the
        // destination composes on it and the no-op rule compares against it.
        write(WriteArg::Update(Func::from_rc(Rc::new(move |headed: Value| {
            let h = headed.get::<Change>().0;
            match resolveLocationWrite(&h, &n2)? {
                Some(mut c) => { c._id = Some(nextId()); *w2.borrow_mut() = Some(c.clone()); Ok(Value::new(Change(c))) }
                None => { *w2.borrow_mut() = None; Ok(headed) }
            }
        }))))?;
        let w = written.borrow().clone();
        if let Some(next) = w.filter(|w| w._navigation.is_some()) {
            // Register out of band so a destination error boundary replacing the Router subtree cannot suppress the
            // winning history commit. The settle is tied to the transition carrying the write.
            let (r3, hs2, cm2, st2) = (r2.clone(), hs.clone(), cm.clone(), st.clone());
            runWithOwner(None, || onSettled(Func::from_rc(Rc::new(move || {
                st2.borrow_mut().insert(next._id.unwrap_or(0));
                let current = untrack(|| r3.get(), None)?.get::<Change>().0;
                if next._navigation.unwrap_or(0.0) < 0.0 || current._id != next._id { return Ok(None) }
                cm2.set(true);
                let r = (hs2.set)(&next);
                cm2.set(false);
                r.map(|_| None)
            }))))?;
        }
        Ok(())
    }));

    if let Some(init) = &history.init {
        let (s2, cm3, hs3) = (set.clone(), committing.clone(), history.clone());
        let stop = init(Func::from_rc(Rc::new(move |value: Option<HistoryValue>| {
            if cm3.get() { return Ok(()) }
            let v = match value { Some(v) => v, None => (hs3.get)()? };
            let c = wrap(v);
            s2(LocationWrite { value: crate::types::WriteValue::Path(c.value), replace: c.replace, scroll: c.scroll, state: c.state, rawPath: c.rawPath, _navigation: Some(-1.0) })
        })))?;
        onCleanup(Func::from_rc(Rc::new(move || stop())))?;
    }

    let st3 = settled.clone();
    Ok(RouterIntegration {
        get, set,
        settled: Some(Func::from_rc(Rc::new(move |w: &LocationChange| w._id.is_some_and(|id| st3.borrow().contains(&id))))),
        utils: history.utils.clone().unwrap_or_default(),
        paramsWrapper: None,
        queryWrapper: None,
    })
}

/// Server default: a static view of the page URL (a server render never navigates)
fn staticIntegration(page: Option<URL>, utils: Option<RouterUtilsPartial>) -> RouterIntegration {
    let obj = Rc::new(RefCell::new(LocationChange { value: page.map(|p| p.pathname() + &p.search()).unwrap_or_default(), ..Default::default() }));
    let (o1, o2) = (obj.clone(), obj);
    RouterIntegration {
        get: Func::from_rc(Rc::new(move || Ok(o1.borrow().clone()))),
        set: Func::from_rc(Rc::new(move |next: LocationWrite| {
            let cur = o2.borrow().clone();
            if let Some(w) = resolveLocationWrite(&cur, &next)? { *o2.borrow_mut() = w }
            Ok(())
        })),
        settled: None,
        utils: utils.unwrap_or_default(),
        paramsWrapper: None,
        queryWrapper: None,
    }
}

/// `createRouter(config)`
pub fn createRouter(config: RouterConfig) -> R<RouterInstance> {
    // a trailing slash (Vite's BASE_URL) would double up when paths are appended
    let basePath = config.base.clone().unwrap_or_default().trim_end_matches('/').to_string();
    // Routes are immutable per instance, so compilation is shared by every mount, request, and `match()` call.
    // (Recompiled when a lazy subtree resolves: lazy subtrees come later.)
    // Recompiled only when a lazy subtree resolves (append-only: resolution, not mutation). Reading the version inside
    // a computation subscribes it; plain calls just see current state.
    let compiled: Rc<RefCell<Option<(u64, Vec<Branch>)>>> = Rc::new(RefCell::new(None));
    let (routes, bp) = (config.routes.clone(), basePath.clone());
    let branches: Func<dyn Fn() -> R<Vec<Branch>>> = Func::from_rc(Rc::new(move || {
        let version = crate::routing::trackLazySubtrees()?;
        if let Some((v, b)) = compiled.borrow().clone() { if v == version { return Ok(b) } }
        let (mut stack, mut out) = (vec![], vec![]);
        createBranches(&routes, &bp, &mut stack, &mut out)?;
        *compiled.borrow_mut() = Some((version, out.clone()));
        Ok(out)
    }));
    let (b1, tu) = (branches.clone(), config.transformUrl.clone());
    let matchPath = Rc::new(move |pathname: &str| -> R<Vec<crate::types::RouteMatch>> {
        let p = match &tu { Some(t) => t(pathname), None => pathname.to_string() };
        getRouteMatches(&b1()?, &p)
    });

    let (cfg, b2) = (config.clone(), branches.clone());
    let RouterComponent: Func<dyn Fn(RouterProps) -> R<Value>> = Func::from_rc(Rc::new(move |props: RouterProps| {
        // One router per app: the session (location, history, delegation, link claims, preloading) has a single
        // owner, and a second instance would fight it.
        if cfg!(debug_assertions) && crate::routing::useOptionalContext(&RouterContextObj()).is_some() {
            lazuli::port::console::warn("Mounting a router inside another router is not supported. Compose route trees in one createRouter config instead.", &[]);
        }
        let root = props.children.clone();
        let mut history = cfg.history.clone();
        let mut restoration = None;
        if !isServer() && cfg.scrollRestoration.unwrap_or(history.is_none() && cfg!(limonite)) {
            let r = super::scrollRestoration::createScrollRestoration(lazuli::view::isHydrating())?;
            let h = match history {
                Some(h) => h,
                #[cfg(limonite)]
                None => super::history::browserHistory()?,
                #[cfg(not(limonite))]
                None => unreachable!("createScrollRestoration refuses natively"),
            };
            history = Some(super::scrollRestoration::withScrollRestoration(h, r.clone()));
            restoration = Some(r);
        }
        let integration = if isServer() {
            staticIntegration(serverPage(props.url.as_deref())?, cfg.history.as_ref().and_then(|h| h.utils.clone()))
        } else {
            let h = match history {
                Some(h) => h,
                #[cfg(limonite)]
                None => super::history::browserHistory()?,
                #[cfg(not(limonite))]
                None => memoryHistory("/").history,
            };
            createIntegration(h)?
        };
        let context: Rc<RefCell<Option<N>>> = Rc::new(RefCell::new(None));
        let c2 = context.clone();
        let routerState: RouterContext = createRouterContext(integration, b2.clone(), Some(Func::from_rc(Rc::new(move || c2.borrow().clone()))), RouterContextOptions {
            base: Some(basePath_of(&cfg)),
            singleFlight: cfg.singleFlight,
            transformUrl: cfg.transformUrl.clone(),
        })?;
        if !isServer() {
            crate::data::events::setupNativeEvents(&cfg.preloadLinks, cfg.explicitLinks, cfg.actionBase.as_deref().unwrap_or("/_server"), &routerState)?;
            crate::claims::setupLinkClaims(&routerState, cfg.explicitLinks, cfg.links.clone())?;
            // (single-flight data: the data layer's, phase 3)
            if let Some(r) = &restoration { (r.create)()? }
        } else if cfg.history.as_ref().and_then(|h| h.utils.as_ref()).and_then(|u| u.renderPath.clone()).is_none() {
            // hash routing renders `#/path` hrefs, which all resolve to the server's one path
            let page = match serverPage(props.url.as_deref())? { Some(p) => p, None => URL::new(mockBase, None)? };
            crate::claims::setupServerLinkClaims(&routerState, cfg.explicitLinks, &page)?;
        }
        // Registered on both sides, outside the client-only branch: an owned onSettled takes a hydration id on the
        // server too, so the ids line up. A no-op when the arrival is left to the browser's native restore.
        onSettled(Func::from_rc(Rc::new(move || { if let Some(r) = &restoration { (r.settled)() } Ok(None) })))?;
        let (rs, rs2, b3, preload) = (routerState.clone(), routerState.clone(), b2.clone(), cfg.preload.clone());
        provide(&RouterContextObj(), Value::new(routerState), move || {
            let (rs3, b4, c3) = (rs2.clone(), b3.clone(), context.clone());
            Root(&rs, root.clone(), preload.clone(), Func::from_rc(Rc::new(move || {
                *c3.borrow_mut() = getOwner();
                Routes(&rs3, b4.clone())
            })))
        })
    }));

    let mp = matchPath.clone();
    let renderPath = config.history.as_ref().and_then(|h| h.utils.as_ref()).and_then(|u| u.renderPath.clone());
    let paths = crate::paths::createPathsProxy(renderPath, &basePath_of(&config));
    Ok(RouterInstance {
        component: RouterComponent,
        paths,
        config,
        r#match: Func::from_rc(Rc::new(move |url: &str| {
            let pathname = URL::new(url, Some(mockBase))?.pathname();
            Ok(mp(&pathname)?.into_iter().map(|m| OutputMatch { path: m.route.originalPath.clone(), pattern: m.route.pattern.clone(), r#match: m.path, params: m.params, info: m.route.info.clone() }).collect())
        })),
    })
}

fn basePath_of(c: &RouterConfig) -> String { c.base.clone().unwrap_or_default().trim_end_matches('/').to_string() }
