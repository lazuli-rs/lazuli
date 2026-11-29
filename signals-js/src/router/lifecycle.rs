//! `src/lifecycle.ts`'s exports: `createBeforeLeave` (a JS `{ subscribe, confirm }`)
#![allow(improper_ctypes, clashing_extern_declarations)]
use crate::web::{call2, func, js_fn0, js_fn1, js_fn_args, out, prop, truthy, val};
use lazuli_router::lifecycle::{createBeforeLeave, BeforeLeaveLifecycle};
use lazuli_router::types::{BeforeLeaveEventArgs, BeforeLeaveListener, NavigateOptions, NavigateTo};
use port::Func;
use std::rc::Rc;
use wasm_bindgen::prelude::*;

unsafe extern "C" {
    #[link_name = "js:= typeof $0 === \"number\""]
    fn is_number(v: &JsValue) -> bool;
    #[link_name = "js:= String($0)"]
    fn to_string(v: &JsValue) -> String;
    #[link_name = "js:= ({})"]
    fn new_object() -> JsValue;
    #[link_name = "js:= ($0[$1] = $2, undefined)"]
    fn set_(o: &JsValue, k: &str, v: &JsValue);
    #[link_name = "js:= $0[$1]"]
    fn at(a: &JsValue, i: f64) -> JsValue;
    #[link_name = "js:= ({ to: $0, options: $1, from: $2, preventDefault: $3, retry: $4, get defaultPrevented() { return $5(); } })"]
    fn event_obj(to: &JsValue, options: &JsValue, from: &JsValue, prevent: &JsValue, retry: &JsValue, prevented: &JsValue) -> JsValue;
}

/// `string | number` (where `navigate` goes)
pub(super) fn to_of(v: &JsValue) -> NavigateTo {
    // (a paths node routes by its brand, its logical path: `toString` is the display href)
    if unsafe { is_number(v) } { NavigateTo::Delta(v.as_f64().unwrap_or(0.0)) } else { NavigateTo::Path(unsafe { super::factory::logical_path(v) }) }
}
pub(super) fn to_js(t: &NavigateTo) -> JsValue { match t { NavigateTo::Delta(d) => JsValue::from_f64(*d), NavigateTo::Path(p) => JsValue::from_str(p) } }

fn opt_bool(v: JsValue) -> Option<bool> { if v.is_undefined() { None } else { Some(unsafe { truthy(&v) }) } }
/// `Partial<NavigateOptions>`
pub(super) fn options_of(o: &JsValue) -> Option<NavigateOptions> {
    if o.is_undefined() || o.is_null() { return None }
    let state = prop(o, "state");
    Some(NavigateOptions { resolve: opt_bool(prop(o, "resolve")), replace: opt_bool(prop(o, "replace")), scroll: opt_bool(prop(o, "scroll")), state: if state.is_undefined() { None } else { Some(val(&state)) } })
}
/// the options as a JS object, with the fields that were given
pub(super) fn options_js(o: &Option<NavigateOptions>) -> JsValue {
    let Some(o) = o else { return JsValue::undefined() };
    let j = unsafe { new_object() };
    for (k, v) in [("resolve", o.resolve), ("replace", o.replace), ("scroll", o.scroll)] { if let Some(b) = v { unsafe { set_(&j, k, &JsValue::from_bool(b)) } } }
    if let Some(s) = &o.state { unsafe { set_(&j, "state", &out(s)) } }
    j
}

/// A JS `Navigator` as a Rust one
pub(super) fn navigator_of(f: &JsValue) -> lazuli_router::types::Navigator {
    let f = func(f);
    Func::from_rc(Rc::new(move |to: NavigateTo, options: Option<NavigateOptions>| call2(&f, &to_js(&to), &options_js(&options)).map(|_| ())))
}

fn event_js(e: &BeforeLeaveEventArgs) -> JsValue {
    let (p, q, retry) = (e.prevented.clone(), e.prevented.clone(), e.retry.clone());
    let prevent = js_fn0(move || { p.set(true); Ok(JsValue::undefined()) });
    let retry = js_fn1(move |force| { retry(if force.is_undefined() { None } else { Some(unsafe { truthy(&force) }) })?; Ok(JsValue::undefined()) });
    let prevented = js_fn0(move || Ok(JsValue::from_bool(q.get())));
    unsafe { event_obj(&to_js(&e.to), &options_js(&e.options), &out(&e.from), &prevent, &retry, &prevented) }
}

/// A leave lifecycle as its JS object (`{ subscribe, confirm }`)
pub(super) fn lifecycle_js(l: BeforeLeaveLifecycle) -> JsValue {
    let o = unsafe { new_object() };
    let ls = l.clone();
    unsafe { set_(&o, "subscribe", &js_fn1(move |listener| {
        let f = func(&prop(&listener, "listener"));
        let unsubscribe = ls.subscribe(BeforeLeaveListener {
            listener: Func::from_rc(Rc::new(move |e: &BeforeLeaveEventArgs| crate::web::call1(&f, &event_js(e)).map(|_| ()))),
            location: val(&prop(&listener, "location")),
            navigate: navigator_of(&prop(&listener, "navigate")),
        });
        // (`listeners.delete(listener)`'s answer, which the TS's unsubscribe returns: whether it was there)
        Ok(js_fn0(move || { unsubscribe(); Ok(JsValue::from_bool(true)) }))
    })) };
    unsafe { set_(&o, "confirm", &js_fn_args(move |args| {
        let (to, options) = (unsafe { at(&args, 0.0) }, unsafe { at(&args, 1.0) });
        Ok(JsValue::from_bool(l.confirm(to_of(&to), options_of(&options))?))
    })) };
    o
}

#[wasm_bindgen(js_name = createBeforeLeave)]
pub fn create_before_leave() -> JsValue { lifecycle_js(createBeforeLeave()) }

/// `useBeforeLeave(listener)`
#[wasm_bindgen(js_name = useBeforeLeave)]
pub fn use_before_leave(listener: JsValue) -> Result<(), JsValue> {
    let f = func(&listener);
    crate::web::rethrow(lazuli_router::lifecycle::useBeforeLeave(Func::from_rc(Rc::new(move |e: &BeforeLeaveEventArgs| crate::web::call1(&f, &event_js(e)).map(|_| ())))))
}
