//! Port of `src/routing.ts` (Solid Router 2.0.1), in progress: so far the route tables (`createRoutes`,
//! `createBranch`, `createBranches`, `getRouteMatches`, `mergeParams`; phase 1 of PORTING.md). The contexts, hooks,
//! the router and route contexts and the lazy subtrees come with phase 2.
use crate::types::{Branch, Params, RouteChildren, RouteDefinition, RouteDescription, RouteMatch, RoutePath};
use crate::utils::{createMatcher, expandOptionals, joinPaths, scoreRoute};
use lazuli::signals::core::R;
use port::{decode_uri_component, encode_uri_component, Func, RegExp, Thrown, TypeError};
use std::rc::Rc;

// Encodes a static path segment like `encodeURIComponent`, but leaves RFC 3986 pchar characters (sub-delims / ":" /
// "@") literal, matching how browsers report them in `location.pathname`. Non-ASCII characters (eg. CJK paths) are
// still percent-encoded exactly as before, since browsers encode those too.
fn encodeSegment(s: &str) -> String {
    port::thread_local! { static PCHAR: RegExp = RegExp::new("%(2B|40|3A|24|26|2C|3B|3D)", "g").expect("routing.rs: encodeSegment's expression"); }
    PCHAR.with(|re| re.replace_with(&encode_uri_component(s), |m| decode_uri_component(m.as_str()).unwrap_or_else(|_| m.as_str().to_string())))
}

// ---------------------------------------------------------------------------
// Lazy route subtrees
// ---------------------------------------------------------------------------
//
// A `children` thunk (`() => import("./feature/routes")`) is a *boundary*: until it resolves, the compiled tree
// carries a param-less catch-all placeholder branch under the boundary's pattern (splat-scored, so static siblings
// still win). Resolution is append-only and cached per thunk, then a module-level version signal bumps and every
// `branches()` consumer recompiles: matches, params, and route states all react. The placeholder parks the router's
// matches until the table lands, which keeps the enclosing navigation transition pending.

port::thread_local! {
    // (the TS's WeakMap, keyed by the thunk's identity: a JS function's on the web, a Rust function's address)
    static lazyBoundaries: port::Map<Value, port::Obj<crate::types::LazyBoundary>> = port::Map::new();
    static rustLazyBoundaries: RefCell<Vec<(usize, port::Obj<crate::types::LazyBoundary>)>> = const { RefCell::new(vec![]) };
    // Module scope: boundary resolution is global, deterministic state (same thunk -> same routes). The counter is the
    // source of truth; the client mirrors it into a signal for subscription.
    static lazyTreeCounter: Cell<u64> = const { Cell::new(0) };
    static lazyTreeVersion: RefCell<Option<lazuli::signals::signals::Signal>> = const { RefCell::new(None) };
}
fn versionSignal() -> lazuli::signals::signals::Signal {
    lazyTreeVersion.with(|v| v.borrow_mut().get_or_insert_with(|| {
        // (made outside any owner: it outlives every router)
        runWithOwner(None, || Ok(lazuli::signals::signals::createSignal(Value::with_eq(0.0f64), None))).expect("routing.rs: the lazy tree version")
    }).clone())
}

/// Reactive read of the lazy-subtree version: recompile compiled branches when it changes.
pub fn trackLazySubtrees() -> R<u64> {
    if isServer() { return Ok(lazyTreeCounter.with(|c| c.get())) }
    Ok(versionSignal().0.get()?.get::<f64>() as u64)
}

/// Non-reactive read, for cache-busting outside the reactive graph (server collectors).
pub fn peekLazySubtrees() -> u64 { lazyTreeCounter.with(|c| c.get()) }

fn getLazyBoundary(thunk: &crate::types::LazyRouteChildren) -> port::Obj<crate::types::LazyBoundary> {
    let make = || port::Obj::new(crate::types::LazyBoundary { thunk: thunk.clone(), promise: RefCell::new(None), resolved: RefCell::new(None), error: RefCell::new(None), sweep: Cell::new(false) });
    match thunk {
        crate::types::LazyRouteChildren::Value(v) => lazyBoundaries.with(|b| match b.get(v) {
            Some(r) => r,
            None => { let r = make(); b.set(v.clone(), r.clone()); r }
        }),
        crate::types::LazyRouteChildren::Rust(f) => {
            let key = f.addr();
            if let Some(r) = rustLazyBoundaries.with(|b| b.borrow().iter().find(|(k, _)| *k == key).map(|(_, r)| r.clone())) { return r }
            let r = make();
            rustLazyBoundaries.with(|b| b.borrow_mut().push((key, r.clone())));
            r
        }
    }
}

/// What [`resolveLazySubtree`] gives: the routes once they are there, else the load in flight
pub enum LazyResolution { Resolved(Vec<RouteDefinition>), Pending(port::Promise<crate::types::RouteDefs>) }

/// Kicks (or joins) a boundary's resolution. Gives the resolved routes once available, the in-flight promise
/// otherwise.
///
/// Failure contract (as solid's `lazy()`): each client router's async boundary reader retains the rejection as reactive
/// error status. The shared record holds that rejection through the current turn for concurrent readers, then clears
/// so a later tracked retry starts a fresh import. Commit is always async, even for thunks returning arrays, so the
/// version bump never writes a signal from inside a render computation.
pub fn resolveLazySubtree(record: &port::Obj<crate::types::LazyBoundary>) -> R<LazyResolution> {
    if let Some(r) = record.resolved.borrow().clone() { return Ok(LazyResolution::Resolved(r)) }
    if let Some(e) = record.error.borrow().clone() {
        if !record.sweep.get() {
            record.sweep.set(true);
            let r = record.clone();
            port::queue_microtask(move || { *r.error.borrow_mut() = None; r.sweep.set(false); });
        }
        return Err(e);
    }
    if let Some(p) = record.promise.borrow().clone() { return Ok(LazyResolution::Pending(p)) }
    let (r1, r2) = (record.clone(), record.clone());
    let p = record.thunk.load()?.then(
        move |defs: crate::types::RouteDefs| {
            *r1.resolved.borrow_mut() = Some(defs.0.clone());
            let n = lazyTreeCounter.with(|c| { c.set(c.get() + 1); c.get() });
            if !isServer() { let _ = (versionSignal().1)(lazuli::signals::core::types::WriteArg::Value(Value::with_eq(n as f64))); }
            Ok(port::Next::Value(defs))
        },
        move |e: port::Thrown| {
            if !isServer() {
                *r2.error.borrow_mut() = Some(e.clone());
                r2.sweep.set(true);
                // Existing per-router async readers retain the rejection in their reactive error status. Hold the
                // shared record through this turn so concurrent readers receive the same failure, then permit remounts
                // and boundary resets to create a fresh import attempt.
                let r3 = r2.clone();
                port::queue_microtask(move || { *r3.error.borrow_mut() = None; r3.sweep.set(false); });
            }
            *r2.promise.borrow_mut() = None;
            Err(e)
        },
    );
    *record.promise.borrow_mut() = Some(p.clone());
    Ok(LazyResolution::Pending(p))
}

