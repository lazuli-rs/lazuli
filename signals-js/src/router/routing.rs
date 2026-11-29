//! `src/routing.ts`'s exports, so far its route tables: `createRoutes`, `createBranch`, `createBranches`,
//! `getRouteMatches`, `mergeParams`.
//!
//! The JS objects are the TS's: a route is `{ key, component, preload, info, originalPath, pattern, matcher }`, the
//! same JS object wherever the same route is (branches share their parents'), and a branch built from JS routes
//! (`createBranch(routes)`) keeps that array and calls each route's own `matcher`, as the TS does.
#![allow(improper_ctypes, clashing_extern_declarations)]
use super::utils::{filters_of, path_match_js};
use crate::web::{call1, func, is_fn, is_object, js_fn1, new_array, out, prop, push, rethrow, set_prop, val, R};
#[allow(unused_imports)]
use crate::web::js_fn0;
use lazuli_router::routing as r;
use lazuli_router::types::{Branch, PathMatch, Params, RouteChildren, RouteDefinition, RouteDescription, RouteMatch, RoutePath};
use port::{Func, Map, Value};
use std::rc::Rc;
use wasm_bindgen::prelude::*;

unsafe extern "C" {
    #[link_name = "js:= Array.isArray($0)"]
    fn is_array(v: &JsValue) -> bool;
    #[link_name = "js:= $0.length"]
    fn length(a: &JsValue) -> f64;
    #[link_name = "js:= $0[$1]"]
    fn at(a: &JsValue, i: f64) -> JsValue;
    #[link_name = "js:= String($0)"]
    fn to_string(v: &JsValue) -> String;
    #[link_name = "js:= ({})"]
    fn new_object() -> JsValue;
    #[link_name = "js:= Object.keys($0)"]
    fn keys(o: &JsValue) -> JsValue;
}

fn items(a: &JsValue) -> Vec<JsValue> { (0..unsafe { length(a) } as usize).map(|i| unsafe { at(a, i as f64) }).collect() }
fn opt(v: JsValue) -> Option<Value> { if v.is_undefined() { None } else { Some(val(&v)) } }
fn set(o: &JsValue, k: &str, v: &JsValue) { unsafe { set_prop(o, &JsValue::from_str(k), v) } }
fn opt_out(v: &Option<Value>) -> JsValue { v.as_ref().map(out).unwrap_or(JsValue::undefined()) }
fn component_of(v: JsValue) -> Option<lazuli_router::types::RouteComponent> { opt(v).map(lazuli_router::types::RouteComponent::Value) }
fn preload_of(v: JsValue) -> Option<lazuli_router::types::RoutePreload> { opt(v).map(lazuli_router::types::RoutePreload::Value) }
/// a component as JS: the JS function it came from (a Rust component has no JS function: undefined)
fn component_out(c: &Option<lazuli_router::types::RouteComponent>) -> JsValue { match c { Some(lazuli_router::types::RouteComponent::Value(v)) => out(v), _ => JsValue::undefined() } }
fn preload_out(c: &Option<lazuli_router::types::RoutePreload>) -> JsValue { match c { Some(lazuli_router::types::RoutePreload::Value(v)) => out(v), _ => JsValue::undefined() } }

/// A JS route definition (`{ path, matchFilters, preload, children, component, info }`); with `pathless`, one with
/// no path gets `path = ""` written back, as `createBranches` does
fn definition_of(d: &JsValue, pathless: bool) -> R<RouteDefinition> {
    let p = prop(d, "path");
    let path = if p.is_undefined() {
        if pathless { set(d, "path", &JsValue::from_str("")); Some(RoutePath::One(String::new())) } else { None }
    } else if unsafe { is_array(&p) } { Some(RoutePath::Many(items(&p).iter().map(|s| unsafe { to_string(s) }).collect())) }
    else { Some(RoutePath::One(unsafe { to_string(&p) })) };
    let c = prop(d, "children");
    let children = if c.is_undefined() || c.is_null() { None }
        else if unsafe { is_fn(&c) } { Some(RouteChildren::Lazy(lazuli_router::types::LazyRouteChildren::Value(val(&c)))) }
        else if unsafe { is_array(&c) } {
            // (a child that is not an object is skipped, as the TS's `def && typeof def === "object"`)
            Some(RouteChildren::Many(items(&c).iter().filter(|x| unsafe { is_object(x) }).map(|x| definition_of(x, pathless)).collect::<R<_>>()?))
        }
        else { Some(RouteChildren::One(Box::new(definition_of(&c, pathless)?))) };
    Ok(RouteDefinition {
        key: val(d),
        path,
        matchFilters: filters_of(&prop(d, "matchFilters"))?,
        preload: preload_of(prop(d, "preload")),
        children,
        component: component_of(prop(d, "component")),
        search: schema_of(&prop(d, "search")),
        info: opt(prop(d, "info")),
    })
}

