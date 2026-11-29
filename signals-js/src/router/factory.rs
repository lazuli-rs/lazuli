//! `src/routers/factory.tsx`'s exports (`createRouter`) and the hooks of `routing.ts` that need a rendered router
//! (`useNavigate`, `useParams`, `useLocation`, ...). A router's component is a JS function, as the TS's is; its route
//! components and preloads, JS functions, get the TS's JS props through the conversions installed here.
#![allow(improper_ctypes, clashing_extern_declarations)]
use super::lifecycle::{options_of, to_of};
use super::routing::{definition_list, location_js, route_context_js, router_js};
use crate::web::{call0, call1, func, js_fn0, js_fn1, js_fn_args, out, prop, rethrow, truthy, val};
use lazuli_router::routers::factory::{createRouter, RouterConfig, RouterProps};
use lazuli_router::routers::history::RouterHistory;
use lazuli_router::routing as r;
use lazuli_router::types::{set_js_conversions, HistoryValue, JsConversions, LocationChange, RouteComponent, RoutePreload, RoutePreloadArgs, RouteSectionProps, RouterUtilsPartial};
use port::{Func, Value};
use std::rc::Rc;
use wasm_bindgen::prelude::*;

unsafe extern "C" {
    #[link_name = "js:= String($0)"]
    fn to_string(v: &JsValue) -> String;
    #[link_name = "js:= typeof $0 === \"string\""]
    fn is_string(v: &JsValue) -> bool;
    #[link_name = "js:= typeof $0 === \"function\""]
    fn is_function(v: &JsValue) -> bool;
    #[link_name = "js:= ({})"]
    fn new_object() -> JsValue;
    #[link_name = "js:= Promise.resolve($0)"]
    fn promise_resolve(v: &JsValue) -> JsValue;
    #[link_name = "js:= Array.isArray($0)"]
    fn is_array(v: &JsValue) -> bool;
    #[link_name = "js:= ((f) => { const w = globalThis.__lazuliSolidWeb; if (w && !globalThis.__lazuliClaimsBridged) { globalThis.__lazuliClaimsBridged = true; w.registerElementClaim(f); } })($0)"]
    fn bridge_claims(f: &JsValue);
    #[link_name = "js:= $0 !== undefined && $0 === globalThis.__lazuliPendingLinks"]
    fn is_pending_links(v: &JsValue) -> bool;
    #[link_name = "js:= (globalThis.__lazuliPendingLinks ??= Object.assign(() => { throw new Error(\"pendingLinks is a links plugin: pass it as createRouter({ links: pendingLinks })\"); }, { lazuli: true }))"]
    fn pending_links_marker() -> JsValue;
    #[link_name = "js:= ($0[$1] = $2, undefined)"]
    fn set_(o: &JsValue, k: &str, v: &JsValue);
    // (a link preload strategy crosses as a JS function carrying its index in `STRATEGIES`)
    #[link_name = "js:= Object.assign(() => { throw new Error(\"a link preload strategy: pass it as createRouter({ preloadLinks })\"); }, { \"@lazuli/preload\": $0 })"]
    fn strategy_marker(i: f64) -> JsValue;
    #[link_name = "js:= (typeof $0 === \"function\" && \"@lazuli/preload\" in $0) ? $0[\"@lazuli/preload\"] : -1"]
    fn strategy_index(v: &JsValue) -> f64;
    #[link_name = "js:= typeof $0 === \"boolean\""]
    fn is_boolean(v: &JsValue) -> bool;
    #[link_name = "js:= +$0"]
    fn num(v: &JsValue) -> f64;
    #[link_name = "js:= $0[$1]"]
    fn at(a: &JsValue, i: f64) -> JsValue;
    #[link_name = "js:= ({ params: $0, location: $1, data: $2, get children() { return $3(); } })"]
    fn props_obj(params: &JsValue, location: &JsValue, data: &JsValue, children: &JsValue) -> JsValue;
    #[link_name = "js:= ({ params: $0, location: $1, intent: $2 })"]
    fn preload_obj(params: &JsValue, location: &JsValue, intent: &str) -> JsValue;
    #[link_name = "js:= Object.assign($0, { match: $1, config: $2, routes: $3, paths: $4 })"]
    fn instance(component: &JsValue, m: &JsValue, config: &JsValue, routes: &JsValue, paths: &JsValue) -> JsValue;
    // a paths node (paths.ts's proxy): property access descends, a call binds params or terminates, `toString` and
    // `Symbol.toPrimitive` give the display href, the `solid.Href` brand the logical path; the port builds each
    #[link_name = "js:= ((seg, call, str, href) => { const H = Symbol.for(\"solid.Href\"); return new Proxy(function () {}, { apply: (_, __, args) => call(args), get: (_, prop) => prop === \"toString\" || prop === Symbol.toPrimitive ? () => str() : typeof prop === \"symbol\" ? (prop === H ? href() : undefined) : seg(prop) }); })($0, $1, $2, $3)"]
    fn path_proxy(seg: &JsValue, call: &JsValue, str: &JsValue, href: &JsValue) -> JsValue;
    #[link_name = "js:= typeof $0 === \"object\" && $0 !== null"]
    fn is_object(v: &JsValue) -> bool;
    /// what routes as a path: a paths node's brand (its logical path), else the value as text
    #[link_name = "js:= ((v) => typeof v === \"string\" ? v : (v != null && v[Symbol.for(\"solid.Href\")]) || String(v))($0)"]
    pub(super) fn logical_path(v: &JsValue) -> String;
    #[link_name = "js:= typeof $0 === \"string\""]
    fn is_str(v: &JsValue) -> bool;
}