/// The unresolved boundaries in a match chain. Rendering gates on these (the route-states memo suspends until they
/// land) and a server's collector awaits them before its preload pass.
pub fn unresolvedLazyMatches(matches: &[RouteMatch]) -> Vec<port::Obj<crate::types::LazyBoundary>> {
    matches.iter().filter_map(|m| m.route.lazy.clone()).filter(|l| l.resolved.borrow().is_none()).collect()
}

fn createLazyPlaceholder(pattern: &str, record: &port::Obj<crate::types::LazyBoundary>) -> RouteDescription {
    // The placeholder never renders and needs no component: `matches` parks on unresolved boundaries before route
    // contexts are created (kicking the resolver as it does), and the version bump swaps in the real routes.
    // `path + "/*"` with no splat name matches the boundary itself and everything beneath it without recording a
    // param (createMatcher skips empty splat names).
    let placeholderPattern = format!("{pattern}/*");
    RouteDescription {
        key: Value::keyed(record.clone()),
        originalPath: "*".into(),
        matcher: createMatcher(&placeholderPattern, None, None),
        pattern: placeholderPattern,
        component: None,
        preload: None,
        matchFilters: None,
        info: None,
        lazy: Some(record.clone()),
        search: None,
    }
}

/// `createRoutes(routeDef, base = "")`: a route for each path the definition's patterns stand for
pub fn createRoutes(routeDef: &RouteDefinition, base: &str) -> R<Vec<RouteDescription>> {
    let isLeaf = match &routeDef.children { None => true, Some(RouteChildren::Many(c)) => c.is_empty(), Some(_) => false };

    // (`routeDef.path` undefined: the TS fails in `expandOptionals(undefined)`; createBranches sets it to "" first)
    let paths: Vec<String> = match &routeDef.path {
        Some(RoutePath::One(p)) => vec![p.clone()],
        Some(RoutePath::Many(ps)) => ps.clone(),
        None => return Err(Thrown::new(TypeError("Cannot read properties of undefined (reading 'replace')".into()))),
    };
    let mut acc = vec![];
    for originalPath in paths {
        for expandedPath in expandOptionals(&originalPath) {
            let path = joinPaths(base, &expandedPath);
            let pattern = if isLeaf { path } else { path.split("/*").next().unwrap_or_default().to_string() };
            let pattern = pattern.split('/').map(|s| if s.starts_with(':') || s.starts_with('*') { s.to_string() } else { encodeSegment(s) }).collect::<Vec<_>>().join("/");
            acc.push(RouteDescription {
                key: routeDef.key.clone(),
                component: routeDef.component.clone(),
                preload: routeDef.preload.clone(),
                info: routeDef.info.clone(),
                originalPath: originalPath.clone(),
                matcher: createMatcher(&pattern, Some(!isLeaf), routeDef.matchFilters.clone()),
                pattern,
                // (the TS's routes carry no `matchFilters`: they are the matcher's)
                matchFilters: None,
                lazy: None,
                search: routeDef.search.clone(),
            });
        }
    }
    Ok(acc)
}

/// `createBranch(routes, index = 0)`
pub fn createBranch(routes: Vec<RouteDescription>, index: usize) -> Branch {
    let score = routes.last().map(scoreRoute).unwrap_or(0) * 10000 - index as i64;
    let rs = routes.clone();
    Branch {
        routes,
        score,
        matcher: Func::from_rc(Rc::new(move |location: &str| -> R<Option<Vec<RouteMatch>>> {
            let mut matches: Vec<RouteMatch> = vec![];
            for route in rs.iter().rev() {
                let Some(m) = (route.matcher)(location)? else { return Ok(None) };
                matches.insert(0, RouteMatch { params: m.params, path: m.path, route: route.clone() });
            }
            Ok(Some(matches))
        })),
    }
}

/// `createBranches(routeDef, base = "", stack = [], branches = [])`: every route's chain from the root, best first
pub fn createBranches(routeDefs: &[RouteDefinition], base: &str, stack: &mut Vec<RouteDescription>, branches: &mut Vec<Branch>) -> R<()> {
    for def in routeDefs {
        // absent and explicitly `undefined` paths are the same pathless route (the TS sets `def.path = ""`: the JS
        // edge writes it back to the JS object)
        let def = if def.path.is_none() { RouteDefinition { path: Some(RoutePath::One(String::new())), ..def.clone() } } else { def.clone() };
        let routes = createRoutes(&def, base)?;
        for route in routes {
            stack.push(route.clone());
            let children: Option<Vec<RouteDefinition>> = match &def.children {
                Some(RouteChildren::Lazy(thunk)) => {
                    let record = getLazyBoundary(thunk);
                    let resolved = record.resolved.borrow().clone();
                    match resolved {
                        Some(r) => if r.is_empty() { None } else { Some(r) },
                        None => {
                            // unresolved boundary: a catch-all placeholder holds its ground
                            stack.push(createLazyPlaceholder(&route.pattern, &record));
                            let b = createBranch(stack.clone(), branches.len());
                            branches.push(b);
                            stack.pop();
                            stack.pop();
                            continue;
                        }
                    }
                }
                Some(RouteChildren::One(c)) => Some(vec![(**c).clone()]),
                Some(RouteChildren::Many(c)) if !c.is_empty() => Some(c.clone()),
                _ => None,
            };
            match children {
                Some(children) => createBranches(&children, &route.pattern, stack, branches)?,
                None => { let branch = createBranch(stack.clone(), branches.len()); branches.push(branch) }
            }
            stack.pop();
        }
    }
    // Stack will be empty on final return
    if stack.is_empty() { branches.sort_by(|a, b| b.score.cmp(&a.score)) }
    Ok(())
}

/// `getRouteMatches(branches, location)`: the first branch's matches, or none
pub fn getRouteMatches(branches: &[Branch], location: &str) -> R<Vec<RouteMatch>> {
    for b in branches {
        if let Some(m) = (b.matcher)(location)? { return Ok(m) }
    }
    Ok(vec![])
}

/// `mergeParams(matches)`: every match's params, later ones over earlier
pub fn mergeParams(matches: &[RouteMatch]) -> Params {
    let params = Params::new();
    for m in matches { m.params.for_each(|k, v| params.set(k, v)) }
    params
}

// ===========================================================================
// The router's core (phase 2a): contexts, hooks, the location, navigation, route contexts
// ===========================================================================

