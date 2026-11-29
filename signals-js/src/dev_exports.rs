//! The development tier's JS exports, on top of lazuli-signals' dev.rs: `DEV` (Solid's `Dev`: `hooks`,
//! `getChildren`, `getSignals`, `getParent`, `getSources`, `getObservers`, `setSignal`, `report`, `guideUrl`),
//! `setConsoleFooter` and `forgetThrownRead`. `OBSERVE` (the observe tier): the diagnostics channel and owner
//! exclusion; its records channel and attribution slot are not ported (reading them throws).
//!
//! Nodes cross as the objects themselves (`node_js`), so `DEV.getSignals(getOwner())[0]._owner === getOwner()`.
//! `DEV.hooks` is a plain object whose five properties are accessors: assigning a function installs it in dev.rs,
//! assigning anything else removes it. A diagnostic event crosses as a plain object with the TypeScript's fields
//! (the same object for the same event each time), carrying the Rust event under a hidden key for `DEV.report`.
#![allow(improper_ctypes, clashing_extern_declarations)]
use crate::web::{at, call_js, func, is_fn, is_object, js_fn0, js_fn1, js_fn_args, new_array, node_js, node_of, opt_str, out, prop, push,
    raw, set_prop, val, R};
use lazuli_signals::core::dev::{self, DiagnosticEvent, Entry};
use lazuli_signals::core::types::N;
use port::web::JsAny;
use port::{Array, Func, Slot, Thrown, Value, WeakMap};
use std::rc::Rc;
use wasm_bindgen::prelude::*;

unsafe extern "C" {
    #[link_name = "js:= ({})"]
    fn new_object() -> JsValue;
    // the hooks object: each property an accessor that tells Rust what was assigned (`set([key, value])`)
    #[link_name = "js:= ((set) => { const h = {}; for (const k of [\"onOwner\", \"onGraph\", \"onUpdate\", \"onStoreNodeUpdate\", \"onRead\"]) { let v; Object.defineProperty(h, k, { get: () => v, set: (x) => { v = x; set([k, x]); }, enumerable: true, configurable: true }); } return h; })($0)"]
    fn hooks_object(set: &JsValue) -> JsValue;
    #[link_name = "js:= (Object.defineProperty($0, \"@lazuli/entry\", { value: $1, enumerable: false }), undefined)"]
    fn hide(o: &JsValue, v: &JsValue);
    #[link_name = "js:= $0 !== null && typeof $0 === \"object\" && Object.prototype.hasOwnProperty.call($0, \"@lazuli/entry\")"]
    fn has_hidden(o: &JsValue) -> bool;
    #[link_name = "js:= $0[\"@lazuli/entry\"]"]
    fn hidden(o: &JsValue) -> JsValue;
    #[link_name = "js:= Object.entries($0)"]
    fn entries(o: &JsValue) -> JsValue;
    // `DiagnosticCapture`: `events` a getter (the events so far, live), `clear()`, `stop()`
    #[link_name = "js:= ((get, clear, stop) => ({ get events() { return get(); }, clear, stop }))($0, $1, $2)"]
    fn capture_object(get: &JsValue, clear: &JsValue, stop: &JsValue) -> JsValue;
    // a property of the observe tier this build does not have: reading it throws, naming it (fail fast)
    #[link_name = "js:= (Object.defineProperty($0, $1, { get() { throw new Error(`lazuli: OBSERVE.${$1} is not ported (the attribution tier)`); }, enumerable: true }), undefined)"]
    fn unported_prop(o: &JsValue, key: &JsValue);
}

port::thread_local! {
    static DEV_OBJECT: Slot<Option<JsValue>> = Slot::new(None);
    /// the JS object of each event (the same each time it crosses)
    static ENTRIES: WeakMap<Entry, JsAny> = WeakMap::new();
}

/// what an array of nodes is to JS
fn nodes_js(a: &Array<N>) -> JsValue {
    let arr = unsafe { new_array() };
    a.for_each(|n| unsafe { push(&arr, &node_js(&n)) });
    arr
}
/// a graph value (`onGraph`, `getSignals`): a signal node as the node itself, a store as the value it is
fn graph_value_js(v: &Value) -> JsValue { if v.is::<N>() { node_js(&v.get::<N>()) } else { out(v) } }
fn owner_js(o: Option<&N>) -> JsValue { o.map(node_js).unwrap_or(JsValue::NULL) }
fn str_js(s: &str) -> JsValue { JsValue::from_str(s) }
fn set(o: &JsValue, k: &str, v: &JsValue) { unsafe { set_prop(o, &str_js(k), v) } }

