//! `src/routing.ts`'s exports, so far its route tables: `createRoutes`, `createBranch`, `createBranches`,
//! `getRouteMatches`, `mergeParams`.
//!
//! The JS objects are the TS's: a route is `{ key, component, preload, info, originalPath, pattern, matcher }`, the
//! same JS object wherever the same route is (branches share their parents'), and a branch built from JS routes
//! (`createBranch(routes)`) keeps that array and calls each route's own `matcher`, as the TS does.
#![allow(improper_ctypes, clashing_extern_declarations)]
use super::utils::{filters_of, path_match_js};
use crate::web::{call1, func, is_fn, is_object, js_fn1, new_array, out, prop, push, rethrow, set_prop, val, R};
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
        else if unsafe { is_fn(&c) } { Some(RouteChildren::Lazy(val(&c))) }
        else if unsafe { is_array(&c) } {
            // (a child that is not an object is skipped, as the TS's `def && typeof def === "object"`)
            Some(RouteChildren::Many(items(&c).iter().filter(|x| unsafe { is_object(x) }).map(|x| definition_of(x, pathless)).collect::<R<_>>()?))
        }
        else { Some(RouteChildren::One(Box::new(definition_of(&c, pathless)?))) };
    Ok(RouteDefinition {
        key: val(d),
        path,
        matchFilters: filters_of(&prop(d, "matchFilters"))?,
        preload: opt(prop(d, "preload")),
        children,
        component: opt(prop(d, "component")),
        // (search params: their schema comes with useSearchParams, phase 2)
        search: None,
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
        set(&o, "component", &opt_out(&route.component));
        set(&o, "preload", &opt_out(&route.preload));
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
        component: opt(prop(o, "component")),
        preload: opt(prop(o, "preload")),
        info: opt(prop(o, "info")),
        matchFilters: None,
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