use crate::types::{Intent, Location, LocationChange, LocationWrite, MatchFilters as Filters, NavigateOptions, NavigateTo, Navigator, PathMatch, RouteContext, RoutePreloadArgs, RouteSectionProps, RouterIntegration, SetSearchParams, StringAccessor, WriteValue};
use crate::utils::{createMemoObject, extractSearchParams, invariant, isServer, isUnderBase, linkMatcher, mergeSearchString, mockBase, resolvePath};
use lazuli::signals::core::context::{createContext, getContext, Context};
use lazuli::signals::core::core::{runWithOwner, untrack};
use lazuli::signals::core::owner::getOwner;
use lazuli::signals::core::types::{NodeOptions, N};
use lazuli::signals::signals::createMemo;
use port::{Object, PropertyKey, Value, URL};
use std::cell::{Cell, RefCell};

const MAX_REDIRECTS: f64 = 100.0;

/// Resolves a write against `headed`, the location the router is heading to: the integration's current value as its
/// functional updater serves it, an unflushed write of this same tick included. `None` means nothing to write: the
/// composer declined, or the router is already heading there (same `value` and `state`). The one place the no-op rule
/// lives, for every integration (see `LocationWrite`).
pub fn resolveLocationWrite(headed: &LocationChange, next: &LocationWrite) -> R<Option<LocationChange>> {
    let value = match &next.value { WriteValue::Path(p) => Some(p.clone()), WriteValue::Compose(f) => f(headed)? };
    let Some(value) = value else { return Ok(None) };
    let same_state = match (&next.state, &headed.state) { (None, None) => true, (Some(a), Some(b)) => a.same(b), _ => false };
    if value == headed.value && same_state { return Ok(None) }
    Ok(Some(LocationChange { value, replace: next.replace, scroll: next.scroll, state: next.state.clone(), rawPath: next.rawPath.clone(), _navigation: next._navigation, _id: None }))
}

port::thread_local! {
    static ROUTER_CONTEXT: Context = createContext(None, Some("RouterContext".into()));
    static ROUTE_CONTEXT: Context = createContext(None, Some("RouteContext".into()));
}
/// Consider this API opaque and internal. It is likely to change in the future.
pub fn RouterContextObj() -> Context { ROUTER_CONTEXT.with(Clone::clone) }
pub fn RouteContextObj() -> Context { ROUTE_CONTEXT.with(Clone::clone) }

/// `useOptionalContext(context)`: the context's value, `None` where it has none (where `useContext` throws)
pub fn useOptionalContext(context: &Context) -> Option<Value> {
    match getContext(context, getOwner()) { Ok(v) if !v.is_undefined() => Some(v), _ => None }
}

/// `useRouter()`
pub fn useRouter() -> R<RouterContext> {
    let v = invariant(useOptionalContext(&RouterContextObj()), "<A> and 'use' router primitives can be only used inside a Route.")?;
    Ok(v.get::<RouterContext>())
}

/// Whether the component is rendered under a router. Unlike the other router primitives, it doesn't throw outside
/// one. Like them, it reads from the reactive owner, so call it during component setup, not from an event handler.
pub fn useInRouter() -> R<bool> {
    // no owner: throw like the other primitives rather than report "no router"
    if getOwner().is_none() { useRouter()?; }
    Ok(useOptionalContext(&RouterContextObj()).is_some())
}

port::thread_local! { static TempRoute: RefCell<Option<RouteContext>> = const { RefCell::new(None) }; }
/// `useRoute()`
pub fn useRoute() -> R<RouteContext> {
    if let Some(r) = TempRoute.with(|t| t.borrow().clone()) { return Ok(r) }
    if let Some(v) = useOptionalContext(&RouteContextObj()) { return Ok(v.get::<RouteContext>()) }
    Ok(useRouter()?.base)
}

fn string_memo(f: impl Fn() -> R<String> + 'static) -> R<StringAccessor> {
    let m = createMemo(Func::from_rc(Rc::new(move |_| Ok(Value::with_eq(f()?)))), None)?;
    Ok(Func::from_rc(Rc::new(move || Ok(m.get()?.get::<String>()))))
}

/// `useResolvedPath(path)`
pub fn useResolvedPath(path: StringAccessor) -> R<Func<dyn Fn() -> R<Option<String>>>> {
    let route = useRoute()?;
    let m = createMemo(Func::from_rc(Rc::new(move |_| Ok(match (route.resolvePath)(&path()?)? { Some(p) => Value::with_eq(p), None => Value::undefined() }))), None)?;
    Ok(Func::from_rc(Rc::new(move || { let v = m.get()?; Ok(if v.is_undefined() { None } else { Some(v.get::<String>()) }) })))
}

/// `useHref(to)`
pub fn useHref(to: Func<dyn Fn() -> R<Option<String>>>) -> R<Func<dyn Fn() -> R<Option<String>>>> {
    let router = useRouter()?;
    let m = createMemo(Func::from_rc(Rc::new(move |_| Ok(match to()? { Some(t) => Value::with_eq((router.renderPath)(&t)), None => Value::undefined() }))), None)?;
    Ok(Func::from_rc(Rc::new(move || { let v = m.get()?; Ok(if v.is_undefined() { None } else { Some(v.get::<String>()) }) })))
}

/// `useNavigate()`: the method to navigate with, resolving against the current route
pub fn useNavigate() -> R<Navigator> { (useRouter()?.navigatorFactory)(None) }

/// `useLocation()`: the reactive location
pub fn useLocation() -> R<Location> { Ok(useRouter()?.location) }

/// `useIsRouting()`: whether a navigation is in flight (pending.rs)
pub fn useIsRouting() -> R<Func<dyn Fn() -> R<bool>>> { crate::pending::routingState(&useRouter()?) }

/// `useMatch(path, matchFilters?)`: a memo of the location's match against `path`'s patterns
pub fn useMatch(path: StringAccessor, matchFilters: Option<Filters>) -> R<Func<dyn Fn() -> R<Option<PathMatch>>>> {
    let location = useLocation()?;
    let matchers = createMemo(Func::from_rc(Rc::new(move |_| {
        let ms: Vec<crate::types::Matcher> = expandOptionals(&path()?).iter().map(|p| createMatcher(p, None, matchFilters.clone())).collect();
        Ok(Value::new(Matchers(ms)))
    })), None)?;
    let m = createMemo(Func::from_rc(Rc::new(move |_| {
        for matcher in matchers.get()?.get::<Matchers>().0 {
            if let Some(m) = matcher(&location.pathname()?)? { return Ok(Value::new(m)) }
        }
        Ok(Value::undefined())
    })), None)?;
    Ok(Func::from_rc(Rc::new(move || { let v = m.get()?; Ok(if v.is_undefined() { None } else { Some(v.get::<PathMatch>()) }) })))
}
#[derive(Clone)]
struct Matchers(Vec<crate::types::Matcher>);
#[cfg(not(limonite))]
impl port::Trace for Matchers { fn trace(&self, t: &mut gcmodule::Tracer) { self.0.trace(t) } fn is_type_tracked() -> bool { true } }