fn install() {
    // the page's root events (link clicks), and claims of the elements Solid's compiler makes (`@solidjs/web`'s
    // registerElementClaim, which the harness hands over as `globalThis.__lazuliSolidWeb`), forwarded to Lazuli's
    lazuli_web::install_root_events();
    let host = lazuli_web::dom_host();
    let forward = js_fn1(move |node| { lazuli_signals::core::R::Ok(()).and_then(|_| lazuli_universal::claims::claim(&lazuli_universal::claims::Element { node: val(&node), host: host.clone() }))?; Ok(JsValue::undefined()) });
    unsafe { bridge_claims(&forward) };
    set_js_conversions(JsConversions {
        props: Rc::new(|p: &RouteSectionProps| {
            let c = p.children.clone();
            val(&unsafe { props_obj(&out(&p.params.to_value()), &location_js(&p.location), &out(&p.data), &js_fn0(move || Ok(out(&c()?)))) })
        }),
        preloadArgs: Rc::new(|a: &RoutePreloadArgs| val(&unsafe { preload_obj(&out(&a.params.to_value()), &location_js(&a.location), a.intent.name()) })),
        location: Rc::new(|l| val(&location_js(l))),
        // `Promise.resolve(record.thunk())`: the module's `default` or `routes`, or the array itself
        lazyChildren: Rc::new(|thunk: &Value| {
            let r = out(&thunk.call(&Value::undefined(), &[])?);
            let p: port::Promise<Value> = port::Promise::from_js(crate::web::raw(&unsafe { promise_resolve(&r) }));
            Ok(p.then_ok(|m: Value| {
                let m = out(&m);
                let defs = if unsafe { is_array(&m) } { m } else { let d = prop(&m, "default"); if !d.is_undefined() && !d.is_null() { d } else { let r = prop(&m, "routes"); if r.is_undefined() || r.is_null() { unsafe { crate::web::new_array() } } else { r } } };
                Ok(port::Next::Value(lazuli_router::types::RouteDefs(definition_list(&defs)?)))
            }))
        }),
    });
}

fn opt_bool(v: JsValue) -> Option<bool> { if v.is_undefined() { None } else { Some(unsafe { truthy(&v) }) } }
fn change_of(c: &JsValue) -> LocationChange {
    let state = prop(c, "state");
    LocationChange { value: unsafe { to_string(&prop(c, "value")) }, replace: opt_bool(prop(c, "replace")), scroll: opt_bool(prop(c, "scroll")), state: if state.is_undefined() { None } else { Some(val(&state)) }, rawPath: None, _navigation: prop(c, "_navigation").as_f64(), _id: None }
}
fn change_js(c: &LocationChange) -> JsValue {
    let o = unsafe { new_object() };
    unsafe { set_(&o, "value", &JsValue::from_str(&c.value)) };
    if let Some(v) = c.replace { unsafe { set_(&o, "replace", &JsValue::from_bool(v)) } }
    if let Some(v) = c.scroll { unsafe { set_(&o, "scroll", &JsValue::from_bool(v)) } }
    if let Some(v) = &c.state { unsafe { set_(&o, "state", &out(v)) } }
    if let Some(v) = c._navigation { unsafe { set_(&o, "_navigation", &JsValue::from_f64(v)) } }
    o
}