/// A route as its JS object, the same one for the same route (its matcher's identity)
struct Routes(Map<usize, Value>);
impl Routes {
    fn new() -> Routes { Routes(Map::new()) }
    fn js(&self, route: &RouteDescription) -> JsValue {
        let id = route.matcher.addr();
        if let Some(v) = self.0.get(&id) { return out(&v) }
        let o = unsafe { new_object() };
        set(&o, "key", &out(&route.key));
        set(&o, "component", &component_out(&route.component));
        set(&o, "preload", &preload_out(&route.preload));
        set(&o, "info", &opt_out(&route.info));
        set(&o, "originalPath", &JsValue::from_str(&route.originalPath));
        set(&o, "pattern", &JsValue::from_str(&route.pattern));
        let m = route.matcher.clone();
        set(&o, "matcher", &js_fn1(move |location| Ok(path_match_js(m(&unsafe { to_string(&location) })?))));
        self.0.set(id, val(&o));
        o
    }
}

/// A JS `{ path, params }` (or null) as a `PathMatch`
fn path_match_of(m: &JsValue) -> Option<PathMatch> {
    if m.is_null() || m.is_undefined() { return None }
    let params = Params::new();
    let ps = prop(m, "params");
    for k in items(&unsafe { keys(&ps) }) { let k = unsafe { to_string(&k) }; params.set(k.clone(), unsafe { to_string(&prop(&ps, &k)) }) }
    Some(PathMatch { params, path: unsafe { to_string(&prop(m, "path")) } })
}

/// A JS route object as a route: its matcher is the object's own `matcher`, read when it is called
fn route_of(o: &JsValue) -> RouteDescription {
    let obj = o.clone();
    RouteDescription {
        key: val(&prop(o, "key")),
        originalPath: unsafe { to_string(&prop(o, "originalPath")) },
        pattern: unsafe { to_string(&prop(o, "pattern")) },
        component: component_of(prop(o, "component")),
        preload: preload_of(prop(o, "preload")),
        info: opt(prop(o, "info")),
        matchFilters: None,
        lazy: None,
        // (a JS route reads its schema off its definition, `key.search`)
        search: schema_of(&prop(&prop(o, "key"), "search")),
        matcher: Func::from_rc(Rc::new(move |location: &str| {
            let f = func(&prop(&obj, "matcher"));
            Ok(path_match_of(&out(&call1(&f, &JsValue::from_str(location))?)))
        })),
    }
}

/// A route match as JS: `{ ...match, route }`, `route` the given JS route object
fn route_match_js(m: &RouteMatch, route: JsValue) -> JsValue {
    let o = path_match_js(Some(PathMatch { params: m.params.clone(), path: m.path.clone() }));
    set(&o, "route", &route);
    o
}

/// A branch as JS: `{ routes, score, matcher }`, `routes` the given JS array of its routes
fn branch_js(b: &Branch, routes: JsValue) -> JsValue {
    let o = unsafe { new_object() };
    set(&o, "routes", &routes);
    set(&o, "score", &JsValue::from_f64(b.score as f64));
    let (m, rs) = (b.matcher.clone(), routes.clone());
    set(&o, "matcher", &js_fn1(move |location| {
        let Some(matches) = m(&unsafe { to_string(&location) })? else { return Ok(JsValue::null()) };
        let a = unsafe { new_array() };
        for (i, x) in matches.iter().enumerate() { unsafe { push(&a, &route_match_js(x, at(&rs, i as f64))) } }
        Ok(a)
    }));
    o
}

fn str_arg(v: &JsValue) -> String { if v.is_undefined() { String::new() } else { unsafe { to_string(v) } } }

#[wasm_bindgen(js_name = createRoutes)]
pub fn create_routes(route_def: JsValue, base: JsValue) -> Result<JsValue, JsValue> {
    let def = rethrow(definition_of(&route_def, false))?;
    let routes = rethrow(r::createRoutes(&def, &str_arg(&base)))?;
    let (table, a) = (Routes::new(), unsafe { new_array() });
    for route in &routes { unsafe { push(&a, &table.js(route)) } }
    Ok(a)
}