/// a diagnostic event as the plain object Solid's listeners and `DEV.report` see
pub(crate) fn entry_js(e: &Entry) -> JsValue {
    if let Some(j) = ENTRIES.with(|m| m.get(e)) { return crate::web::js(j.0) }
    let o = unsafe { new_object() };
    set(&o, "sequence", &JsValue::from_f64(e.sequence.get() as f64));
    set(&o, "code", &str_js(&e.code));
    set(&o, "kind", &str_js(&e.kind));
    set(&o, "severity", &str_js(&e.severity));
    set(&o, "message", &str_js(&e.message));
    if let Some(s) = e.ownerId.get() { set(&o, "ownerId", &str_js(&s)) }
    if let Some(s) = e.ownerName.get() { set(&o, "ownerName", &str_js(&s)) }
    if let Some(s) = e.nodeName.get() { set(&o, "nodeName", &str_js(&s)) }
    if let Some(p) = e.ownerPath.get() {
        let arr = unsafe { new_array() };
        p.for_each(|n| unsafe { push(&arr, &str_js(&n)) });
        set(&o, "ownerPath", &arr);
    }
    if let Some(l) = e.loc.get() { set(&o, "loc", &str_js(&l)) }
    if let Some(d) = e.data.get() {
        let data = unsafe { new_object() };
        d.for_each(|k, v| set(&data, &k, &out(&v)));
        set(&o, "data", &data);
    }
    unsafe { hide(&o, &out(&Value::new(e.clone()))) }
    ENTRIES.with(|m| m.set(e.clone(), JsAny(raw(&o))));
    o
}
/// a JS event as the Rust event: the one it was made from, or (a host's own object) one built from its fields
fn entry_of(o: &JsValue) -> Entry {
    if unsafe { has_hidden(o) } {
        let v = val(&unsafe { hidden(o) });
        if v.is::<Entry>() { return v.get::<Entry>() }
    }
    port::Obj::new(event_of(o))
}
/// a host's event object (`OBSERVE.diagnostics.emit(event)`, `DEV.report`) as a new Rust event
fn event_of(o: &JsValue) -> DiagnosticEvent {
    let s = |k: &str| opt_str(o, k).unwrap_or_default();
    let e = DiagnosticEvent::new(&s("code"), &s("kind"), &s("severity"), &s("message"))
        .fields(opt_str(o, "ownerId"), opt_str(o, "ownerName"), opt_str(o, "nodeName"));
    e.sequence.set(prop(o, "sequence").as_f64().unwrap_or(0.0) as u32);
    let path = prop(o, "ownerPath");
    if unsafe { crate::web::is_array(&path) } {
        let a = Array::new();
        for i in 0..unsafe { crate::web::length(&path) } as usize { a.push(unsafe { at(&path, i as f64) }.as_string().unwrap_or_default()) }
        e.ownerPath.set(Some(a));
    }
    e.loc.set(opt_str(o, "loc"));
    let data = prop(o, "data");
    if unsafe { is_object(&data) } {
        let m = port::Map::new();
        let pairs = unsafe { entries(&data) };
        for i in 0..unsafe { crate::web::length(&pairs) } as usize {
            let kv = unsafe { at(&pairs, i as f64) };
            m.set(arg(&kv, 0).as_string().unwrap_or_default(), val(&arg(&kv, 1)));
        }
        e.data.set(Some(m));
    }
    e
}