/// `useRouteMatches()`: the router's matches for the current location, outermost first (a copy)
pub fn useRouteMatches() -> R<Func<dyn Fn() -> R<Vec<RouteMatch>>>> {
    let router = useRouter()?;
    Ok(Func::from_rc(Rc::new(move || (router.matches)())))
}

/// `useParams()`: the current route's params (an object whose every key is a memo)
pub fn useParams() -> R<Object> { Ok(useRoute()?.params) }

/// What `useSearchParams` sets with: `(params, options?)`
pub type SetSearchParamsFn = Func<dyn Fn(SetSearchParams, Option<NavigateOptions>) -> R<()>>;

/// `useSearchParams(path?)`: the location's query (an object of memos) and its setter. The setter merges onto the
/// location the router is heading to, inside the write, so two calls in one tick both apply. Passing a paths node opts
/// into schema parsing: the node is a reference (its type, in TypeScript and with `routes!`); the schemas that run are
/// the matched routes' (root to leaf), whose outputs merge over the raw query. A schema that reports issues is
/// skipped, leaving the raw values: search strings are user input, so defaults belong in the schema.
pub fn useSearchParams(path: Option<&crate::paths::Path>) -> R<(Object, SetSearchParamsFn)> {
    let router = useRouter()?;
    let navigate = (router.navigatorFactory)(None)?;
    let compose = router.composeFactory.clone();
    let route = useOptionalContext(&RouteContextObj()).map(|v| v.get::<RouteContext>());
    let set: SetSearchParamsFn = Func::from_rc(Rc::new(move |params: SetSearchParams, options: Option<NavigateOptions>| {
        let _ = &navigate;
        let build: Func<dyn Fn(&LocationChange) -> R<String>> = Func::from_rc(Rc::new(move |headed: &LocationChange| {
            let base = if headed.value.starts_with('/') { format!("{mockBase}{}", headed.value) } else { headed.value.clone() };
            let url = URL::new(&base, Some(mockBase))?;
            Ok(url.pathname() + &mergeSearchString(&url.search(), &params) + &url.hash())
        }));
        let o = options.unwrap_or_default();
        compose(route.clone(), build, NavigateOptions { scroll: Some(o.scroll.unwrap_or(false)), resolve: Some(o.resolve.unwrap_or(false)), ..o })
    }));
    let query = if path.is_some() {
        let (location, matches) = (router.location.clone(), router.matches.clone());
        let parsed = createMemo(Func::from_rc(Rc::new(move |_| {
            let raw = Object::new();
            for k in location.query.keys()? { raw.set(&k, location.query.get(&k)?)?; }
            let mut result: Option<Object> = None;
            for m in matches()? {
                let Some(schema) = &m.route.search else { continue };
                if let crate::types::StandardSchemaResult::Value(v) = crate::utils::validateSearch(schema, &raw.to_value())? {
                    let r = match &result { Some(r) => r.clone(), None => { let r = Object::new(); for k in raw.keys()? { r.set(&k, raw.get(&k)?)?; } r } };
                    if let Some(o) = Object::from_value(&v) { for k in o.keys()? { r.set(&k, o.get(&k)?)?; } }
                    result = Some(r);
                }
            }
            Ok(result.unwrap_or(raw).to_value())
        })), None)?;
        crate::utils::createMemoObject(Func::from_rc(Rc::new(move || Ok(Object::from_value(&parsed.get()?).unwrap_or_else(Object::new)))))
    } else { router.location.query.clone() };
    Ok((query, set))
}

/// `LinkState`: a link's reactive state
#[derive(Clone)]
pub struct LinkState {
    /// the location's pathname is this link's or under it (the query ignored); a link to the router's root is
    /// exact-only, as is every link with `end`. Styling: `data-active`.
    pub active: Func<dyn Fn() -> R<bool>>,
    /// same pathname and query: `aria-current="page"`
    pub current: Func<dyn Fn() -> R<bool>>,
    /// this link is the target of an in-flight navigation (back/forward excluded)
    pub pending: Func<dyn Fn() -> R<bool>>,
}

/// `useLinkState(href, { end? })`: reactive link state for custom link components
pub fn useLinkState(href: StringAccessor, end: Option<bool>) -> R<LinkState> {
    let router = useRouter()?;
    let location = router.location.clone();
    let to = useResolvedPath(href)?;
    let base = (router.base.path)()?;
    let (loc, b, t) = (location.clone(), base.clone(), to.clone());
    let state = createMemo(Func::from_rc(Rc::new(move |_| {
        let m = linkMatcher(&loc.pathname()?, &loc.search()?, &b, end);
        let s = m(t()?.as_deref(), None);
        Ok(Value::new((s.active, s.current)))
    })), None)?;
    let (s1, s2, s3) = (state.clone(), state.clone(), state);
    let bool_memo = |f: Rc<dyn Fn() -> R<bool>>| -> R<Func<dyn Fn() -> R<bool>>> {
        let m = createMemo(Func::from_rc(Rc::new(move |_| Ok(Value::with_eq(f()?)))), None)?;
        Ok(Func::from_rc(Rc::new(move || Ok(m.get()?.get::<bool>()))))
    };
    let r2 = router.clone();
    Ok(LinkState {
        active: bool_memo(Rc::new(move || Ok(s1.get()?.get::<(bool, bool)>().0)))?,
        current: bool_memo(Rc::new(move || Ok(s2.get()?.get::<(bool, bool)>().1)))?,
        // match the in-flight target explicitly (rather than active-while-routing) so the answer is the same from pure
        // reads and from effects, which observe the committed location during a transition
        pending: bool_memo(Rc::new(move || {
            s3.get()?; // location dependency: mid-flight target swaps recompute
            crate::pending::linkPending(&r2, to()?.as_deref(), &base, end)
        }))?,
    })
}

// Encodes ... (encodeSegment, above)