#[wasm_bindgen(js_name = createBranch)]
pub fn create_branch(routes: JsValue, index: JsValue) -> JsValue {
    let rs: Vec<RouteDescription> = items(&routes).iter().map(route_of).collect();
    let index = if index.is_undefined() { 0 } else { index.as_f64().unwrap_or(0.0) as usize };
    branch_js(&r::createBranch(rs, index), routes)
}

#[wasm_bindgen(js_name = createBranches)]
pub fn create_branches(route_def: JsValue, base: JsValue) -> Result<JsValue, JsValue> {
    let defs: Vec<RouteDefinition> = if unsafe { is_array(&route_def) } {
        rethrow(items(&route_def).iter().filter(|d| unsafe { is_object(d) }).map(|d| definition_of(d, true)).collect::<R<_>>())?
    } else if unsafe { is_object(&route_def) } { vec![rethrow(definition_of(&route_def, true))?] } else { vec![] };
    let (mut stack, mut branches) = (vec![], vec![]);
    rethrow(r::createBranches(&defs, &str_arg(&base), &mut stack, &mut branches))?;
    let (table, a) = (Routes::new(), unsafe { new_array() });
    for b in &branches {
        let routes = unsafe { new_array() };
        for route in &b.routes { unsafe { push(&routes, &table.js(route)) } }
        unsafe { push(&a, &branch_js(b, routes)) }
    }
    Ok(a)
}

// ---- the router's core (phase 2a): createRouterContext, the location, route contexts

use super::lifecycle::{options_of, to_of};
use crate::web::{call0, js_fn0 as f0, node_of};
use lazuli_router::types::{PathMatch as _PM};
use lazuli_router::routing::{RouterContext, RouterContextOptions};
use lazuli_router::types::{Location, LocationChange, LocationWrite, RouteContext, RouterIntegration, RouterUtilsPartial, WriteValue};
use port::Object;

unsafe extern "C" {
    #[link_name = "js:= ({ get pathname() { return $0(); }, get search() { return $1(); }, get hash() { return $2(); }, get state() { return $3(); }, get key() { return \"\"; }, query: $4 })"]
    fn location_obj(p: &JsValue, s: &JsValue, h: &JsValue, st: &JsValue, q: &JsValue) -> JsValue;
    #[link_name = "js:= ((globalThis.__lazuliRouters ??= new WeakMap()).set($0, $1), undefined)"]
    fn remember_router(js: &JsValue, rust: &JsValue);
    #[link_name = "js:= (globalThis.__lazuliRouters ??= new WeakMap()).get($0)"]
    fn router_of_js(js: &JsValue) -> JsValue;
    #[link_name = "js:= typeof $0 === \"function\""]
    fn is_function(v: &JsValue) -> bool;
}

/// A `Location` as the TS's object: getters for each part, `query` the memo object
pub(super) fn location_js(l: &Location) -> JsValue {
    let (p, s, h, st) = (l.pathname.clone(), l.search.clone(), l.hash.clone(), l.state.clone());
    unsafe { location_obj(
        &f0(move || Ok(JsValue::from_str(&p()?))), &f0(move || Ok(JsValue::from_str(&s()?))), &f0(move || Ok(JsValue::from_str(&h()?))),
        &f0(move || Ok(out(&st()?))), &out(&l.query.to_value()),
    ) }
}

/// A route context as the TS's object
pub(super) fn route_context_js(r: &RouteContext) -> JsValue {
    let o = unsafe { new_object() };
    set(&o, "pattern", &JsValue::from_str(&r.pattern));
    set(&o, "params", &out(&r.params.to_value()));
    let (path, outlet, resolve) = (r.path.clone(), r.outlet.clone(), r.resolvePath.clone());
    set(&o, "path", &f0(move || Ok(JsValue::from_str(&path()?))));
    set(&o, "outlet", &f0(move || Ok(out(&outlet()?))));
    set(&o, "resolvePath", &js_fn1(move |to| Ok(match resolve(&unsafe { to_string(&to) })? { Some(p) => JsValue::from_str(&p), None => JsValue::undefined() })));
    if let Some(p) = &r.parent { set(&o, "parent", &route_context_js(p)) }
    o
}

fn opt_str(v: &JsValue) -> Option<String> { if v.is_undefined() || v.is_null() { None } else { Some(unsafe { to_string(v) }) } }