/// a hook a JS caller assigned (`DEV.hooks[key] = f`): installed when it is a function, removed otherwise
fn install_hook(key: &str, f: &JsValue) {
    let h = dev::hooks();
    let fun = if unsafe { is_fn(f) } { Some(f.clone()) } else { None };
    // a throw out of a hook that has nowhere to go (onGraph: createSignal cannot throw) is reported, not lost
    let report = |e: Thrown| port::console::error("DEV.hooks.onGraph threw:", &[Value::new(e)]);
    match key {
        "onOwner" => h.onOwner.set(fun.map(|f| Func::from_rc(Rc::new(move |o: &N| call_js(&f, &JsValue::undefined(), &[&node_js(o)]).map(|_| ())) as Rc<dyn Fn(&N) -> R<()>>))),
        "onGraph" => h.onGraph.set(fun.map(|f| Func::from_rc(Rc::new(move |v: &Value, o: Option<&N>| {
            if let Err(e) = call_js(&f, &JsValue::undefined(), &[&graph_value_js(v), &owner_js(o)]) { report(e) }
        }) as Rc<dyn Fn(&Value, Option<&N>)>))),
        "onUpdate" => h.onUpdate.set(fun.map(|f| Func::from_rc(Rc::new(move || call_js(&f, &JsValue::undefined(), &[]).map(|_| ())) as Rc<dyn Fn() -> R<()>>))),
        "onStoreNodeUpdate" => h.onStoreNodeUpdate.set(fun.map(|f| Func::from_rc(Rc::new(move |s: &Value, p: &Value, v: &Value, prev: &Value| {
            call_js(&f, &JsValue::undefined(), &[&out(s), &out(p), &out(v), &out(prev)]).map(|_| ())
        }) as Rc<dyn Fn(&Value, &Value, &Value, &Value) -> R<()>>))),
        "onRead" => h.onRead.set(fun.map(|f| Func::from_rc(Rc::new(move |n: &N| call_js(&f, &JsValue::undefined(), &[&node_js(n)]).map(|_| ())) as Rc<dyn Fn(&N) -> R<()>>))),
        _ => {}
    }
}

fn arg(args: &JsValue, i: usize) -> JsValue { unsafe { at(args, i as f64) } }
/// a node argument: a node, or (`null`/`undefined`/anything else) a TypeError, as reading `_firstChild` of it would be
fn node_arg(v: &JsValue, what: &str) -> R<N> {
    if unsafe { is_object(v) } || unsafe { is_fn(v) } { Ok(node_of(v)) } else { Err(Thrown::new(port::TypeError(format!("DEV.{what}: expected a node")))) }
}

fn make_dev() -> JsValue {
    let o = unsafe { new_object() };
    let hooks = unsafe { hooks_object(&js_fn1(|kv: JsValue| {
        install_hook(&arg(&kv, 0).as_string().unwrap_or_default(), &arg(&kv, 1));
        Ok(JsValue::undefined())
    })) };
    set(&o, "hooks", &hooks);
    set(&o, "getChildren", &js_fn1(|owner| Ok(nodes_js(&dev::getChildren(&node_arg(&owner, "getChildren")?)))));
    set(&o, "getSignals", &js_fn1(|owner| {
        let arr = unsafe { new_array() };
        dev::getSignals(&node_arg(&owner, "getSignals")?).for_each(|v| unsafe { push(&arr, &graph_value_js(&v)) });
        Ok(arr)
    }));
    set(&o, "getParent", &js_fn1(|owner| Ok(owner_js(dev::getParent(&node_arg(&owner, "getParent")?).as_ref()))));
    set(&o, "getSources", &js_fn1(|c| Ok(nodes_js(&dev::getSources(&node_arg(&c, "getSources")?)))));
    set(&o, "getObservers", &js_fn1(|n| Ok(nodes_js(&dev::getObservers(&node_arg(&n, "getObservers")?)))));
    set(&o, "setSignal", &js_fn_args(|args| {
        dev::setDevSignal(&node_arg(&arg(&args, 0), "setSignal")?, val(&arg(&args, 1)))?;
        Ok(JsValue::undefined())
    }));
    set(&o, "report", &js_fn1(|e| { dev::reportDiagnosticEntry(&entry_of(&e)); Ok(JsValue::undefined()) }));
    set(&o, "guideUrl", &js_fn1(|code| Ok(str_js(&dev::guideUrl(&code.as_string().unwrap_or_default())))));
    o
}

/// `DEV`: the dev tier (devtools hooks, graph traversal, console reporting)
#[wasm_bindgen(js_name = DEV, constant)]
pub fn dev_export() -> JsValue {
    if let Some(d) = DEV_OBJECT.with(|d| d.get()) { return d }
    let d = make_dev();
    DEV_OBJECT.with(|s| s.set(Some(d.clone())));
    d
}

/// a `DiagnosticSubject | null | undefined` argument: a node, or none
fn subject_arg(v: &JsValue) -> Option<N> { if unsafe { is_object(v) } || unsafe { is_fn(v) } { Some(node_of(v)) } else { None } }
fn entries_js(a: &Array<Entry>) -> JsValue {
    let arr = unsafe { new_array() };
    a.for_each(|e| unsafe { push(&arr, &entry_js(&e)) });
    arr
}