/// A JS history adapter (`{ get, set, init?, utils? }`) as a Rust one
fn history_of(h: &JsValue) -> RouterHistory {
    let (get, set) = (func(&prop(h, "get")), func(&prop(h, "set")));
    let init = prop(h, "init");
    let utils = prop(h, "utils");
    let has = |k: &str| !utils.is_undefined() && !prop(&utils, k).is_undefined();
    RouterHistory {
        get: Func::from_rc(Rc::new(move || { let v = out(&call0(&get)?); Ok(if unsafe { is_string(&v) } { HistoryValue::Path(unsafe { to_string(&v) }) } else { HistoryValue::Change(change_of(&v)) }) })),
        set: Func::from_rc(Rc::new(move |c: &LocationChange| call1(&set, &change_js(c)).map(|_| ()))),
        init: if unsafe { is_function(&init) } {
            let f = func(&init);
            Some(Func::from_rc(Rc::new(move |notify: lazuli_router::types::HistoryNotify| {
                let n = js_fn_args(move |args| {
                    let v = unsafe { at(&args, 0.0) };
                    notify(if v.is_undefined() { None } else if unsafe { is_string(&v) } { Some(HistoryValue::Path(unsafe { to_string(&v) })) } else { Some(HistoryValue::Change(change_of(&v))) })?;
                    Ok(JsValue::undefined())
                });
                let stop = func(&out(&call1(&f, &n)?));
                { let g: Func<dyn Fn() -> lazuli_signals::core::R<()>> = Func::from_rc(Rc::new(move || call0(&stop).map(|_| ()))); Ok(g) }
            })))
        } else { None },
        utils: if utils.is_undefined() { None } else { Some(RouterUtilsPartial {
            go: if has("go") { let f = func(&prop(&utils, "go")); Some(Func::from_rc(Rc::new(move |d: f64| call1(&f, &JsValue::from_f64(d)).map(|_| ())))) } else { None },
            renderPath: if has("renderPath") { let f = func(&prop(&utils, "renderPath")); Some(Func::from_rc(Rc::new(move |p: &str| call1(&f, &JsValue::from_str(p)).map(|v| unsafe { to_string(&out(&v)) }).unwrap_or_default()))) } else { None },
            parsePath: if has("parsePath") { let f = func(&prop(&utils, "parsePath")); Some(Func::from_rc(Rc::new(move |p: &str| call1(&f, &JsValue::from_str(p)).map(|v| unsafe { to_string(&out(&v)) })))) } else { None },
            beforeLeave: None,
        }) },
    }
}