/// `createLocation(path, state, queryWrapper?)`: the location, each part a memo
fn createLocation(path: StringAccessor, state: Func<dyn Fn() -> R<Value>>, queryWrapper: Option<Func<dyn Fn(Func<dyn Fn() -> R<Object>>) -> R<Object>>>) -> R<Location> {
    // (the URL's href: equal hrefs are the same URL, the TS's `equals`)
    let url = createMemo(Func::from_rc(Rc::new(move |prev: Option<Value>| {
        let path_ = path()?;
        // anchor rooted paths against the origin explicitly - a path with doubled leading slashes would otherwise
        // parse as protocol-relative
        let input = if path_.starts_with('/') { format!("{mockBase}{path_}") } else { path_.clone() };
        Ok(match URL::new(&input, Some(mockBase)) {
            Ok(u) => Value::with_eq(u.href()),
            Err(_) => prev.unwrap_or_else(|| Value::with_eq(format!("{mockBase}/"))),
        })
    })), Some(&NodeOptions { name: Some("router.url".into()), ..Default::default() }))?;
    let part = |f: fn(&URL) -> String| -> R<StringAccessor> {
        let u = url.clone();
        string_memo(move || Ok(f(&URL::new(&u.get()?.get::<String>(), None)?)))
    };
    let pathname = part(|u| u.pathname())?;
    let search = part(|u| u.search())?;
    let hash = part(|u| u.hash())?;
    // Pathname and hash changes do not affect the query.
    let s = search.clone();
    let queryFn: Func<dyn Fn() -> R<Object>> = {
        let q = createMemo(Func::from_rc(Rc::new(move |_| Ok(searchObject(&extractSearchParams(&URL::new(&s()?, Some(mockBase))?)).to_value()))), None)?;
        Func::from_rc(Rc::new(move || Object::from_value(&q.get()?).ok_or_else(|| port::Thrown::new(port::TypeError("the query is an object".into())))))
    };
    let query = match queryWrapper { Some(w) => w(queryFn)?, None => createMemoObject(queryFn) };
    Ok(Location { pathname, search, hash, state, query })
}

/// Search params as the TS's plain object: a key given once is a string, several times an array
pub fn searchObject(params: &crate::types::SearchParams) -> Object {
    let o = Object::new();
    params.for_each(|k, v| {
        let value = match v {
            crate::types::SearchValue::One(s) => Value::with_eq(s),
            crate::types::SearchValue::Many(all) => {
                let a = Object::new_array();
                for (i, s) in all.into_iter().enumerate() { let _ = a.set(&PropertyKey::index(i as u32), Value::with_eq(s)); }
                a.to_value()
            }
        };
        let _ = o.set(&PropertyKey::str(&k), value);
    });
    o
}

/// Params as a plain object
pub fn paramsObjectOf(p: &Params) -> Object { paramsObject(p) }

/// Params as a plain object (what a memo object reads from)
fn paramsObject(p: &Params) -> Object {
    let o = Object::new();
    p.for_each(|k, v| { let _ = o.set(&PropertyKey::str(&k), Value::with_eq(v)); });
    o
}

port::thread_local! {
    static preloadIntent: Cell<Option<Intent>> = const { Cell::new(None) };
    static inPreloadFn: Cell<bool> = const { Cell::new(false) };
}
/// `getIntent()`
pub fn getIntent() -> R<Option<Intent>> {
    if let Some(i) = preloadIntent.with(|p| p.get()) { return Ok(Some(i)) }
    match useOptionalContext(&RouterContextObj()) { Some(r) => (r.get::<RouterContext>().intent)(), None => Ok(None) }
}
/// `setPreloadIntent(intent)`: and the previous one
pub fn setPreloadIntent(intent: Option<Intent>) -> Option<Intent> { preloadIntent.with(|p| p.replace(intent)) }
pub fn getInPreloadFn() -> bool { inPreloadFn.with(|p| p.get()) }
pub fn setInPreloadFn(value: bool) { inPreloadFn.with(|p| p.set(value)) }

/// `RouterContext`
#[derive(Clone)]
pub struct RouterContext {
    pub base: RouteContext,
    pub location: Location,
    pub params: Object,
    pub wrapParams: Func<dyn Fn(Func<dyn Fn() -> R<Params>>) -> R<Object>>,
    /// `navigatorFactory(route?)`
    pub navigatorFactory: Func<dyn Fn(Option<RouteContext>) -> R<Navigator>>,
    /// (internal) the navigator `useSearchParams` builds on: a target composed on the location the router heads to
    pub composeFactory: Func<dyn Fn(Option<RouteContext>, Func<dyn Fn(&LocationChange) -> R<String>>, NavigateOptions) -> R<()>>,
    /// (internal) intent of the in-flight canonical location transition
    pub intent: Func<dyn Fn() -> R<Option<Intent>>>,
    /// (internal) the integration's location signal: the last flushed write
    pub _source: Func<dyn Fn() -> R<LocationChange>>,
    /// (internal) the owner the router's own computations live under
    pub _owner: Option<N>,
    /// (internal) the owner route components and their `preload` functions run under
    pub _routeOwner: Option<Func<dyn Fn() -> Option<N>>>,
    /// (internal) route matches for a pathname, after `transformUrl`
    pub _match: Func<dyn Fn(&str) -> R<Vec<RouteMatch>>>,
    pub matches: Func<dyn Fn() -> R<Vec<RouteMatch>>>,
    pub renderPath: Func<dyn Fn(&str) -> String>,
    pub parsePath: Func<dyn Fn(&str) -> R<String>>,
    pub beforeLeave: crate::types::BeforeLeaveSlot,
    pub singleFlight: bool,
    /// `submissions`: the settled actions' records ([`crate::types::Submission`]s, in a `port::Array<Value>`), a
    /// signal made on first read
    pub submissions: Func<dyn Fn() -> R<lazuli::signals::signals::Signal>>,
}
#[cfg(not(limonite))]
impl port::Trace for RouterContext {
    fn trace(&self, t: &mut gcmodule::Tracer) {
        self.base.trace(t); self.location.trace(t); self.params.trace(t); self.wrapParams.trace(t); self.navigatorFactory.trace(t);
        self.composeFactory.trace(t); self.intent.trace(t); self._source.trace(t); self._owner.trace(t); self._match.trace(t); self.matches.trace(t);
        self.submissions.trace(t);
    }
    fn is_type_tracked() -> bool { true }
}

/// `createRouterContext`'s options
#[derive(Clone, Default)]
pub struct RouterContextOptions {
    pub base: Option<String>,
    pub singleFlight: Option<bool>,
    pub transformUrl: Option<Func<dyn Fn(&str) -> String>>,
}