fn make_observe() -> JsValue {
    let diagnostics = unsafe { new_object() };
    set(&diagnostics, "subscribe", &js_fn1(|l| {
        let l = func(&l);
        let listener: dev::DiagnosticListener = Func::from_rc(Rc::new(move |e: &Entry, subject: Option<&N>| {
            let subject = subject.map(node_js).unwrap_or(JsValue::undefined());
            // a throwing listener is reported, and the rest still hear the event (Solid's `emitDiagnostic`)
            if let Err(e) = call_js(&l, &JsValue::undefined(), &[&entry_js(e), &subject]) { port::console::error("", &[Value::new(e)]) }
        }));
        let unsubscribe = dev::diagnostics::subscribe(listener);
        Ok(js_fn0(move || { unsubscribe(); Ok(JsValue::undefined()) }))
    }));
    set(&diagnostics, "emit", &js_fn_args(|args| {
        let e = dev::diagnostics::emit(event_of(&arg(&args, 0)), subject_arg(&arg(&args, 1)).as_ref());
        Ok(entry_js(&e))
    }));
    set(&diagnostics, "capture", &js_fn0(|| {
        let c = dev::diagnostics::capture();
        let (c1, c2, c3) = (c.clone(), c.clone(), c);
        Ok(unsafe { capture_object(
            &js_fn0(move || Ok(entries_js(&c1.events))),
            &js_fn0(move || { c2.clear(); Ok(JsValue::undefined()) }),
            &js_fn0(move || Ok(entries_js(&dev::diagnostics::stop(&c3)))),
        ) })
    }));
    let o = unsafe { new_object() };
    set(&o, "diagnostics", &diagnostics);
    unsafe { unported_prop(&o, &str_js("records")) }
    unsafe { unported_prop(&o, &str_js("attribution")) }
    set(&o, "server", &unsafe { new_object() });
    set(&o, "exclude", &js_fn1(|owner| { dev::exclude(&node_arg(&owner, "exclude")?); Ok(JsValue::undefined()) }));
    set(&o, "include", &js_fn1(|owner| { dev::include(&node_arg(&owner, "include")?); Ok(JsValue::undefined()) }));
    set(&o, "isExcluded", &js_fn1(|s| Ok(JsValue::from_bool(dev::isExcluded(subject_arg(&s).as_ref())))));
    set(&o, "ownerPath", &js_fn1(|s| Ok(match dev::ownerPath(subject_arg(&s).as_ref()) {
        Some(p) => { let arr = unsafe { new_array() }; p.for_each(|n| unsafe { push(&arr, &str_js(&n)) }); arr }
        None => JsValue::undefined(),
    })));
    o
}

port::thread_local! { static OBSERVE_OBJECT: Slot<Option<JsValue>> = Slot::new(None); }
/// `OBSERVE`: the observe tier's diagnostics channel and owner exclusion. `records` and `attribution` (the
/// attribution engine's records channel and hook slot) are not ported: reading them throws.
#[wasm_bindgen(js_name = OBSERVE, constant)]
pub fn observe_export() -> JsValue {
    if let Some(d) = OBSERVE_OBJECT.with(|d| d.get()) { return d }
    let d = make_observe();
    OBSERVE_OBJECT.with(|s| s.set(Some(d.clone())));
    d
}

/// @internal The dev console footer seam: `footer(event)` is appended to the first console report of each code
/// (`undefined` unregisters and resets the once-per-code memory).
#[wasm_bindgen(js_name = setConsoleFooter)]
pub fn set_console_footer(footer: JsValue) -> Result<(), JsValue> {
    let f = if unsafe { is_fn(&footer) } {
        let f = func(&footer);
        Some(Func::from_rc(Rc::new(move |e: &Entry| match f.call1(&JsValue::undefined(), &entry_js(e)) {
            Ok(v) => v.as_string(),
            // a throwing footer is reported, and prints nothing
            Err(e) => { port::console::error("setConsoleFooter: the footer threw:", &[Value::new(crate::web::err_in(e))]); None }
        }) as Rc<dyn Fn(&Entry) -> Option<String>>))
    } else { None };
    dev::setConsoleFooter(f);
    Ok(())
}

/// @internal Dev CAUGHT_REACTIVE_READ (D-42): a runtime catch of a reactive read's throw is not a user catch.
#[wasm_bindgen(js_name = forgetThrownRead)]
pub fn forget_thrown_read() { dev::forgetThrownRead() }