/// A JS `LocationChange` (`{ value, replace?, scroll?, state?, rawPath?, _navigation? }`)
fn change_of(c: &JsValue) -> LocationChange {
    let state = prop(c, "state");
    let b = |k: &str| { let v = prop(c, k); if v.is_undefined() { None } else { Some(unsafe { crate::web::truthy(&v) }) } };
    LocationChange { value: unsafe { to_string(&prop(c, "value")) }, replace: b("replace"), scroll: b("scroll"), state: if state.is_undefined() { None } else { Some(val(&state)) }, rawPath: opt_str(&prop(c, "rawPath")), _navigation: prop(c, "_navigation").as_f64(), _id: None }
}
fn change_js(c: &LocationChange) -> JsValue {
    let o = unsafe { new_object() };
    set(&o, "value", &JsValue::from_str(&c.value));
    if let Some(v) = c.replace { set(&o, "replace", &JsValue::from_bool(v)) }
    if let Some(v) = c.scroll { set(&o, "scroll", &JsValue::from_bool(v)) }
    if let Some(v) = &c.state { set(&o, "state", &out(v)) }
    if let Some(v) = &c.rawPath { set(&o, "rawPath", &JsValue::from_str(v)) }
    if let Some(v) = c._navigation { set(&o, "_navigation", &JsValue::from_f64(v)) }
    o
}
fn write_js(w: &LocationWrite) -> JsValue {
    let value = match &w.value {
        WriteValue::Path(p) => JsValue::from_str(p),
        WriteValue::Compose(f) => { let f = f.clone(); js_fn1(move |headed| Ok(match f(&change_of(&headed))? { Some(s) => JsValue::from_str(&s), None => JsValue::undefined() })) }
    };
    let o = change_js(&LocationChange { value: String::new(), replace: w.replace, scroll: w.scroll, state: w.state.clone(), rawPath: w.rawPath.clone(), _navigation: w._navigation, _id: None });
    set(&o, "value", &value);
    o
}

/// A JS route match (`{ params, path, route }`) and its route
fn route_match_of(m: &JsValue) -> RouteMatch {
    let pm = path_match_of(m).unwrap_or(PathMatch { params: Params::new(), path: String::new() });
    RouteMatch { params: pm.params, path: pm.path, route: route_of(&prop(m, "route")) }
}
/// A JS branch (`{ routes, score, matcher }`)
fn branch_of(b: &JsValue) -> Branch {
    let js = b.clone();
    Branch {
        routes: items(&prop(b, "routes")).iter().map(route_of).collect(),
        score: prop(b, "score").as_f64().unwrap_or(0.0) as i64,
        matcher: Func::from_rc(Rc::new(move |location: &str| {
            let r = out(&call1(&func(&prop(&js, "matcher")), &JsValue::from_str(location))?);
            Ok(if r.is_null() || r.is_undefined() { None } else { Some(items(&r).iter().map(route_match_of).collect()) })
        })),
    }
}

fn integration_of(i: &JsValue) -> RouterIntegration {
    let signal = prop(i, "signal");
    let (get, setter) = (func(&unsafe { at(&signal, 0.0) }), func(&unsafe { at(&signal, 1.0) }));
    let settled = prop(i, "settled");
    let utils = prop(i, "utils");
    let has = |k: &str| !utils.is_undefined() && !prop(&utils, k).is_undefined();
    RouterIntegration {
        get: Func::from_rc(Rc::new(move || Ok(change_of(&out(&call0(&get)?))))),
        set: Func::from_rc(Rc::new(move |w: LocationWrite| call1(&setter, &write_js(&w)).map(|_| ()))),
        settled: if settled.is_undefined() { None } else { let f = func(&settled); Some(Func::from_rc(Rc::new(move |c: &LocationChange| call1(&f, &change_js(c)).map(|v| unsafe { crate::web::truthy(&out(&v)) }).unwrap_or(false)))) },
        utils: RouterUtilsPartial {
            go: if has("go") { let f = func(&prop(&utils, "go")); Some(Func::from_rc(Rc::new(move |d: f64| call1(&f, &JsValue::from_f64(d)).map(|_| ())))) } else { None },
            renderPath: if has("renderPath") { let f = func(&prop(&utils, "renderPath")); Some(Func::from_rc(Rc::new(move |p: &str| call1(&f, &JsValue::from_str(p)).map(|v| unsafe { to_string(&out(&v)) }).unwrap_or_default()))) } else { None },
            parsePath: if has("parsePath") { let f = func(&prop(&utils, "parsePath")); Some(Func::from_rc(Rc::new(move |p: &str| call1(&f, &JsValue::from_str(p)).map(|v| unsafe { to_string(&out(&v)) })))) } else { None },
            beforeLeave: None,
        },
        paramsWrapper: None,
        queryWrapper: if has("queryWrapper") {
            let f = func(&prop(&utils, "queryWrapper"));
            Some(Func::from_rc(Rc::new(move |getQuery: Func<dyn Fn() -> R<Object>>| {
                let g = f0(move || Ok(out(&getQuery()?.to_value())));
                let r = call1(&f, &g)?;
                Object::from_value(&r).ok_or_else(|| port::Thrown::new(port::TypeError("queryWrapper returned no object".into())))
            })))
        } else { None },
    }
}