#[wasm_bindgen(js_name = createRouter)]
pub fn create_router(config: JsValue) -> Result<JsValue, JsValue> {
    install();
    let routes = prop(&config, "routes");
    let history = prop(&config, "history");
    let preload = prop(&config, "preload");
    let base = prop(&config, "base");
    let tu = prop(&config, "transformUrl");
    let cfg = RouterConfig {
        routes: rethrow(definition_list(&routes))?,
        base: if base.is_undefined() { None } else { Some(unsafe { to_string(&base) }) },
        history: if history.is_undefined() { None } else { Some(history_of(&history)) },
        preload: if preload.is_undefined() { None } else { Some(RoutePreload::Value(val(&preload))) },
        singleFlight: opt_bool(prop(&config, "singleFlight")),
        transformUrl: if tu.is_undefined() { None } else { let f = func(&tu); let g: Func<dyn Fn(&str) -> String> = Func::from_rc(Rc::new(move |p: &str| call1(&f, &JsValue::from_str(p)).map(|v| unsafe { to_string(&out(&v)) }).unwrap_or_default())); Some(g) },
        explicitLinks: opt_bool(prop(&config, "explicitLinks")).unwrap_or(false),
        actionBase: { let b = prop(&config, "actionBase"); if b.is_undefined() { None } else { Some(unsafe { to_string(&b) }) } },
        // (the one links plugin there is: `pendingLinks`, this module's export)
        links: { let l = prop(&config, "links"); if unsafe { is_pending_links(&l) } { Some(lazuli_router::pending::pendingLinks()) } else { None } },
        preloadLinks: preload_links(&prop(&config, "preloadLinks"))?,
        scrollRestoration: opt_bool(prop(&config, "scrollRestoration")),
    };
    let inst = rethrow(createRouter(cfg))?;
    let c = inst.component.clone();
    let component = js_fn1(move |props| {
        let children = if props.is_undefined() || props.is_null() { JsValue::undefined() } else { prop(&props, "children") };
        let url = if props.is_undefined() || props.is_null() { JsValue::undefined() } else { prop(&props, "url") };
        let v = c(RouterProps {
            children: if unsafe { is_function(&children) } { Some(RouteComponent::Value(val(&children))) } else { None },
            url: if url.is_undefined() { None } else { Some(unsafe { to_string(&url) }) },
        })?;
        Ok(out(&v))
    });
    let m = inst.r#match.clone();
    let match_fn = js_fn1(move |url| {
        let a = unsafe { crate::web::new_array() };
        for x in m(&unsafe { logical_path(&url) })? {
            let o = unsafe { new_object() };
            let params = unsafe { new_object() };
            x.params.for_each(|k, v| unsafe { set_(&params, &k, &JsValue::from_str(&v)) });
            unsafe { set_(&o, "path", &JsValue::from_str(&x.path)); set_(&o, "pattern", &JsValue::from_str(&x.pattern)); set_(&o, "match", &JsValue::from_str(&x.r#match)); set_(&o, "params", &params); set_(&o, "info", &x.info.as_ref().map(out).unwrap_or(JsValue::undefined())); crate::web::push(&a, &o) }
        }
        Ok(a)
    });
    Ok(unsafe { instance(&component, &match_fn, &config, &routes, &paths_js(inst.paths.clone())) })
}

/// A paths node as JS sees it (paths.ts's proxy over the port's `Path`)
fn paths_js(p: lazuli_router::paths::Path) -> JsValue {
    let (p1, p2, p3, p4) = (p.clone(), p.clone(), p.clone(), p);
    let seg = js_fn1(move |prop| Ok(paths_js(p1.segment(&unsafe { to_string(&prop) }))));
    let call = js_fn1(move |args| {
        let n = unsafe { crate::web::length(&args) } as usize;
        let mut path = p2.clone();
        for i in 0..n {
            let arg = unsafe { at(&args, i as f64) };
            if unsafe { is_object(&arg) } {
                // a search object terminates; an optional hash string may follow
                let h = unsafe { at(&args, (i + 1) as f64) };
                let hash = if unsafe { is_str(&h) } { Some(unsafe { to_string(&h) }) } else { None };
                return Ok(JsValue::from_str(&path.search(&super::utils::set_search_params_of(&arg), hash.as_deref())));
            }
            path = path.param(unsafe { to_string(&arg) });
        }
        // zero-arg calls terminate; param-only calls stay chainable
        Ok(if n > 0 { paths_js(path) } else { JsValue::from_str(&path.to_href()) })
    });
    let s = js_fn0(move || Ok(JsValue::from_str(&p3.to_href())));
    let h = js_fn0(move || Ok(JsValue::from_str(&p4.href())));
    unsafe { path_proxy(&seg, &call, &s, &h) }
}

fn navigator_js(n: lazuli_router::types::Navigator) -> JsValue {
    js_fn_args(move |args| {
        let (to, options) = (unsafe { at(&args, 0.0) }, unsafe { at(&args, 1.0) });
        n(to_of(&to), options_of(&options))?;
        Ok(JsValue::undefined())
    })
}

#[wasm_bindgen(js_name = useRouter)]
pub fn use_router() -> Result<JsValue, JsValue> { Ok(router_js(&rethrow(r::useRouter())?)) }
#[wasm_bindgen(js_name = useInRouter)]
pub fn use_in_router() -> Result<bool, JsValue> { rethrow(r::useInRouter()) }
#[wasm_bindgen(js_name = useRoute)]
pub fn use_route() -> Result<JsValue, JsValue> { Ok(route_context_js(&rethrow(r::useRoute())?)) }
#[wasm_bindgen(js_name = useNavigate)]
pub fn use_navigate() -> Result<JsValue, JsValue> { Ok(navigator_js(rethrow(r::useNavigate())?)) }
#[wasm_bindgen(js_name = useLocation)]
pub fn use_location() -> Result<JsValue, JsValue> { Ok(location_js(&rethrow(r::useLocation())?)) }
#[wasm_bindgen(js_name = useParams)]
pub fn use_params() -> Result<JsValue, JsValue> { Ok(out(&rethrow(r::useParams())?.to_value())) }
#[wasm_bindgen(js_name = useIsRouting)]
pub fn use_is_routing() -> Result<JsValue, JsValue> {
    // (one state per router, so one JS function for it: the port's `routingState` returns the same function)
    port::thread_local! { static SEEN: std::cell::RefCell<Vec<(Func<dyn Fn() -> crate::web::R<bool>>, JsValue)>> = const { std::cell::RefCell::new(Vec::new()) }; }
    let f = rethrow(r::useIsRouting())?;
    if let Some(j) = SEEN.with(|m| m.borrow().iter().find(|(g, _)| g.addr() == f.addr()).map(|(_, j)| j.clone())) { return Ok(j) }
    let g = f.clone();
    let j = js_fn0(move || Ok(JsValue::from_bool(g()?)));
    SEEN.with(|m| m.borrow_mut().push((f, j.clone())));
    Ok(j)
}
#[wasm_bindgen(js_name = useRouteMatches)]
pub fn use_route_matches() -> Result<JsValue, JsValue> {
    let f = rethrow(r::useRouteMatches())?;
    Ok(js_fn0(move || {
        let a = unsafe { crate::web::new_array() };
        for m in f()? {
            let o = super::utils::path_match_js(Some(lazuli_router::types::PathMatch { params: m.params.clone(), path: m.path.clone() }));
            let route = unsafe { new_object() };
            unsafe { set_(&route, "key", &out(&m.route.key)); set_(&route, "pattern", &JsValue::from_str(&m.route.pattern)); set_(&route, "originalPath", &JsValue::from_str(&m.route.originalPath)); set_(&route, "info", &m.route.info.as_ref().map(out).unwrap_or(JsValue::undefined())); set_(&o, "route", &route); crate::web::push(&a, &o) }
        }
        Ok(a)
    }))
}
fn accessor_of(f: &JsValue) -> lazuli_router::types::StringAccessor { let g = func(f); Func::from_rc(Rc::new(move || Ok(unsafe { to_string(&out(&call0(&g)?)) }))) }
#[wasm_bindgen(js_name = useResolvedPath)]
pub fn use_resolved_path(path: JsValue) -> Result<JsValue, JsValue> {
    let f = rethrow(r::useResolvedPath(accessor_of(&path)))?;
    Ok(js_fn0(move || Ok(f()?.map(|s| JsValue::from_str(&s)).unwrap_or(JsValue::undefined()))))
}
#[wasm_bindgen(js_name = useHref)]
pub fn use_href(to: JsValue) -> Result<JsValue, JsValue> {
    let g = func(&to);
    let f = rethrow(r::useHref(Func::from_rc(Rc::new(move || { let v = out(&call0(&g)?); Ok(if v.is_undefined() { None } else { Some(unsafe { to_string(&v) }) }) }))))?;
    Ok(js_fn0(move || Ok(f()?.map(|s| JsValue::from_str(&s)).unwrap_or(JsValue::undefined()))))
}
#[wasm_bindgen(js_name = useMatch)]
pub fn use_match(path: JsValue, filters: JsValue) -> Result<JsValue, JsValue> {
    let f = rethrow(r::useMatch(accessor_of(&path), rethrow(super::utils::filters_of(&filters))?))?;
    Ok(js_fn0(move || Ok(match f()? { Some(m) => super::utils::path_match_js(Some(m)), None => JsValue::undefined() })))
}
#[wasm_bindgen(js_name = useLinkState)]
pub fn use_link_state(href: JsValue, options: JsValue) -> Result<JsValue, JsValue> {
    let end = if options.is_undefined() { None } else { opt_bool(prop(&options, "end")) };
    // (a paths node's brand is its logical path; toString is the display href)
    let g = func(&href);
    let to: lazuli_router::types::StringAccessor = Func::from_rc(Rc::new(move || Ok(unsafe { logical_path(&out(&call0(&g)?)) })));
    let s = rethrow(r::useLinkState(to, end))?;
    let o = unsafe { new_object() };
    let (a, c, p) = (s.active, s.current, s.pending);
    unsafe { set_(&o, "active", &js_fn0(move || Ok(JsValue::from_bool(a()?)))); set_(&o, "current", &js_fn0(move || Ok(JsValue::from_bool(c()?)))); set_(&o, "pending", &js_fn0(move || Ok(JsValue::from_bool(p()?)))) };
    Ok(o)
}
#[wasm_bindgen(js_name = getIntent)]
pub fn get_intent() -> Result<JsValue, JsValue> { Ok(match rethrow(r::getIntent())? { Some(i) => JsValue::from_str(i.name()), None => JsValue::undefined() }) }
#[wasm_bindgen(js_name = useSearchParams)]
pub fn use_search_params(path: JsValue) -> Result<JsValue, JsValue> {
    // (a paths node opts into schema parsing: only that it is given matters)
    let node = if path.is_undefined() || path.is_null() { None } else { Some(lazuli_router::paths::createPathsProxy(None, "")) };
    let (q, set) = rethrow(r::useSearchParams(node.as_ref()))?;
    let a = unsafe { crate::web::new_array() };
    unsafe { crate::web::push(&a, &out(&q.to_value())) };
    unsafe { crate::web::push(&a, &js_fn_args(move |args| {
        let (params, options) = (unsafe { at(&args, 0.0) }, unsafe { at(&args, 1.0) });
        set(super::utils::set_search_params_of(&params), options_of(&options))?;
        Ok(JsValue::undefined())
    })) };
    Ok(a)
}

/// `defineRoutes(routes)`: TypeScript's typing device (keeps literal paths): the routes themselves
#[wasm_bindgen(js_name = defineRoutes)]
pub fn define_routes(routes: JsValue) -> JsValue { routes }
/// `defineRoute(route)`: as `defineRoutes`, for one route
#[wasm_bindgen(js_name = defineRoute)]
pub fn define_route(route: JsValue) -> JsValue { route }

/// `usePreloadRoute()`: `(url, { preloadData? }) => void`
#[wasm_bindgen(js_name = usePreloadRoute)]
pub fn use_preload_route() -> Result<JsValue, JsValue> {
    let f = rethrow(lazuli_router::preloadRoute::usePreloadRoute())?;
    Ok(js_fn_args(move |args| {
        let (url, options) = (unsafe { at(&args, 0.0) }, unsafe { at(&args, 1.0) });
        let pd = if options.is_undefined() { None } else { opt_bool(prop(&options, "preloadData")) };
        // (a URL, a paths node or a string: `String(url)`)
        f(&unsafe { to_string(&url) }, pd)?;
        Ok(JsValue::undefined())
    }))
}

/// `pendingLinks`: the links plugin for `data-pending` (`createRouter({ links: pendingLinks })`)
#[wasm_bindgen(js_name = pendingLinks, constant)]
pub fn pending_links() -> JsValue { unsafe { pending_links_marker() } }

// ---- link preload strategies (preload.ts)

port::thread_local! { static STRATEGIES: std::cell::RefCell<Vec<lazuli_router::types::LinkPreload>> = const { std::cell::RefCell::new(Vec::new()) }; }
fn strategy_js(s: lazuli_router::types::LinkPreload) -> JsValue {
    let i = STRATEGIES.with(|v| { let mut v = v.borrow_mut(); v.push(s); v.len() - 1 });
    unsafe { strategy_marker(i as f64) }
}
/// `config.preloadLinks`: a strategy or a list of them. The pre-strategy boolean is ignored, with the TS's dev
/// warning; a strategy written in JS can't be handed the port's context, and says so.
fn preload_links(v: &JsValue) -> Result<Vec<lazuli_router::types::LinkPreload>, JsValue> {
    if v.is_undefined() || v.is_null() { return Ok(vec![]) }
    if unsafe { is_boolean(v) } {
        port::console::warn("`preloadLinks` takes preload strategies, not a boolean, and preloads nothing by default. Use `preloadLinks: intentPreload()` for hover/focus preloading.", &[]);
        return Ok(vec![]);
    }
    let items: Vec<JsValue> = if unsafe { is_array(v) } { (0..unsafe { crate::web::length(v) } as usize).map(|i| unsafe { at(v, i as f64) }).collect() } else { vec![v.clone()] };
    items.iter().map(|s| {
        let i = unsafe { strategy_index(s) };
        if i < 0.0 { return rethrow(Err(port::Thrown::new(port::TypeError("preloadLinks: only the router's own strategies (intentPreload, tapPreload, viewportPreload, eagerPreload) run on Lazuli's port".into())))) }
        Ok(STRATEGIES.with(|v| v.borrow()[i as usize].clone()))
    }).collect()
}
fn opt_num(o: &JsValue, k: &str, d: f64) -> f64 { let v = if o.is_undefined() { JsValue::undefined() } else { prop(o, k) }; if v.is_undefined() { d } else { unsafe { num(&v) } } }
fn opt_flag(o: &JsValue, k: &str, d: bool) -> bool { let v = if o.is_undefined() { JsValue::undefined() } else { prop(o, k) }; if v.is_undefined() { d } else { unsafe { truthy(&v) } } }
#[wasm_bindgen(js_name = intentPreload)]
pub fn intent_preload(o: JsValue) -> JsValue {
    strategy_js(lazuli_router::preload::intentPreload(lazuli_router::preload::IntentOptions { delay: opt_num(&o, "delay", 20.0), data: opt_flag(&o, "data", true) }))
}
#[wasm_bindgen(js_name = tapPreload)]
pub fn tap_preload(o: JsValue) -> JsValue { strategy_js(lazuli_router::preload::tapPreload(opt_flag(&o, "data", true))) }
#[wasm_bindgen(js_name = viewportPreload)]
pub fn viewport_preload(o: JsValue) -> JsValue {
    let m = if o.is_undefined() { JsValue::undefined() } else { prop(&o, "rootMargin") };
    strategy_js(lazuli_router::preload::viewportPreload(lazuli_router::preload::ViewportOptions {
        all: opt_flag(&o, "all", false), data: opt_flag(&o, "data", false), delay: opt_num(&o, "delay", 100.0),
        rootMargin: if m.is_undefined() { None } else { Some(unsafe { to_string(&m) }) },
    }))
}
#[wasm_bindgen(js_name = eagerPreload)]
pub fn eager_preload(o: JsValue) -> JsValue {
    strategy_js(lazuli_router::preload::eagerPreload(lazuli_router::preload::EagerOptions { all: opt_flag(&o, "all", false), data: opt_flag(&o, "data", false) }))
}

/// `createScrollRestoration(hydrating?)` (routers/scrollRestoration.ts): its methods as JS functions
#[wasm_bindgen(js_name = createScrollRestoration)]
pub fn create_scroll_restoration(hydrating: JsValue) -> Result<JsValue, JsValue> {
    let r = rethrow(lazuli_router::routers::scrollRestoration::createScrollRestoration(unsafe { truthy(&hydrating) }))?;
    let o = unsafe { new_object() };
    let (a, b, c, d, e) = (r.onPop.clone(), r.settled.clone(), r.beforeWrite.clone(), r.onPush.clone(), r.create.clone());
    unsafe {
        set_(&o, "onPop", &js_fn0(move || a().map(|_| JsValue::undefined())));
        set_(&o, "settled", &js_fn0(move || { b(); Ok(JsValue::undefined()) }));
        set_(&o, "beforeWrite", &js_fn0(move || { c(); Ok(JsValue::undefined()) }));
        set_(&o, "onPush", &js_fn0(move || { d(); Ok(JsValue::undefined()) }));
        set_(&o, "create", &js_fn0(move || e().map(|_| JsValue::undefined())));
    }
    Ok(o)
}

/// `int` (paths.ts): a match filter for integer segments (in TypeScript it types the param as a number)
#[wasm_bindgen(js_name = int, constant)]
pub fn int_filter() -> JsValue { unsafe { int_js() } }
#[allow(improper_ctypes)]
unsafe extern "C" {
    #[link_name = "js:= (globalThis.__lazuliInt ??= (s) => /^-?\\d+$/.test(s))"]
    fn int_js() -> JsValue;
}
