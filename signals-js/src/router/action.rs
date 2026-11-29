//! `src/data/action.ts`'s exports (`formAction`, `useSubmissions`, `useAction`) on
//! lazuli-router's port. An action is a JS function, as the TS's is: called with `this` `{ r: router, f: form }` and
//! the submission's arguments, with `url`, `base`, `with`, `onSubmit`, `onSettled`, and `toString` giving its URL
//! (what `<form action={add}>` renders). Its mutation is JS's: a form's fields reach it as the browser's `FormData` or
//! `URLSearchParams`. A submission is the TS's record (`input`, `result`, `error`, `url`, `clear`, `retry`): the same
//! JS object for the same record. (`deprecated.ts`'s `action`, `formAction`'s old name, isn't exported: this module is
//! `@solidjs/signals` too, whose `action` is the core primitive.)
#![allow(improper_ctypes, clashing_extern_declarations)]
use super::routing::router_of;
use crate::web::{at, computed_result, err_in, func, js_fn_args, js_fn1, js_fn0, length, new_array, out, push, rethrow, val};
use lazuli_router::data::action::{self as a, ActionOptions, ActionThis, FormAction, FormDataValue, SearchParamsValue};
use lazuli_router::types::Submission;
use port::{Func, Thrown, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use wasm_bindgen::prelude::*;

type R<T> = Result<T, Thrown>;

unsafe extern "C" {
    #[link_name = "js:= ($0[$1] = $2, undefined)"]
    fn set_(o: &JsValue, k: &str, v: &JsValue);
    #[link_name = "js:= ({})"]
    fn new_object() -> JsValue;
    #[link_name = "js:= $0[$1]"]
    fn get_(o: &JsValue, k: &str) -> JsValue;
    #[link_name = "js:= String($0)"]
    fn to_string(v: &JsValue) -> String;
    #[link_name = "js:= typeof $0 === \"string\""]
    fn is_string(v: &JsValue) -> bool;
    #[link_name = "js:= $0 !== null && typeof $0 === \"object\""]
    fn is_object(v: &JsValue) -> bool;
    #[link_name = "js:= typeof $0 === \"function\""]
    fn is_function(v: &JsValue) -> bool;
    /// a function that hands `call` its `this` and arguments
    #[link_name = "js:= ((call) => function (...args) { return call(this, args); })($0)"]
    fn with_this(call: &JsValue) -> JsValue;
    #[link_name = "js:= new URLSearchParams($0)"]
    fn search_params(pairs: &JsValue) -> JsValue;
    #[link_name = "js:= ((read, track) => new Proxy([], { get(_, p) { return p === track ? read() : read()[p]; }, has(_, p) { return p in read(); } }))($0, $1)"]
    fn submissions_proxy(read: &JsValue, track: &JsValue) -> JsValue;
    #[link_name = "js:= ((s) => s.split(\"\").reduce((a, b) => ((a << 5) - a + b.charCodeAt(0)) | 0, 0))(String($0))"]
    fn hash_source(f: &JsValue) -> f64;
}

port::thread_local! {
    /// a submission's JS object, by the record's id
    static SUBMISSIONS: RefCell<HashMap<u64, JsValue>> = RefCell::new(HashMap::new());
}

/// an argument as the mutation (JS) gets it: a form's fields as the browser's own objects
fn arg_js(v: &Value) -> JsValue {
    if v.is::<FormDataValue>() { return crate::web::js(v.get::<FormDataValue>().0.to_js()) }
    if v.is::<SearchParamsValue>() {
        let pairs = unsafe { new_array() };
        for (k, x) in v.get::<SearchParamsValue>().0.entries() { unsafe { push(&pairs, &crate::web::pair(JsValue::from_str(&k), JsValue::from_str(&x))) } }
        return unsafe { search_params(&pairs) };
    }
    out(v)
}
fn args_of(a: &JsValue) -> Vec<Value> { (0..unsafe { length(a) } as usize).map(|i| val(&unsafe { at(a, i as f64) })).collect() }

/// a submission as the TS's record
pub(super) fn submission_js(s: &Submission) -> JsValue {
    if let Some(j) = SUBMISSIONS.with(|m| m.borrow().get(&s.id).cloned()) { return j }
    let o = unsafe { new_object() };
    let input = unsafe { new_array() };
    for v in &s.input { unsafe { push(&input, &arg_js(v)) } }
    let (clear, retry) = (s.clear.clone(), s.retry.clone());
    unsafe {
        set_(&o, "input", &input);
        set_(&o, "url", &JsValue::from_str(&s.url));
        set_(&o, "result", &s.result.as_ref().map(out).unwrap_or(JsValue::undefined()));
        set_(&o, "error", &s.error.as_ref().map(out).unwrap_or(JsValue::undefined()));
        set_(&o, "clear", &js_fn0(move || { clear()?; Ok(JsValue::undefined()) }));
        set_(&o, "retry", &js_fn0(move || Ok(crate::web::promise_js(&retry()?))));
    }
    SUBMISSIONS.with(|m| m.borrow_mut().insert(s.id, o.clone()));
    o
}

/// `this` of a call: `{ r: router, f: form }`
fn this_of(this: &JsValue) -> R<ActionThis> {
    if !unsafe { is_object(this) } { return Err(Thrown::new(port::TypeError("a form action is called with `this` { r: router } (useAction, or a form's submit)".into()))) }
    let r = router_of(&unsafe { get_(this, "r") })?;
    let f = unsafe { get_(this, "f") };
    let f = if unsafe { is_object(&f) } { Some(lazuli_universal::claims::Element { node: val(&f), host: lazuli_web::dom_host() }) } else { None };
    Ok(ActionThis { r, f })
}

/// a form action as the TS's: a function with its URL and methods
fn action_js(fa: FormAction) -> JsValue {
    let c = fa.clone();
    let f = unsafe { with_this(&js_fn_args(move |a| {
        let this = unsafe { at(&a, 0.0) };
        let args = args_of(&unsafe { at(&a, 1.0) });
        Ok(crate::web::promise_js(&c.call(&this_of(&this)?, &args)?))
    })) };
    let (c1, c2, c3, c4) = (fa.clone(), fa.clone(), fa.clone(), fa.clone());
    let (me1, me2) = (f.clone(), f.clone());
    unsafe {
        set_(&f, "url", &JsValue::from_str(fa.url()));
        set_(&f, "base", &JsValue::from_str(fa.base()));
        set_(&f, "toString", &js_fn0(move || Ok(JsValue::from_str(&c1.to_url()?))));
        set_(&f, "with", &js_fn_args(move |a| Ok(action_js(c2.with(&args_of(&a))?))));
        set_(&f, "onSubmit", &js_fn1(move |h| {
            let h = func(&h);
            c3.onSubmit(Rc::new(move |args: &[Value]| {
                let arr = unsafe { new_array() };
                for v in args { unsafe { push(&arr, &arg_js(v)) } }
                h.apply(&JsValue::undefined(), arr.unchecked_ref()).map(|_| ()).map_err(err_in)
            }))?;
            Ok(me1.clone())
        }));
        set_(&f, "onSettled", &js_fn1(move |h| {
            let h = func(&h);
            c4.onSettled(Rc::new(move |s: &Submission| h.call1(&JsValue::undefined(), &submission_js(s)).map(|_| ()).map_err(err_in)))?;
            Ok(me2.clone())
        }));
    }
    f
}

/// `formAction(fn, name | { name })`: the mutation is JS's; an unnamed client action is named by a hash of its
/// source, as the TS names it (a server function's own `url` is kept)
fn form_action(f: JsValue, options: JsValue) -> R<JsValue> {
    super::query::install_seams();
    let name = if unsafe { is_string(&options) } { Some(unsafe { to_string(&options) }) }
        else if unsafe { is_object(&options) } { let n = unsafe { get_(&options, "name") }; (!n.is_undefined()).then(|| unsafe { to_string(&n) }) }
        else { None };
    let own = unsafe { get_(&f, "url") };
    let url = (!own.is_undefined() && !own.is_null()).then(|| unsafe { to_string(&own) });
    let name = name.filter(|n| !n.is_empty()).or_else(|| (!lazuli_router::utils::isServer()).then(|| (unsafe { hash_source(&f) } as i32).to_string()));
    let fj = func(&f);
    let m: a::Mutation = Func::from_rc(Rc::new(move |args: &[Value]| {
        let arr = unsafe { new_array() };
        for v in args { unsafe { push(&arr, &arg_js(v)) } }
        computed_result(val(&fj.apply(&JsValue::undefined(), arr.unchecked_ref()).map_err(err_in)?))
    }));
    Ok(action_js(a::formAction(m, ActionOptions { name, url })))
}

#[wasm_bindgen(js_name = formAction)]
pub fn form_action_js(f: JsValue, options: JsValue) -> Result<JsValue, JsValue> { rethrow(form_action(f, options)) }

/// the action behind a JS action function
fn action_of(f: &JsValue) -> R<FormAction> {
    // (its URL finds it in the registry: every action made here is registered on the client)
    if !unsafe { is_function(f) } { return Err(Thrown::new(port::TypeError("not a form action".into()))) }
    let url = unsafe { to_string(&get_(f, "url")) };
    let base = unsafe { to_string(&get_(f, "base")) };
    a::registered(&url).or_else(|| a::registered(&base)).ok_or_else(|| Thrown::new(port::TypeError("a form action made elsewhere (not this router's formAction)".into())))
}

/// `useSubmissions(fn, filter?)`: the TS's tracked array of submissions
#[wasm_bindgen(js_name = useSubmissions)]
pub fn use_submissions(f: JsValue, filter: JsValue) -> Result<JsValue, JsValue> {
    let fa = rethrow(action_of(&f))?;
    let filter: Option<Rc<dyn Fn(&[Value]) -> bool>> = if unsafe { is_function(&filter) } {
        let fj = func(&filter);
        Some(Rc::new(move |input: &[Value]| {
            let arr = unsafe { new_array() };
            for v in input { unsafe { push(&arr, &arg_js(v)) } }
            fj.call1(&JsValue::undefined(), &arr).map(|r| r.is_truthy()).unwrap_or(false)
        }))
    } else { None };
    let read = rethrow(a::useSubmissions(&fa, filter))?;
    let read_js = js_fn0(move || {
        let arr = unsafe { new_array() };
        for s in read()? { unsafe { push(&arr, &submission_js(&s)) } }
        Ok(arr)
    });
    Ok(unsafe { submissions_proxy(&read_js, &crate::exports::track_symbol()) })
}

/// `useAction(action)` (deprecated)
#[wasm_bindgen(js_name = useAction)]
pub fn use_action(f: JsValue) -> Result<JsValue, JsValue> {
    let fa = rethrow(action_of(&f))?;
    let call = rethrow(a::useAction(&fa))?;
    Ok(js_fn_args(move |args| Ok(crate::web::promise_js(&call(&args_of(&args))?))))
}
