//! `src/routers/history.ts`'s exports: `browserHistory`, `hashHistory`, `memoryHistory`, `hashParser`,
//! `saveCurrentDepth` (a history adapter as the TS's JS object: `{ get, set, init, utils }`)
//!
//! Not yet: `utils.beforeLeave` is a plain `{}` slot here, not the adapter's own (the guard a router puts there
//! reaches the Rust history once the router is the port's: phase 2).
#![allow(improper_ctypes, clashing_extern_declarations)]
use crate::web::{call1, func, js_fn0, js_fn1, out, prop, rethrow, truthy, val};
use lazuli_router::routers::history::{self as h, MemoryHistoryAdapter, RouterHistory};
use lazuli_router::types::{HistoryValue, LocationChange};
use port::Func;
use std::rc::Rc;
use wasm_bindgen::prelude::*;

unsafe extern "C" {
    #[link_name = "js:= String($0)"]
    fn to_string(v: &JsValue) -> String;
    #[link_name = "js:= typeof $0 === \"string\""]
    fn is_string(v: &JsValue) -> bool;
    #[link_name = "js:= ({})"]
    fn new_object() -> JsValue;
    #[link_name = "js:= ($0[$1] = $2, undefined)"]
    fn set_(o: &JsValue, k: &str, v: &JsValue);
}

fn opt_bool(v: JsValue) -> Option<bool> { if v.is_undefined() { None } else { Some(unsafe { truthy(&v) }) } }

/// A JS `LocationChange` (`{ value, replace?, scroll?, state?, rawPath?, _navigation? }`)
fn change_of(c: &JsValue) -> LocationChange {
    let (state, raw, nav) = (prop(c, "state"), prop(c, "rawPath"), prop(c, "_navigation"));
    LocationChange {
        value: unsafe { to_string(&prop(c, "value")) },
        replace: opt_bool(prop(c, "replace")),
        scroll: opt_bool(prop(c, "scroll")),
        state: if state.is_undefined() { None } else { Some(val(&state)) },
        rawPath: if raw.is_undefined() { None } else { Some(unsafe { to_string(&raw) }) },
        _navigation: nav.as_f64(),
        _id: None,
    }
}
fn value_js(v: &HistoryValue) -> JsValue {
    match v {
        HistoryValue::Path(p) => JsValue::from_str(p),
        HistoryValue::Change(c) => {
            let o = unsafe { new_object() };
            unsafe { set_(&o, "value", &JsValue::from_str(&c.value)) };
            unsafe { set_(&o, "state", &c.state.as_ref().map(out).unwrap_or(JsValue::undefined())) };
            o
        }
    }
}
fn value_of(v: &JsValue) -> Option<HistoryValue> {
    if v.is_undefined() { None } else if unsafe { is_string(v) } { Some(HistoryValue::Path(unsafe { to_string(v) })) } else { Some(HistoryValue::Change(change_of(v))) }
}

fn history_js(hs: &RouterHistory, o: &JsValue) {
    let (get, set) = (hs.get.clone(), hs.set.clone());
    unsafe { set_(o, "get", &js_fn0(move || Ok(value_js(&get()?)))) };
    unsafe { set_(o, "set", &js_fn1(move |c| { set(&change_of(&c))?; Ok(JsValue::undefined()) })) };
    if let Some(init) = hs.init.clone() {
        unsafe { set_(o, "init", &js_fn1(move |notify| {
            let f = func(&notify);
            let stop = init(Func::from_rc(Rc::new(move |v: Option<HistoryValue>| call1(&f, &v.as_ref().map(value_js).unwrap_or(JsValue::undefined())).map(|_| ()))))?;
            Ok(js_fn0(move || { stop()?; Ok(JsValue::undefined()) }))
        })) };
    }
    if let Some(u) = &hs.utils {
        let utils = unsafe { new_object() };
        if let Some(go) = u.go.clone() { unsafe { set_(&utils, "go", &js_fn1(move |d| { go(d.as_f64().unwrap_or(0.0))?; Ok(JsValue::undefined()) })) } }
        if let Some(r) = u.renderPath.clone() { unsafe { set_(&utils, "renderPath", &js_fn1(move |p| Ok(JsValue::from_str(&r(&to_string(&p)))))) } }
        if let Some(p) = u.parsePath.clone() { unsafe { set_(&utils, "parsePath", &js_fn1(move |s| Ok(JsValue::from_str(&p(&to_string(&s))?)))) } }
        if u.beforeLeave.is_some() { unsafe { set_(&utils, "beforeLeave", &new_object()) } }
        unsafe { set_(o, "utils", &utils) };
    }
}

#[wasm_bindgen(js_name = browserHistory)]
pub fn browser_history() -> Result<JsValue, JsValue> {
    let hs = rethrow(h::browserHistory())?;
    let o = unsafe { new_object() };
    history_js(&hs, &o);
    Ok(o)
}

#[wasm_bindgen(js_name = hashHistory)]
pub fn hash_history() -> Result<JsValue, JsValue> {
    let hs = rethrow(h::hashHistory())?;
    let o = unsafe { new_object() };
    history_js(&hs, &o);
    Ok(o)
}

#[wasm_bindgen(js_name = hashParser)]
pub fn hash_parser(s: JsValue) -> Result<JsValue, JsValue> { rethrow(h::hashParser(&unsafe { to_string(&s) })).map(|p| JsValue::from_str(&p)) }

#[wasm_bindgen(js_name = saveCurrentDepth)]
pub fn save_current_depth() { h::saveCurrentDepth() }

#[wasm_bindgen(js_name = memoryHistory)]
pub fn memory_history(initial: JsValue) -> JsValue {
    let m: MemoryHistoryAdapter = h::memoryHistory(&if initial.is_undefined() { "/".to_string() } else { unsafe { to_string(&initial) } });
    let o = unsafe { new_object() };
    history_js(&m.history, &o);
    let (go, back, forward, listen) = (m.go.clone(), m.back.clone(), m.forward.clone(), m.listen.clone());
    unsafe { set_(&o, "go", &js_fn1(move |d| { go(d.as_f64().unwrap_or(0.0))?; Ok(JsValue::undefined()) })) };
    unsafe { set_(&o, "back", &js_fn0(move || { back()?; Ok(JsValue::undefined()) })) };
    unsafe { set_(&o, "forward", &js_fn0(move || { forward()?; Ok(JsValue::undefined()) })) };
    let l2 = listen.clone();
    let listen_js = move |listener: JsValue| -> JsValue {
        let f = func(&listener);
        let stop = l2(Func::from_rc(Rc::new(move |v: &str| call1(&f, &JsValue::from_str(v)).map(|_| ()))));
        js_fn0(move || { stop()?; Ok(JsValue::undefined()) })
    };
    let lj = Rc::new(listen_js);
    let lj2 = lj.clone();
    unsafe { set_(&o, "listen", &js_fn1(move |l| Ok(lj(l)))) };
    // (`init: listen`: the same function)
    unsafe { set_(&o, "init", &js_fn1(move |l| Ok(lj2(l)))) };
    o
}