/// The router context as the TS's object (the Rust context kept beside it, for the other exports)
pub(super) fn router_js(r: &RouterContext) -> JsValue {
    let o = unsafe { new_object() };
    set(&o, "base", &route_context_js(&r.base));
    set(&o, "location", &location_js(&r.location));
    set(&o, "params", &out(&r.params.to_value()));
    let nf = r.navigatorFactory.clone();
    set(&o, "navigatorFactory", &js_fn1(move |_route| {
        let n = nf(None)?;
        Ok(crate::web::js_fn_args(move |args| {
            let (to, options) = (unsafe { at(&args, 0.0) }, unsafe { at(&args, 1.0) });
            n(to_of(&to), options_of(&options))?;
            Ok(JsValue::undefined())
        }))
    }));
    let m = r.matches.clone();
    set(&o, "matches", &f0(move || { let a = unsafe { new_array() }; for x in m()? { let rt = Routes::new().js(&x.route); unsafe { push(&a, &route_match_js(&x, rt)) } } Ok(a) }));
    let (i, s) = (r.intent.clone(), r._source.clone());
    set(&o, "intent", &f0(move || Ok(match i()? { Some(i) => JsValue::from_str(i.name()), None => JsValue::undefined() })));
    set(&o, "_source", &f0(move || Ok(change_js(&s()?))));
    let (rp, pp) = (r.renderPath.clone(), r.parsePath.clone());
    set(&o, "renderPath", &js_fn1(move |p| Ok(JsValue::from_str(&rp(&unsafe { to_string(&p) })))));
    set(&o, "parsePath", &js_fn1(move |p| Ok(JsValue::from_str(&pp(&unsafe { to_string(&p) })?))));
    set(&o, "beforeLeave", &unsafe { new_object() });
    set(&o, "singleFlight", &JsValue::from_bool(r.singleFlight));
    set(&o, "_owner", &r._owner.as_ref().map(crate::web::node_js).unwrap_or(JsValue::null()));
    unsafe { remember_router(&o, &out(&Value::new(r.clone()))) };
    o
}
/// The Rust router context behind a JS one `router_js` made
pub(super) fn router_of(js: &JsValue) -> R<RouterContext> {
    let v = unsafe { router_of_js(js) };
    if v.is_undefined() { return Err(port::Thrown::new(port::TypeError("not a router context made by Lazuli's createRouterContext".into()))) }
    Ok(val(&v).get::<RouterContext>())
}

#[wasm_bindgen(js_name = createRouterContext)]
pub fn create_router_context(integration: JsValue, branches: JsValue, get_context: JsValue, options: JsValue) -> Result<JsValue, JsValue> {
    let i = integration_of(&integration);
    let bf = func(&branches);
    let branches: Func<dyn Fn() -> R<Vec<Branch>>> = Func::from_rc(Rc::new(move || Ok(items(&out(&call0(&bf)?)).iter().map(branch_of).collect())));
    let gc: Option<Func<dyn Fn() -> Option<lazuli_signals::core::types::N>>> = if unsafe { is_function(&get_context) } { let f = func(&get_context); Some(Func::from_rc(Rc::new(move || call0(&f).ok().map(|v| node_of(&out(&v)))))) } else { None };
    let o = if options.is_undefined() { None } else { Some(options) };
    let opts = RouterContextOptions {
        base: o.as_ref().and_then(|o| opt_str(&prop(o, "base"))),
        singleFlight: o.as_ref().and_then(|o| { let v = prop(o, "singleFlight"); if v.is_undefined() { None } else { Some(unsafe { crate::web::truthy(&v) }) } }),
        transformUrl: o.as_ref().and_then(|o| { let t = prop(o, "transformUrl"); if t.is_undefined() { None } else { let f = func(&t); let g: Func<dyn Fn(&str) -> String> = Func::from_rc(Rc::new(move |p: &str| call1(&f, &JsValue::from_str(p)).map(|v| unsafe { to_string(&out(&v)) }).unwrap_or_default())); Some(g) } }),
    };
    let r = rethrow(lazuli_router::routing::createRouterContext(i, branches, gc, opts))?;
    Ok(router_js(&r))
}

