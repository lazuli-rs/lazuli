//! `src/utils.ts`'s exports
#![allow(improper_ctypes, clashing_extern_declarations)]
use lazuli_router::types::{MatchFilter, MatchFilters, PathMatch, SearchValue, SetSearchParams, SetSearchValue};
use lazuli_router::utils as u;
use crate::web::{call0, call1, func, is_fn, js_fn1, new_array, out, prop, push, rethrow, set_prop, truthy, R};
use port::{Func, Object, RegExp, Thrown, URL};
use std::rc::Rc;
use wasm_bindgen::prelude::*;

unsafe extern "C" {
    #[link_name = "js:= Object.keys($0)"]
    fn keys(o: &JsValue) -> JsValue;
    #[link_name = "js:= Array.isArray($0)"]
    fn is_array(v: &JsValue) -> bool;
    #[link_name = "js:= $0 instanceof RegExp"]
    fn is_regexp(v: &JsValue) -> bool;
    #[link_name = "js:= $0.length"]
    fn length(a: &JsValue) -> f64;
    #[link_name = "js:= $0[$1]"]
    fn at(a: &JsValue, i: f64) -> JsValue;
    #[link_name = "js:= String($0)"]
    fn to_string(v: &JsValue) -> String;
    #[link_name = "js:= ({})"]
    fn new_object() -> JsValue;
    #[link_name = "js:= Object.create(null)"]
    fn new_dict() -> JsValue;
    #[link_name = "js:= ({ ...$0 })"]
    fn spread(o: &JsValue) -> JsValue;
    #[link_name = "js:= $0.href"]
    fn href(url: &JsValue) -> String;
}

fn strings(a: &JsValue) -> Vec<String> { (0..unsafe { length(a) } as usize).map(|i| unsafe { to_string(&at(a, i as f64)) }).collect() }
fn opt_str(v: &JsValue) -> Option<String> { if v.is_undefined() || v.is_null() { None } else { Some(unsafe { to_string(v) }) } }
fn str_or_undefined(s: Option<String>) -> JsValue { s.map(|s| JsValue::from_str(&s)).unwrap_or(JsValue::undefined()) }

/// `matchFilters`: `{ [param]: string[] | RegExp | (s) => boolean }`
pub(super) fn filters_of(o: &JsValue) -> R<Option<MatchFilters>> {
    if o.is_undefined() || o.is_null() { return Ok(None) }
    let filters = MatchFilters::new();
    for key in strings(&unsafe { keys(o) }) {
        let f = prop(o, &key);
        let filter = if unsafe { is_array(&f) } { MatchFilter::List(strings(&f)) }
            else if unsafe { is_regexp(&f) } { MatchFilter::RegExp(Rc::new(RegExp::new(&opt_str(&prop(&f, "source")).unwrap_or_default(), &opt_str(&prop(&f, "flags")).unwrap_or_default())?)) }
            else if unsafe { is_fn(&f) } {
                let g = func(&f);
                MatchFilter::Fn(Func::from_rc(Rc::new(move |s: &str| call1(&g, &JsValue::from_str(s)).map(|v| unsafe { truthy(&out(&v)) }))))
            }
            else { MatchFilter::Str(unsafe { to_string(&f) }) };
        filters.set(key, filter);
    }
    Ok(Some(filters))
}

pub(super) fn path_match_js(m: Option<PathMatch>) -> JsValue {
    let Some(m) = m else { return JsValue::null() };
    let o = unsafe { new_object() };
    let params = unsafe { new_object() };
    m.params.for_each(|k, v| unsafe { set_prop(&params, &JsValue::from_str(&k), &JsValue::from_str(&v)) });
    // (`match.params[key] = value` on `{}`, as the TS: a param named `__proto__` sets the prototype there too)
    unsafe { set_prop(&o, &JsValue::from_str("path"), &JsValue::from_str(&m.path)) };
    unsafe { set_prop(&o, &JsValue::from_str("params"), &params) };
    o
}

#[wasm_bindgen(js_name = mockBase, constant)]
pub fn mock_base() -> JsValue { JsValue::from_str(u::mockBase) }

#[wasm_bindgen(js_name = normalizePath)]
pub fn normalize_path(path: JsValue, omit_slash: JsValue) -> JsValue { JsValue::from_str(&u::normalizePath(&unsafe { to_string(&path) }, unsafe { truthy(&omit_slash) })) }

#[wasm_bindgen(js_name = comparablePath)]
pub fn comparable_path(path: JsValue) -> JsValue { JsValue::from_str(&u::comparablePath(&unsafe { to_string(&path) })) }

#[wasm_bindgen(js_name = isUnderBase)]
pub fn is_under_base(pathname: JsValue, base: JsValue) -> bool { u::isUnderBase(&unsafe { to_string(&pathname) }, &unsafe { to_string(&base) }) }