/// How the router leaves the app for a path outside its base: on the web, the browser loads it
pub(crate) fn leaveApp(href: &str) -> R<()> {
    #[cfg(limonite)]
    {
        #[allow(improper_ctypes)]
        unsafe extern "C" { #[link_name = "js:= (globalThis.location.href = $0, undefined)"] fn assign(h: &str); }
        unsafe { assign(href) }
        Ok(())
    }
    #[cfg(not(limonite))]
    Err(port::Thrown::new(port::TypeError(format!("lazuli-router: '{href}' is outside the app's base, a page of its own: a native app has no browser to load it in"))))
}

/// The response a server render writes a redirect into (`302` and `Location`): lazuli-server installs it
pub type ServerRedirect = Rc<dyn Fn(&str) -> R<()>>;
port::thread_local! { static SERVER_REDIRECT: RefCell<Option<ServerRedirect>> = const { RefCell::new(None) }; }
/// (a server rendering a request) where a navigation during the render is recorded as the response's redirect
pub fn set_server_redirect(f: Option<ServerRedirect>) { SERVER_REDIRECT.with(|s| *s.borrow_mut() = f) }

/// `createRouterContext(integration, branches, getContext?, options)`
pub fn createRouterContext(integration: RouterIntegration, branches: Func<dyn Fn() -> R<Vec<Branch>>>, getContext: Option<Func<dyn Fn() -> Option<N>>>, options: RouterContextOptions) -> R<RouterContext> {
    let submissions: Rc<RefCell<Option<lazuli::signals::signals::Signal>>> = Rc::new(RefCell::new(None));
    let RouterIntegration { get: source, set: setSource, settled, utils, paramsWrapper, queryWrapper } = integration;
    // Settled submissions belong to the page that made them: every client location write (navigate, redirect hop,
    // back/forward) clears them in the write's own tick, so the clear commits with that navigation and the old page
    // keeps showing them while it is pending. An action that navigates still shows its outcome: its record is added at
    // its transition's commit, after the clear its navigation carried.
    let setSource: Func<dyn Fn(LocationWrite) -> R<()>> = if isServer() { setSource } else {
        let (write, subs) = (setSource, submissions.clone());
        Func::from_rc(Rc::new(move |next: LocationWrite| {
            let s = subs.borrow().clone();
            if let Some(s) = s { (s.1)(lazuli::signals::core::types::WriteArg::Value(Value::new(port::Array::<Value>::new())))?; }
            write(next)
        }))
    };
    let parsePath: Func<dyn Fn(&str) -> R<String>> = utils.parsePath.clone().unwrap_or_else(|| Func::from_rc(Rc::new(|p: &str| Ok(p.to_string()))));
    let renderPath: Func<dyn Fn(&str) -> String> = utils.renderPath.clone().unwrap_or_else(|| Func::from_rc(Rc::new(|p: &str| p.to_string())));
    // An empty slot until `useBeforeLeave` installs the guard on first use.
    let beforeLeave = utils.beforeLeave.clone().unwrap_or_else(|| Rc::new(RefCell::new(None)));

    let basePath = resolvePath("", options.base.as_deref().unwrap_or(""), None);
    let initialSource = untrack(|| source(), None)?;
    let Some(basePath) = basePath else {
        return Err(port::Thrown::new(lazuli::signals::core::error::JsError("undefined is not a valid base path".into())));
    };
    if !basePath.is_empty() && initialSource.value.is_empty() {
        setSource(LocationWrite { value: WriteValue::Path(basePath.clone()), replace: Some(true), scroll: Some(false), state: None, rawPath: None, _navigation: if isServer() { None } else { Some(1.0) } })?;
    }

    // The flushed world (what `latest(source)` answers) as the location's own memo sees it: it recomputes under the
    // transition that carries a write, never for a write of this same tick (A28).
    let flushed = Rc::new(RefCell::new(initialSource));
    let (src1, src2, fl) = (source.clone(), source.clone(), flushed.clone());
    let location = createLocation(
        Func::from_rc(Rc::new(move || { let s = src1()?; let v = s.value.clone(); *fl.borrow_mut() = s; Ok(v) })),
        Func::from_rc(Rc::new(move || Ok(src2()?.state.unwrap_or_else(Value::undefined)))),
        queryWrapper,
    )?;
    // (the flash cookie, consumed eagerly on a server: the data layer's, phase 3)

    let routerOwner = getOwner();

    let transformUrl = options.transformUrl.clone();
    let br = branches.clone();
    let matchPath: Func<dyn Fn(&str) -> R<Vec<RouteMatch>>> = Func::from_rc(Rc::new(move |pathname: &str| {
        let p = match &transformUrl { Some(t) => t(pathname), None => pathname.to_string() };
        getRouteMatches(&br()?, &p)
    }));

    // NotReadyError's source must be a reactive async node, not the raw promise: one reader per boundary for this
    // router's owner, so rejection is delivered through the graph's error channel and resolution wakes the parked
    // matches computation. `transparent`: the reader exists on the client only.
    let lazyReaders: port::Map<port::Obj<crate::types::LazyBoundary>, lazuli::signals::signals::SourceAccessor> = port::Map::new();
    let ro = routerOwner.clone();
    let readLazySubtree = Rc::new(move |record: &port::Obj<crate::types::LazyBoundary>| -> R<()> {
        let existing = lazyReaders.get(record);
        let read = match existing {
            Some(r) => r,
            None => {
                let rec = record.clone();
                let r = runWithOwner(ro.clone(), || createMemo(Func::from_rc(Rc::new(move |_| Ok(match resolveLazySubtree(&rec)? {
                    LazyResolution::Resolved(_) => Value::undefined(),
                    LazyResolution::Pending(p) => Value::new(lazuli::signals::core::r#async::Flight::Promise(p.then_ok(|_| Ok(port::Next::Value(Value::undefined()))))),
                }))), Some(&NodeOptions { transparent: true, name: Some("lazyRoutes".into()), ..Default::default() })))?;
                lazyReaders.set(record.clone(), r.clone());
                r
            }
        };
        read.get().map(|_| ())
    });

    let (mp, loc) = (matchPath.clone(), location.clone());
    let matchesMemo = createMemo(Func::from_rc(Rc::new(move |_| {
        let m = mp(&loc.pathname()?)?;
        // An unresolved lazy subtree parks readers on not-ready semantics: the navigation transition (or the server's
        // stream) holds until the table lands.
        let pending = unresolvedLazyMatches(&m);
        if !pending.is_empty() {
            if isServer() {
                // (the server parks on the boundaries' promises directly: lazuli-server's streaming render, phase 2d)
                for b in &pending { resolveLazySubtree(b)?; }
                return Err(port::Thrown::new(port::TypeError("lazuli-router: a lazy route subtree is not resolved yet, and the server render does not wait for it (phase 2d)".into())));
            }
            for b in &pending { readLazySubtree(b)?; }
        }
        Ok(Value::new(RouteMatches(m)))
    })), Some(&NodeOptions { name: Some("matches".into()), ..Default::default() }))?;
    let matches: Func<dyn Fn() -> R<Vec<RouteMatch>>> = Func::from_rc(Rc::new(move || Ok(matchesMemo.get()?.get::<RouteMatches>().0)));

    let (src3, fl2) = (source.clone(), flushed.clone());
    let headedLocation = Rc::new(move || -> R<LocationChange> { if isServer() { untrack(|| src3(), None) } else { Ok(fl2.borrow().clone()) } });
    // A flushed navigation write whose settle has not run is still in flight.
    let st = settled.clone();
    let unsettled = Rc::new(move |change: &LocationChange| change._navigation.is_some() && st.as_ref().is_some_and(|s| !s(change)));

    let (h1, u1) = (headedLocation.clone(), unsettled.clone());
    let transitionIntent: Func<dyn Fn() -> R<Option<Intent>>> = Func::from_rc(Rc::new(move || {
        let head = h1()?;
        if !u1(&head) { return Ok(None) }
        Ok(match head._navigation { Some(n) if n == -1.0 => Some(Intent::Native), Some(n) if n > 0.0 => Some(Intent::Navigate), _ => None })
    }));

    let m2 = matches.clone();
    let buildParams: Func<dyn Fn() -> R<Params>> = Func::from_rc(Rc::new(move || Ok(mergeParams(&m2()?))));

    let wrapParams: Func<dyn Fn(Func<dyn Fn() -> R<Params>>) -> R<Object>> = match paramsWrapper {
        Some(w) => { let b = branches.clone(); Func::from_rc(Rc::new(move |getParams| w(getParams, b.clone()))) }
        None => Func::from_rc(Rc::new(|getParams: Func<dyn Fn() -> R<Params>>| Ok(createMemoObject(Func::from_rc(Rc::new(move || Ok(paramsObject(&getParams()?)))))))),
    };

    let params = wrapParams(buildParams)?;

    let bp = basePath.clone();
    let bp2 = basePath.clone();
    let baseRoute = RouteContext {
        parent: None,
        child: Rc::new(RefCell::new(None)),
        pattern: basePath.clone(),
        params: params.clone(),
        path: Func::from_rc(Rc::new(move || Ok(bp.clone()))),
        outlet: Func::from_rc(Rc::new(|| Ok(Value::null()))),
        resolvePath: Func::from_rc(Rc::new(move |to: &str| Ok(resolvePath(&bp2, to, None)))),
    };

    // navigateFromRoute(route, to, options), the `compose` form (setSearchParams) included
    let nav = Rc::new({
        let (loc, base, bl, hd, us, ss, pp, bp) = (location.clone(), baseRoute.clone(), beforeLeave.clone(), headedLocation.clone(), unsettled.clone(), setSource.clone(), parsePath.clone(), basePath.clone());
        let _ = base;
        move |route: RouteContext, to: Target, options: Option<NavigateOptions>| -> R<()> {
            // Untrack in case someone navigates in an effect - don't want to track `reference` or route paths
            untrack(|| {
                let to = match to {
                    Target::Delta(d) => {
                        // A delta of 0 means stay at the current location, so it is ignored
                        if d != 0.0 {
                            match &utils.go { Some(go) => go(d)?, None => if cfg!(debug_assertions) { lazuli::port::console::warn("Router integration does not support relative routing", &[]) } }
                        }
                        return Ok(());
                    }
                    t => t,
                };
                let o = options.clone().unwrap_or_default();
                let (replace, resolve, scroll, nextState) = (o.replace.unwrap_or(false), o.resolve.unwrap_or(true), o.scroll.unwrap_or(true), o.state.clone());

                let resolveTarget = |to: &str| -> R<Option<String>> {
                    // Display hrefs can still arrive as plain strings. Under hash mode those start with `#`, a spelling
                    // no logical path uses, so map them back through the integration's parser.
                    let to = if to.starts_with('#') { pp(to)? } else { to.to_string() };
                    // A string means what the same string means as an href. Leading "/" stays base-prefixed; anything
                    // else resolves URL-style against the current location (#502). A cross-origin result falls
                    // through as unroutable.
                    if !resolve {
                        let from = if to.is_empty() || to.starts_with('?') { loc.pathname()? } else { String::new() };
                        return Ok(resolvePath(&from, &to, None));
                    }
                    if to.starts_with('/') { return (route.resolvePath)(&to) }
                    let url = URL::new(&to, Some(&format!("{mockBase}{}{}{}", loc.pathname()?, loc.search()?, loc.hash()?)))?;
                    Ok(if url.origin() == mockBase { Some(url.pathname() + &url.search() + &url.hash()) } else { None })
                };
                let unroutable = |to: &str| port::Thrown::new(lazuli::signals::core::error::JsError(format!("Path '{to}' is not a routable path")));

                // The flushed world: the pending navigation when one is held, else the committed location.
                let headed = hd()?;

                let (compose, resolvedTo): (Option<Func<dyn Fn(&LocationChange) -> R<Option<String>>>>, String) = match to {
                    Target::Compose(build) => {
                        let rt = Rc::new(resolveTarget);
                        let _ = rt;
                        // (resolved again inside the write, against the updater's `headed`)
                        let (b2, loc2, route2, pp2) = (build.clone(), loc.clone(), route.clone(), pp.clone());
                        let c: Func<dyn Fn(&LocationChange) -> R<Option<String>>> = Func::from_rc(Rc::new(move |headed: &LocationChange| {
                            let raw = b2(headed)?;
                            let r = resolveWith(&raw, resolve, &loc2, &route2, &pp2)?;
                            r.map(Some).ok_or_else(|| port::Thrown::new(lazuli::signals::core::error::JsError(format!("Path '{raw}' is not a routable path"))))
                        }));
                        let r = c(&headed)?.unwrap_or_default();
                        (Some(c), r)
                    }
                    Target::Path(p) => (None, resolveTarget(&p)?.ok_or_else(|| unroutable(&p))?),
                    Target::Delta(_) => unreachable!(),
                };

                let navigationDepth = if !isServer() && headed._navigation.is_some_and(|n| n > 0.0) && us(&headed) { headed._navigation.unwrap_or(0.0) } else { 0.0 };
                if navigationDepth >= MAX_REDIRECTS {
                    return Err(port::Thrown::new(lazuli::signals::core::error::JsError("Too many redirects".into())));
                }

                if isServer() {
                    // A server render has no unflushed write: the no-op rule is applied here, before the redirect is
                    // recorded on the response.
                    let same_state = match (&nextState, &headed.state) { (None, None) => true, (Some(a), Some(b)) => a.same(b), _ => false };
                    if resolvedTo == headed.value && same_state { return Ok(()) }
                    match SERVER_REDIRECT.with(|s| s.borrow().clone()) {
                        Some(r) => r(&resolvedTo)?,
                        None => return Err(port::Thrown::new(port::TypeError("lazuli-router: a navigation while rendering on the server is a redirect, and this server records none (set_server_redirect)".into()))),
                    }
                    ss(LocationWrite { value: WriteValue::Path(resolvedTo), replace: Some(replace), scroll: Some(scroll), state: nextState, rawPath: None, _navigation: None })?;
                } else if !isUnderBase(&resolvedTo, &bp) {
                    // a full path outside the base is another document, as for anchors and redirects
                    leaveApp(&resolvedTo)?;
                } else {
                    let allowed = match bl.borrow().clone() { None => true, Some(guard) => guard.confirm(NavigateTo::Path(resolvedTo.clone()), options.clone())? };
                    if allowed {
                        // Heading there already (same value and state) writes nothing: the integration decides that
                        // against the updater's `headed`.
                        let value = match compose { Some(c) => WriteValue::Compose(c), None => WriteValue::Path(resolvedTo) };
                        runWithOwner(None, || ss(LocationWrite {
                            value,
                            state: nextState,
                            replace: Some(if navigationDepth != 0.0 { headed.replace.unwrap_or(false) } else { replace }),
                            scroll: Some(if navigationDepth != 0.0 { headed.scroll.unwrap_or(true) } else { scroll }),
                            rawPath: None,
                            _navigation: Some(navigationDepth + 1.0),
                        }))?;
                    }
                }
                Ok(())
            }, None)
        }
    });

    let (n1, base1) = (nav.clone(), baseRoute.clone());
    let navigatorFactory: Func<dyn Fn(Option<RouteContext>) -> R<Navigator>> = Func::from_rc(Rc::new(move |route: Option<RouteContext>| {
        let route = match route { Some(r) => r, None => useOptionalContext(&RouteContextObj()).map(|v| v.get::<RouteContext>()).unwrap_or_else(|| base1.clone()) };
        let n = n1.clone();
        Ok(Func::from_rc(Rc::new(move |to: NavigateTo, options: Option<NavigateOptions>| n(route.clone(), match to { NavigateTo::Path(p) => Target::Path(p), NavigateTo::Delta(d) => Target::Delta(d) }, options))))
    }));
    let (n2, base2) = (nav, baseRoute.clone());
    let composeFactory: Func<dyn Fn(Option<RouteContext>, Func<dyn Fn(&LocationChange) -> R<String>>, NavigateOptions) -> R<()>> = Func::from_rc(Rc::new(move |route: Option<RouteContext>, build, options| {
        n2(route.unwrap_or_else(|| base2.clone()), Target::Compose(build), Some(options))
    }));

    Ok(RouterContext {
        base: baseRoute,
        location,
        params,
        wrapParams,
        navigatorFactory,
        composeFactory,
        intent: transitionIntent,
        _source: source,
        _owner: routerOwner,
        _routeOwner: getContext,
        _match: matchPath,
        matches,
        renderPath,
        parsePath,
        beforeLeave,
        singleFlight: options.singleFlight.unwrap_or(true),
        // (a server's render starts with the flash a form posted without a script left; a hydrating client with what
        // its page carried)
        submissions: Func::from_rc(Rc::new(move || {
            if let Some(s) = submissions.borrow().clone() { return Ok(s) }
            let s = lazuli::signals::signals::createSignal(Value::new(crate::app::initialSubmissions()), Some(&lazuli::signals::core::types::NodeOptions { ownedWrite: true, ..Default::default() }));
            *submissions.borrow_mut() = Some(s.clone());
            Ok(s)
        })),
    })
}

/// Where a navigation goes: a path, a number of steps, or a target composed on the location the router heads to
enum Target { Path(String), Delta(f64), Compose(Func<dyn Fn(&LocationChange) -> R<String>>) }

/// `resolveTarget` for a composed target, resolved inside the write
fn resolveWith(to: &str, resolve: bool, loc: &Location, route: &RouteContext, parsePath: &Func<dyn Fn(&str) -> R<String>>) -> R<Option<String>> {
    let to = if to.starts_with('#') { parsePath(to)? } else { to.to_string() };
    if !resolve {
        let from = if to.is_empty() || to.starts_with('?') { loc.pathname()? } else { String::new() };
        return Ok(resolvePath(&from, &to, None));
    }
    if to.starts_with('/') { return (route.resolvePath)(&to) }
    let url = URL::new(&to, Some(&format!("{mockBase}{}{}{}", loc.pathname()?, loc.search()?, loc.hash()?)))?;
    Ok(if url.origin() == mockBase { Some(url.pathname() + &url.search() + &url.hash()) } else { None })
}

#[derive(Clone)]
struct RouteMatches(Vec<RouteMatch>);
#[cfg(not(limonite))]
impl port::Trace for RouteMatches { fn trace(&self, t: &mut gcmodule::Tracer) { self.0.trace(t) } fn is_type_tracked() -> bool { true } }

/// `createRouteContext(router, parent, outlet, match, matches = () => [match()])`
pub fn createRouteContext(router: &RouterContext, parent: RouteContext, outlet: Func<dyn Fn() -> R<Value>>, match_: Func<dyn Fn() -> R<RouteMatch>>, matches: Option<Func<dyn Fn() -> R<Vec<RouteMatch>>>>) -> R<RouteContext> {
    let m0 = match_.clone();
    let matches = matches.unwrap_or_else(|| Func::from_rc(Rc::new(move || Ok(vec![m0()?]))));
    let first = match_()?;
    let (pattern, component, preload) = (first.route.pattern.clone(), first.route.component.clone(), first.route.preload.clone());
    let m1 = match_.clone();
    let path = string_memo(move || Ok(m1()?.path))?;
    // Params scoped to this route's lifetime. `matches` is expected to retain its last valid value while this route
    // is being torn down, so outgoing components and preloads never observe another route's params.
    let params = (router.wrapParams)(Func::from_rc(Rc::new(move || Ok(mergeParams(&matches()?)))))?;

    if let Some(c) = &component { c.preload()?; }
    let prevInPreloadFn = getInPreloadFn();
    setInPreloadFn(true);
    let data = match &preload {
        Some(p) => {
            let intent = (router.intent)().map(|i| i.unwrap_or(Intent::Initial));
            let r = intent.and_then(|intent| p.call(&RoutePreloadArgs { params: params.clone(), location: router.location.clone(), intent }));
            setInPreloadFn(prevInPreloadFn);
            r?
        }
        None => { setInPreloadFn(prevInPreloadFn); Value::undefined() }
    };

    let (bpath, p2) = (router.base.path.clone(), path.clone());
    let (prm, loc) = (params.clone(), router.location.clone());
    Ok(RouteContext {
        parent: Some(Rc::new(parent)),
        child: Rc::new(RefCell::new(None)),
        pattern,
        params,
        path,
        outlet: Func::from_rc(Rc::new(move || {
            let Some(component) = &component else { return outlet() };
            // (a `serverRouteComponent()` route: server components are not ported)
            let o = outlet.clone();
            component.call(&RouteSectionProps { params: prm.clone(), location: loc.clone(), data: data.clone(), children: Func::from_rc(Rc::new(move || o())) })
        })),
        resolvePath: Func::from_rc(Rc::new(move |to: &str| Ok(resolvePath(&bpath()?, to, Some(&p2()?))))),
    })
}