#[wasm_bindgen(js_name = resolveLocationWrite)]
pub fn resolve_location_write(headed: JsValue, next: JsValue) -> Result<JsValue, JsValue> {
    let v = prop(&next, "value");
    let value = if unsafe { is_function(&v) } {
        let f = func(&v);
        WriteValue::Compose(Func::from_rc(Rc::new(move |h: &LocationChange| { let r = out(&call1(&f, &change_js(h))?); Ok(opt_str(&r)) })))
    } else { WriteValue::Path(unsafe { to_string(&v) }) };
    let c = change_of(&next);
    let w = LocationWrite { value, replace: c.replace, scroll: c.scroll, state: c.state, rawPath: c.rawPath, _navigation: c._navigation };
    Ok(match rethrow(lazuli_router::routing::resolveLocationWrite(&change_of(&headed), &w))? { Some(c) => change_js(&c), None => JsValue::undefined() })
}

#[wasm_bindgen(js_name = routingState)]
pub fn routing_state(router: JsValue) -> Result<JsValue, JsValue> {
    let r = rethrow(router_of(&router))?;
    let read = rethrow(lazuli_router::pending::routingState(&r))?;
    Ok(f0(move || Ok(JsValue::from_bool(read()?))))
}
#[wasm_bindgen(js_name = pendingTarget)]
pub fn pending_target(router: JsValue) -> Result<JsValue, JsValue> {
    let r = rethrow(router_of(&router))?;
    Ok(match rethrow(lazuli_router::pending::pendingTarget(&r))? { Some(c) => change_js(&c), None => JsValue::undefined() })
}
#[wasm_bindgen(js_name = getInPreloadFn)]
pub fn get_in_preload_fn() -> bool { lazuli_router::routing::getInPreloadFn() }
#[wasm_bindgen(js_name = setInPreloadFn)]
pub fn set_in_preload_fn(value: bool) { lazuli_router::routing::setInPreloadFn(value) }

/// A JS route definition, or an array of them, as definitions (objects only, as the TS's `def && typeof def ===
/// "object"`); a definition with no path gets `path = ""` written back, as `createBranches` does
pub(super) fn definition_list(d: &JsValue) -> R<Vec<RouteDefinition>> {
    if unsafe { is_array(d) } { items(d).iter().filter(|x| unsafe { is_object(x) }).map(|x| definition_of(x, true)).collect() }
    else if unsafe { is_object(d) } { Ok(vec![definition_of(d, true)?]) } else { Ok(vec![]) }
}

/// A JS Standard Schema (`schema["~standard"].validate`), synchronous as `validateSearch` requires: `{ value }`, or
/// `{ issues }`; a promise is refused, as the TS's `validateSearch` refuses one
fn schema_of(v: &JsValue) -> Option<lazuli_router::types::StandardSchemaV1> {
    if v.is_undefined() || v.is_null() { return None }
    let s = v.clone();
    Some(Func::from_rc(Rc::new(move |raw: &Value| {
        let r = unsafe { validate_(&s, &out(raw)) };
        if unsafe { is_promise_(&r) } { return Err(port::Thrown::new(lazuli_signals::core::error::JsError("Async Standard Schema validation is not supported for search params".into()))) }
        let issues = prop(&r, "issues");
        Ok(if unsafe { crate::web::truthy(&issues) } {
            let n = unsafe { crate::web::length(&issues) } as usize;
            lazuli_router::types::StandardSchemaResult::Issues((0..n).map(|i| unsafe { to_string(&prop(&crate::web::at(&issues, i as f64), "message")) }).collect())
        } else { lazuli_router::types::StandardSchemaResult::Value(val(&prop(&r, "value"))) })
    })))
}
#[allow(improper_ctypes)]
unsafe extern "C" {
    #[link_name = "js:= $0[\"~standard\"].validate($1)"]
    fn validate_(schema: &JsValue, value: &JsValue) -> JsValue;
    #[link_name = "js:= $0 instanceof Promise"]
    fn is_promise_(v: &JsValue) -> bool;
}