#[wasm_bindgen(js_name = plainHref)]
pub fn plain_href(h: JsValue) -> JsValue {
    let Some(p) = u::plainHref(&unsafe { to_string(&h) }) else { return JsValue::undefined() };
    let o = unsafe { new_object() };
    for (k, v) in [("pathname", p.pathname), ("search", p.search), ("comparable", p.comparable)] { unsafe { set_prop(&o, &JsValue::from_str(k), &JsValue::from_str(&v)) } }
    o
}

#[wasm_bindgen(js_name = resolvePath)]
pub fn resolve_path(base: JsValue, path: JsValue, from: JsValue) -> JsValue {
    str_or_undefined(u::resolvePath(&unsafe { to_string(&base) }, &unsafe { to_string(&path) }, opt_str(&from).as_deref()))
}

#[wasm_bindgen(js_name = joinPaths)]
pub fn join_paths(from: JsValue, to: JsValue) -> JsValue { JsValue::from_str(&u::joinPaths(&unsafe { to_string(&from) }, &unsafe { to_string(&to) })) }

#[wasm_bindgen(js_name = invariant)]
pub fn invariant(value: JsValue, message: JsValue) -> Result<JsValue, JsValue> {
    let v = if value.is_undefined() || value.is_null() { None } else { Some(value) };
    rethrow(u::invariant(v, &unsafe { to_string(&message) }))
}

#[wasm_bindgen(js_name = extractSearchParams)]
pub fn extract_search_params(url: JsValue) -> Result<JsValue, JsValue> {
    let url = rethrow(URL::new(&unsafe { href(&url) }, None))?;
    // (as the TS: collected in a null-prototype object, then spread into a plain one, so `__proto__` is an own
    // property, not the prototype)
    let o = unsafe { new_dict() };
    u::extractSearchParams(&url).for_each(|k, v| {
        let jv = match v {
            SearchValue::One(s) => JsValue::from_str(&s),
            SearchValue::Many(all) => { let a = unsafe { new_array() }; for s in all { unsafe { push(&a, &JsValue::from_str(&s)) } } a }
        };
        unsafe { set_prop(&o, &JsValue::from_str(&k), &jv) }
    });
    Ok(unsafe { spread(&o) })
}

#[wasm_bindgen(js_name = createMatcher)]
pub fn create_matcher(path: JsValue, partial: JsValue, match_filters: JsValue) -> Result<JsValue, JsValue> {
    let filters = rethrow(filters_of(&match_filters))?;
    let partial = if partial.is_undefined() { None } else { Some(unsafe { truthy(&partial) }) };
    let m = u::createMatcher(&unsafe { to_string(&path) }, partial, filters);
    Ok(js_fn1(move |location| Ok(path_match_js(m(&unsafe { to_string(&location) })?))))
}

#[wasm_bindgen(js_name = createMemoObject)]
pub fn create_memo_object(f: JsValue) -> JsValue {
    let g = func(&f);
    let o = u::createMemoObject(Func::from_rc(Rc::new(move || {
        let v = call0(&g)?;
        Object::from_value(&v).ok_or_else(|| Thrown::new(lazuli_signals::core::error::JsError("createMemoObject: the function returned no object".into())))
    })));
    out(&o.to_value())
}

/// A JS `SetSearchParams` object (each value as `String(v)`)
pub(super) fn set_search_params_of(params: &JsValue) -> SetSearchParams {
    let mut set: SetSearchParams = vec![];
    for key in strings(&unsafe { keys(params) }) {
        let v = prop(params, &key);
        let value = if v.is_undefined() || v.is_null() { SetSearchValue::None }
            else if unsafe { is_array(&v) } { SetSearchValue::Many(strings(&v)) }
            else { SetSearchValue::One(unsafe { to_string(&v) }) };
        set.push((key, value));
    }
    set
}

#[wasm_bindgen(js_name = mergeSearchString)]
pub fn merge_search_string(search: JsValue, params: JsValue) -> JsValue {
    let mut set: SetSearchParams = vec![];
    for key in strings(&unsafe { keys(&params) }) {
        let v = prop(&params, &key);
        let value = if v.is_undefined() || v.is_null() { SetSearchValue::None }
            else if unsafe { is_array(&v) } { SetSearchValue::Many(strings(&v)) }
            else { SetSearchValue::One(unsafe { to_string(&v) }) };
        set.push((key, value));
    }
    JsValue::from_str(&u::mergeSearchString(&unsafe { to_string(&search) }, &set))
}

#[wasm_bindgen(js_name = expandOptionals)]
pub fn expand_optionals(pattern: JsValue) -> JsValue {
    let a = unsafe { new_array() };
    for p in u::expandOptionals(&unsafe { to_string(&pattern) }) { unsafe { push(&a, &JsValue::from_str(&p)) } }
    a
}
