//! The exports (limonite only).
#![allow(improper_ctypes, clashing_extern_declarations)]
use js_sys::{Function, Reflect};
use lazuli_signals::core::core as c;
use lazuli_signals::core::error::{ContextNotFoundError, JsError, NoOwnerError, NotReadyError, StatusError, TimeoutError};
use lazuli_signals::core::owner;
use lazuli_signals::core::r#async::Flight;
use lazuli_signals::core::scheduler;
use lazuli_signals::core::types::{disposable, Disposable, EqualsFn, NodeOptions, WriteArg, N};
use lazuli_signals::core::verdict;
use lazuli_signals::signals::{self as s, EffectOptions, SourceAccessor};
use port::web::{thrown_from_js, thrown_to_js, value_from_js, value_to_js, Js, JsAny};
use port::{Func, Promise, Slot, Thrown, Value, WeakMap};
use std::cell::Cell;
use std::rc::Rc;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

pub(crate) type R<T> = Result<T, Thrown>;

// ---- crossing the edge

pub(crate) fn raw(v: &JsValue) -> Js { unsafe { core::mem::transmute_copy(v) } }
pub(crate) fn js(r: Js) -> JsValue { unsafe { core::mem::transmute(r) } }
/// a JS value as a `Value`
pub(crate) fn val(v: &JsValue) -> Value { value_from_js(raw(v)) }
/// a `Value` as the JS value it is
/// (a caught error held as a value is the thrown JS value)
/// (a Rust array, an accessor or a flight as the JS array, function or promise/iterable JS sees: the same JS object
/// for the same `Value` each time, and the JS value it came from for one that came from JS)
pub(crate) fn out(v: &Value) -> JsValue {
    if v.is::<JsAny>() { return js(v.get::<JsAny>().0) }
    if v.is::<Thrown>() { return err_out(v.get::<Thrown>()) }
    if v.is::<port::Array<Value>>() || v.is::<SourceAccessor>() || v.is::<s::Accessor>() || v.is::<Flight>() {
        if let Some(j) = CONV.with(|m| m.get(v)) { return js(j.0) }
        let j = if v.is::<port::Array<Value>>() {
            let a = v.get::<port::Array<Value>>();
            let arr = unsafe { new_array() };
            for i in 0..a.len() { unsafe { push(&arr, &a.get(i).map(|x| out(&x)).unwrap_or(JsValue::undefined())) } }
            arr
        } else if v.is::<SourceAccessor>() { accessor_js(&v.get::<SourceAccessor>()) }
        else if v.is::<s::Accessor>() { let f = v.get::<s::Accessor>(); js_fn0(move || f().map(|x| out(&x))) }
        else { match v.get::<Flight>() { Flight::Promise(p) => js(p.as_js()), Flight::Iterable(it) => crate::exports::iterable_js(it) } };
        remember(v, &j);
        return j
    }
    js(value_to_js(v))
}
/// what a JS promise of a computation (or an action's yield) settles with: an async iterable is the stream the core
/// consumes (a thenable resolving to one, `flattenIfIterable`); anything else as `val` makes it
pub(crate) fn settled_in(j: Js) -> Value {
    let j = js(j);
    let inner = unsafe { get_prop(&j, &class("ITERABLE")) };
    if !inner.is_undefined() { return val(&inner) }
    if unsafe { is_async_iterable(&j) } { let f = Value::new(Flight::Iterable(async_iterable(j.clone()))); remember(&f, &j); return f }
    val(&j)
}
/// A promise the core made, for JS: the promise itself. A Rust error it rejects with crosses as a box
/// (`{ "@port/rust": .. }`, port's `thrown_to_js`); a handler attached first, which runs before any JS code's, makes
/// that box the error object JS should see (an instance of Solid's class, `err_out`'s), so awaiting it costs no tick.
pub(crate) fn promise_js<T: Clone + 'static>(p: &Promise<T>) -> JsValue {
    let j = js(p.as_js());
    unsafe { upgrade_rejection(&j, &upgrade_fn()) }
    j
}
unsafe extern "C" {
    #[link_name = "js:= ($0.then(undefined, $1), undefined)"]
    fn upgrade_rejection(p: &JsValue, f: &JsValue);
    #[link_name = "js:= $0 !== null && typeof $0 === \"object\" && !($0 instanceof Error) && \"@port/rust\" in $0"]
    fn is_rust_box(v: &JsValue) -> bool;
    #[link_name = "js:= $0 === $1"]
    fn same_js(a: &JsValue, b: &JsValue) -> bool;
    #[link_name = "js:= (Object.setPrototypeOf($0, Object.getPrototypeOf($1)), Object.defineProperties($0, Object.getOwnPropertyDescriptors($1)), $0[\"@port/rust\"] = $2, undefined)"]
    fn turn_into(boxed: &JsValue, error: &JsValue, rust: &JsValue);
}
fn upgrade_fn() -> JsValue {
    thread_local! { static F: Slot<Option<JsValue>> = Slot::new(None); }
    if let Some(f) = F.with(|f| f.get()) { return f }
    let f = Closure::<dyn Fn(JsValue)>::new(|e: JsValue| {
        if !unsafe { is_rust_box(&e) } { return }
        let t = err_in(e.clone());
        let rust = unsafe { get_prop(&e, &JsValue::from_str("@port/rust")) };
        let proper = err_out(t.clone());
        if !unsafe { is_object(&proper) } || unsafe { same_js(&proper, &e) } { return }
        unsafe { turn_into(&e, &proper, &rust) }
        ERRORS.with(|m| m.set(t, Value::with_eq(JsAny(raw(&e)))));
    }).into_js_value();
    F.with(|s| s.set(Some(f.clone())));
    f
}
/// `v` crosses to JS as `j` from now on
pub(crate) fn remember(v: &Value, j: &JsValue) { CONV.with(|m| m.set(v.clone(), JsAny(raw(j)))) }
/// a node (an owner, a signal) as JS sees it: the object itself
pub(crate) fn node_js(n: &N) -> JsValue { unsafe { core::mem::transmute_copy::<N, JsValue>(n) } }
pub(crate) fn node_of(v: &JsValue) -> N { unsafe { core::mem::transmute_copy::<JsValue, N>(v) } }

thread_local! {
    /// the same Rust error crosses as the same JS object every time
    static ERRORS: WeakMap<Thrown, Value> = WeakMap::new();
    static CLASSES: Slot<Option<JsValue>> = Slot::new(None);
    /// what a Rust array, accessor or flight is to JS (see `out`)
    static CONV: WeakMap<Value, JsAny> = WeakMap::new();
}
unsafe extern "C" {
    // Solid's error classes, as error.ts defines them (messages come from the Rust side, but StatusError's, which is
    // the cause's own message as JS reads it)
    #[link_name = "js:= ((__dev) => { \
        class NotReadyError extends Error { constructor(source) { super(); this.source = source; } } \
        class StatusError extends Error { constructor(source, original) { let message; try { message = String(original instanceof Error ? original.message : original); } catch {} super(message, { cause: original }); this.source = source; } } \
        class TimeoutError extends Error { constructor(message = \"Timed out waiting for condition\") { super(message); this.name = \"TimeoutError\"; } } \
        class NoOwnerError extends Error { constructor(message) { super(typeof message === \"string\" ? message : __dev ? \"Context can only be accessed under a reactive root.\" : \"\"); } } \
        const contextMessage = (context, providedUndefined) => { \
          if (!context) return \"Context must either be created with a default value or a value must be provided before accessing it.\"; \
          const description = context.id && context.id.description; \
          const name = description ? `Context \"${description}\"` : \"Context\"; \
          if (providedUndefined) return `${name} was provided with \\`undefined\\`, which counts as not provided: \\`undefined\\` means \"no value\" for context. To provide an empty value, create the context with a \\`null\\` default (\\`createContext<T | null>(null)\\`) and pass \\`null\\`.`; \
          if (context._undefinedDefault) return `${name} has no provider above this read, and \\`createContext(undefined)\\` does not give it a default: \\`undefined\\` means \"no value\" for context. Mount a provider above this read, or use \\`null\\` as an explicit empty default: \\`createContext<T | null>(null)\\`.`; \
          return `${name} has no provider above this read and no default value. Mount a provider above this read, or create the context with a default; for an optional context, use \\`null\\` as the empty default (\\`createContext<T | null>(null)\\`), not \\`undefined\\`.`; }; \
        class ContextNotFoundError extends Error { constructor(context, providedUndefined) { super(typeof context === \"string\" ? context : __dev ? contextMessage(context, providedUndefined) : \"\"); } } \
        return { NotReadyError, StatusError, TimeoutError, NoOwnerError, ContextNotFoundError, REFRESH: Symbol(\"refresh\"), ITERABLE: Symbol(\"lazuli iterable\"), CONTEXT: Symbol(\"lazuli context\"), ROOT_ERROR_HOOK: Symbol.for(\"solid-js/root-error-hook\") }; })($0)"]
    fn classes(dev: bool) -> JsValue;
    #[link_name = "js:= new Error($0)"]
    fn js_error(m: &str) -> JsValue;
    #[link_name = "js:= new TypeError($0)"]
    fn js_type_error(m: &str) -> JsValue;
    #[link_name = "js:= new ($0)($1)"]
    fn new1(class: &JsValue, a: &JsValue) -> JsValue;
    #[link_name = "js:= new ($0)($1, $2, $3)"]
    fn new3(class: &JsValue, a: &JsValue, b: &JsValue, m: &str) -> JsValue;
    #[link_name = "js:= typeof $0 === \"function\""]
    pub(crate) fn is_fn(v: &JsValue) -> bool;
    #[link_name = "js:= $0 !== null && typeof $0 === \"object\""]
    pub(crate) fn is_object(v: &JsValue) -> bool;
    #[link_name = "js:= $0 !== null && (typeof $0 === \"object\" || typeof $0 === \"function\") && typeof $0.then === \"function\""]
    pub(crate) fn is_thenable(v: &JsValue) -> bool;
    #[link_name = "js:= $0 === false"]
    pub(crate) fn is_false(v: &JsValue) -> bool;
    #[link_name = "js:= $0 !== undefined && $0 !== null && $1 in $0"]
    pub(crate) fn has(o: &JsValue, k: &str) -> bool;
    #[link_name = "js:= !!$0"]
    pub(crate) fn truthy(v: &JsValue) -> bool;
    #[link_name = "js:= ($0[$1] = $2, undefined)"]
    pub(crate) fn set_prop(o: &JsValue, k: &JsValue, v: &JsValue);
    #[link_name = "js:= $0 === undefined || $0 === null ? undefined : $0[$1]"]
    pub(crate) fn get_prop(o: &JsValue, k: &JsValue) -> JsValue;
}
pub(crate) fn class(name: &str) -> JsValue {
    let all = CLASSES.with(|c| c.get()).unwrap_or_else(|| { let v = unsafe { classes(dev()) }; CLASSES.with(|c| c.set(Some(v.clone()))); install_errors(); v });
    Reflect::get(&all, &JsValue::from_str(name)).unwrap_or(JsValue::undefined())
}

/// what a Rust error is to JS: a JS value thrown by JS code as it was; Solid's errors as their classes; the same
/// object each time, carrying the Rust error so it comes back as itself
pub(crate) fn err_out(e: Thrown) -> JsValue {
    if let Some(v) = ERRORS.with(|m| m.get(&e)) { return out(&v) }
    // (the error object stands for the Rust error: thrown back by JS code, it is that error again)
    let make = |v: JsValue| js(port::web::mark_thrown(raw(&v), &e));
    let v = if e.is::<port::web::JsThrown>() { js(thrown_to_js(e.clone())) }
        else if let Some(x) = e.downcast_ref::<NotReadyError>() { make(unsafe { new1(&class("NotReadyError"), &x.source.as_ref().map(node_js).unwrap_or(JsValue::undefined())) }) }
        else if let Some(x) = e.downcast_ref::<StatusError>() { make(unsafe { new3(&class("StatusError"), &node_js(&x.source), &err_out(x.cause.clone()), &x.message) }) }
        else if let Some(x) = e.downcast_ref::<TimeoutError>() { make(unsafe { new1(&class("TimeoutError"), &JsValue::from_str(&x.message)) }) }
        else if let Some(x) = e.downcast_ref::<NoOwnerError>() { make(unsafe { new1(&class("NoOwnerError"), &JsValue::from_str(&x.message)) }) }
        else if let Some(x) = e.downcast_ref::<ContextNotFoundError>() { make(unsafe { new1(&class("ContextNotFoundError"), &JsValue::from_str(&x.message)) }) }
        else if let Some(x) = e.downcast_ref::<JsError>() { make(unsafe { js_error(&x.0) }) }
        else if let Some(x) = e.downcast_ref::<port::TypeError>() { make(unsafe { js_type_error(&x.0) }) }
        else if let Some(x) = e.downcast_ref::<Value>() { out(x) }
        else { js(thrown_to_js(e.clone())) };
    ERRORS.with(|m| m.set(e, Value::with_eq(JsAny(raw(&v)))));
    v
}
/// The core's errors cross into JS as `err_out` makes them wherever they are thrown — a store proxy's trap, a function
/// value — not only from an export's return (port's default would be an opaque box).
pub(crate) fn install_errors() { port::web::set_thrown_out(thrown_out) }
fn thrown_out(e: &Thrown) -> Option<Js> {
    let known = e.is::<NotReadyError>() || e.is::<StatusError>() || e.is::<TimeoutError>() || e.is::<NoOwnerError>()
        || e.is::<ContextNotFoundError>() || e.is::<JsError>() || e.is::<port::TypeError>() || e.is::<Value>();
    if known { Some(raw(&err_out(e.clone()))) } else { None }
}
/// what JS code threw, as a `Thrown`: the same object is the same `Thrown` each time (port's `thrown_from_js` keeps
/// that cache), so the core's once-per-error bookkeeping sees it as one.
///
/// A `NotReadyError` JS code made itself (`throw new NotReadyError(source)`, as a renderer test's pending accessor
/// does) is the core's `NotReadyError` (`instanceof` is what Solid's core asks), standing for it from then on as the
/// ones `err_out` makes do. Its `source` is the core's only when it is a node the core made; a JS value (Solid's tests
/// pass an accessor) is no node of the core's, as in Solid, where it then matches no node: `None`.
pub(crate) fn err_in(e: JsValue) -> Thrown {
    if unsafe { is_js_made(&e, &class("NotReadyError")) } {
        let t = Thrown::traced(NotReadyError::new(None));
        port::web::mark_thrown(raw(&e), &t);
        ERRORS.with(|m| m.set(t.clone(), Value::with_eq(JsAny(raw(&e)))));
        return t;
    }
    thrown_from_js(raw(&e))
}
unsafe extern "C" {
    /// an instance of `class` that does not yet stand for a Rust error (`mark_thrown` puts `"@port/rust"` on one)
    #[link_name = "js:= $0 instanceof $1 && !Object.prototype.hasOwnProperty.call($0, \"@port/rust\")"]
    fn is_js_made(e: &JsValue, class: &JsValue) -> bool;
}
/// Whether the core was built with its development tier (`createContext(undefined)` remembers the explicit
/// `undefined` only there)
pub(crate) fn dev() -> bool {
    thread_local! { static DEV: Cell<Option<bool>> = Cell::new(None); }
    DEV.with(|d| match d.get() { Some(b) => b, None => {
        let b = lazuli_signals::core::context::createContext(Some(Value::undefined()), None)._undefinedDefault;
        d.set(Some(b));
        b
    } })
}
/// Dev: a callback's return that is neither a cleanup nor `undefined` (the core's types cannot hold one)
pub(crate) fn invalid_cleanup(r: &JsValue, label: &str) -> R<()> {
    if dev() && !r.is_undefined() && !unsafe { is_fn(r) } {
        return Err(Thrown::new(JsError(format!("{label} callback returned an invalid cleanup value. Return a cleanup function or undefined."))));
    }
    Ok(())
}
pub(crate) fn rethrow<T>(r: R<T>) -> Result<T, JsValue> { r.map_err(err_out) }

// ---- calling JS functions from Rust

pub(crate) fn call0(f: &Function) -> R<Value> { f.call0(&JsValue::undefined()).map(|v| val(&v)).map_err(err_in) }
pub(crate) fn call1(f: &Function, a: &JsValue) -> R<Value> { f.call1(&JsValue::undefined(), a).map(|v| val(&v)).map_err(err_in) }
pub(crate) fn call2(f: &Function, a: &JsValue, b: &JsValue) -> R<Value> { f.call2(&JsValue::undefined(), a, b).map(|v| val(&v)).map_err(err_in) }
pub(crate) fn func(v: &JsValue) -> Function { v.clone().unchecked_into() }
/// what a compute function returned: a value, or a promise (a thenable) or an async iterable the core waits for
/// a thenable as a JS promise (see `own_promise`); `then` throwing is the error
fn thenable(r: &JsValue) -> R<JsValue> {
    let p = unsafe { own_promise(r) };
    if unsafe { threw_(&p) } { Err(err_in(unsafe { thrown_(&p) })) } else { Ok(unsafe { returned_(&p) }) }
}
/// (core `handleAsync`'s shape probe: `[Symbol.asyncIterator]`, then `then`, read under `untrack` — on a store proxy
/// they are trap reads that pull its derive, and a throw there is the computation's)
pub(crate) fn computed_result(v: Value) -> R<Value> {
    if !v.is::<JsAny>() { return Ok(v) }
    let j = out(&v);
    let shape = lazuli_signals::core::core::untrack(|| {
        let r = unsafe { probe_result(&j, &class("ITERABLE")) };
        if unsafe { threw_(&r) } { Err(err_in(unsafe { thrown_(&r) })) } else { Ok(r) }
    }, None)?;
    // (`from()`'s result carries the Rust iterable it wraps)
    let inner = unsafe { probe_inner(&shape) };
    if !inner.is_undefined() { return Ok(val(&inner)) }
    let f = match unsafe { probe_kind(&shape) } {
        2 => Value::new(Flight::Iterable(async_iterable(j.clone()))),
        1 => Value::new(Flight::Promise(Promise::<Value>::from_js_decoded(raw(&thenable(&j)?), settled_in))),
        _ => return Ok(v),
    };
    remember(&f, &j);
    Ok(f)
}
unsafe extern "C" {
    #[link_name = "js:= $0 !== null && (typeof $0 === \"object\" || typeof $0 === \"function\") && typeof $0[Symbol.asyncIterator] === \"function\""]
    pub(crate) fn is_async_iterable(v: &JsValue) -> bool;
    // (each protocol call can throw: it comes back as `{ e }`, a value as `{ v }`)
    #[link_name = "js:= (() => { try { return { v: $0[Symbol.asyncIterator]() }; } catch (e) { return { e }; } })()"]
    fn get_iterator(v: &JsValue) -> JsValue;
    #[link_name = "js:= typeof $0.return === \"function\""]
    fn has_return(it: &JsValue) -> bool;
    #[link_name = "js:= (() => { try { return { v: $0.next() }; } catch (e) { return { e }; } })()"]
    fn it_next(it: &JsValue) -> JsValue;
    #[link_name = "js:= (() => { try { return { v: $0.return() }; } catch (e) { return { e }; } })()"]
    fn it_return(it: &JsValue) -> JsValue;
    #[link_name = "js:= \"e\" in $0"]
    fn threw_(r: &JsValue) -> bool;
    /// a computation's result: `{ inner }` (`from()`'s), `{ k: 2 }` an async iterable, `{ k: 1 }` a thenable,
    /// `{ k: 0 }` a value; `{ e }` a throw
    #[link_name = "js:= ((v, m) => { try { if (v === null || (typeof v !== \"object\" && typeof v !== \"function\")) return { k: 0 }; const inner = v[m]; if (inner !== undefined) return { inner }; if (typeof v[Symbol.asyncIterator] === \"function\") return { k: 2 }; return { k: typeof v.then === \"function\" ? 1 : 0 }; } catch (e) { return { e }; } })($0, $1)"]
    fn probe_result(v: &JsValue, marker: &JsValue) -> JsValue;
    #[link_name = "js:= $0.inner"]
    fn probe_inner(r: &JsValue) -> JsValue;
    #[link_name = "js:= $0.k"]
    fn probe_kind(r: &JsValue) -> u32;
    /// a thenable the core can attach to: a promise as itself; another thenable behind a `then` that forwards at once
    /// (a synchronous thenable stays synchronous) and turns a throw from its `then` into the rejection — a protocol
    /// throw is the flight's error (#4112), never a raw JS exception
    #[link_name = "js:= ((r) => r instanceof Promise ? { v: r } : { v: { then(f, j) { try { return r.then(f, j); } catch (e) { j(e); } } } })($0)"]
    fn own_promise(r: &JsValue) -> JsValue;
    #[link_name = "js:= $0.e"]
    fn thrown_(r: &JsValue) -> JsValue;
    #[link_name = "js:= $0.v"]
    fn returned_(r: &JsValue) -> JsValue;
    #[link_name = "js:= !!$0.done"]
    fn res_done(r: Js) -> bool;
    #[link_name = "js:= $0.value"]
    fn res_value(r: Js) -> Js;
}
fn iter_result(r: Js) -> lazuli_signals::core::r#async::IterResult {
    lazuli_signals::core::r#async::IterResult { done: unsafe { res_done(r) }, value: value_from_js(unsafe { res_value(r) }) }
}
/// a JS async iterable, as the core's: `[Symbol.asyncIterator]()`, `next()` (a promise of `{ done, value }`, or such
/// an object itself), `return()`
pub(crate) fn async_iterable(src: JsValue) -> lazuli_signals::core::r#async::AsyncIterable {
    use lazuli_signals::core::r#async::{AsyncIterator, IterStep};
    /// what a protocol call returned, or what it threw
    fn protocol(r: JsValue) -> R<JsValue> { if unsafe { threw_(&r) } { Err(err_in(unsafe { thrown_(&r) })) } else { Ok(unsafe { returned_(&r) }) } }
    Func::from_rc(Rc::new(move || {
        let it = protocol(unsafe { get_iterator(&src) })?;
        let i2 = it.clone();
        let next = Func::from_rc(Rc::new(move || {
            let r = protocol(unsafe { it_next(&i2) })?;
            Ok(if unsafe { is_thenable(&r) } { IterStep::Later(Promise::from_js_decoded(raw(&thenable(&r)?), iter_result)) } else { IterStep::Ready(iter_result(raw(&r))) })
        }) as Rc<dyn Fn() -> R<IterStep>>);
        let ret = if unsafe { has_return(&it) } {
            let i3 = it.clone();
            Some(Func::from_rc(Rc::new(move || {
                let r = protocol(unsafe { it_return(&i3) })?;
                Ok(if unsafe { is_thenable(&r) } { Some(Promise::from_js_decoded(raw(&thenable(&r)?), iter_result)) } else { None })
            }) as Rc<dyn Fn() -> R<Option<Promise<lazuli_signals::core::r#async::IterResult>>>>))
        } else { None };
        Ok(AsyncIterator { next, r#return: ret })
    }))
}
/// `(prev) => T | Promise<T>`
pub(crate) fn compute_fn(f: &JsValue) -> lazuli_signals::core::types::ComputeFn {
    let f = func(f);
    Func::from_rc(Rc::new(move |prev: Option<Value>| call1(&f, &prev.map(|p| out(&p)).unwrap_or(JsValue::undefined())).and_then(computed_result)))
}
/// `() => void` (a cleanup): what it returns is ignored
pub(crate) fn void_fn(f: &JsValue) -> Disposable { let f = func(f); disposable(move || call0(&f).map(|_| ())) }
/// `(value, prev) => void | (() => void)`
/// (`label` names it in the dev error for an invalid cleanup)
pub(crate) fn effect_fn(f: &JsValue, label: &str) -> s::EffectFunction {
    let f = func(f);
    let label = label.to_string();
    Func::from_rc(Rc::new(move |v: Value, prev: Value| {
        let r = f.call2(&JsValue::undefined(), &out(&v), &out(&prev)).map_err(err_in)?;
        invalid_cleanup(&r, &label)?;
        Ok(if unsafe { is_fn(&r) } { Some(void_fn(&r)) } else { None })
    }))
}
/// an effect's label: its `name`, or `"effect"`
fn effect_label(options: &JsValue) -> String { opt_str(options, "name").filter(|n| !n.is_empty()).unwrap_or_else(|| "effect".into()) }

// ---- options objects

pub(crate) fn prop(o: &JsValue, k: &str) -> JsValue { unsafe { get_prop(o, &JsValue::from_str(k)) } }
pub(crate) fn opt_str(o: &JsValue, k: &str) -> Option<String> { prop(o, k).as_string() }
pub(crate) fn opt_bool(o: &JsValue, k: &str) -> bool { unsafe { truthy(&prop(o, k)) } }
pub(crate) fn node_options(o: &JsValue) -> Option<NodeOptions> {
    if !unsafe { is_object(o) } { return None }
    let equals = prop(o, "equals");
    Some(NodeOptions {
        id: opt_str(o, "id"),
        name: opt_str(o, "name"),
        loc: opt_str(o, "loc"),
        transparent: opt_bool(o, "transparent"),
        equals: if equals.is_undefined() { None } else if unsafe { is_false(&equals) } { Some(None) } else {
            let f = func(&equals);
            let e: EqualsFn = Func::from_rc(Rc::new(move |a: &Value, b: &Value| Ok(unsafe { truthy(&out(&call2(&f, &out(a), &out(b))?)) })));
            Some(Some(e))
        },
        ownedWrite: opt_bool(o, "ownedWrite"),
        lazy: opt_bool(o, "lazy"),
        sync: opt_bool(o, "sync"),
        unobserved: { let u = prop(o, "unobserved"); if unsafe { is_fn(&u) } { Some(void_fn(&u)) } else { None } },
        loadingValue: if unsafe { has(o, "loadingValue") } { Some(val(&prop(o, "loadingValue"))) } else { None },
        _noSnapshot: opt_bool(o, "_noSnapshot"),
        _plumbing: opt_bool(o, "_plumbing"),
        _wide: opt_bool(o, "_wide"),
        _supersedes: opt_bool(o, "_supersedes"),
        _extraConfig: prop(o, "_extraConfig").as_f64().unwrap_or(0.0) as u32,
    })
}
pub(crate) fn effect_options(o: &JsValue) -> Option<EffectOptions> {
    if !unsafe { is_object(o) } { return None }
    Some(EffectOptions { name: opt_str(o, "name"), loc: opt_str(o, "loc"), defer: opt_bool(o, "defer"), schedule: opt_bool(o, "schedule"),
        sync: opt_bool(o, "sync"), transparent: opt_bool(o, "transparent") })
}

// ---- accessors and setters

/// `read.bind(null, node)` with `[$REFRESH] = node`
pub(crate) fn accessor_js(a: &SourceAccessor) -> JsValue {
    let n = a.node.clone();
    let f = Closure::<dyn FnMut() -> JsValue>::new(move || match c::read(&n) { Ok(v) => out(&v), Err(e) => wasm_bindgen::throw_val(err_out(e)) }).into_js_value();
    unsafe { set_prop(&f, &refresh_symbol(), &node_js(&a.node)) }
    f
}
pub(crate) fn setter_js(set: s::Setter) -> JsValue {
    Closure::<dyn FnMut(JsValue) -> JsValue>::new(move |v: JsValue| {
        let arg = if unsafe { is_fn(&v) } { let f = func(&v); WriteArg::Update(Func::from_rc(Rc::new(move |prev: Value| call1(&f, &out(&prev))))) } else { WriteArg::Value(val(&v)) };
        match set(arg) { Ok(v) => out(&v), Err(e) => wasm_bindgen::throw_val(err_out(e)) }
    }).into_js_value()
}
/// `$REFRESH`: the core's symbol, the one a store proxy answers too
pub(crate) fn refresh_symbol() -> JsValue { crate::exports::sym_js(&lazuli_signals::core::constants::REFRESH()) }
pub(crate) fn pair(a: JsValue, b: JsValue) -> JsValue { unsafe extern "C" { #[link_name = "js:= [$0, $1]"] fn arr2(a: &JsValue, b: &JsValue) -> JsValue; } unsafe { arr2(&a, &b) } }

unsafe extern "C" {
    #[link_name = "js:= []"]
    pub(crate) fn new_array() -> JsValue;
    #[link_name = "js:= ($0.push($1), undefined)"]
    pub(crate) fn push(a: &JsValue, v: &JsValue);
    #[link_name = "js:= Array.isArray($0)"]
    pub(crate) fn is_array(v: &JsValue) -> bool;
    #[link_name = "js:= $0.length"]
    pub(crate) fn length(v: &JsValue) -> f64;
    #[link_name = "js:= $0[$1]"]
    pub(crate) fn at(a: &JsValue, i: f64) -> JsValue;
    #[link_name = "js:= ((__f) => (...__a) => __f(__a))($0)"]
    fn variadic(f: &JsValue) -> JsValue;
}
/// what a Rust callback JS calls returns: its value, or (an `Err`) a throw
fn ret(r: R<JsValue>) -> JsValue { match r { Ok(v) => v, Err(e) => wasm_bindgen::throw_val(err_out(e)) } }
/// a JS function of no argument
pub(crate) fn js_fn0(f: impl Fn() -> R<JsValue> + 'static) -> JsValue { Closure::<dyn Fn() -> JsValue>::new(move || ret(f())).into_js_value() }
/// a JS function of one argument
pub(crate) fn js_fn1(f: impl Fn(JsValue) -> R<JsValue> + 'static) -> JsValue { Closure::<dyn Fn(JsValue) -> JsValue>::new(move |a| ret(f(a))).into_js_value() }
/// a JS function of any number of arguments: `f` gets them as an array
pub(crate) fn js_fn_args(f: impl Fn(JsValue) -> R<JsValue> + 'static) -> JsValue { unsafe { variadic(&js_fn1(f)) } }
/// `f.call(this, ...args)`, its result as it is
pub(crate) fn call_js(f: &JsValue, this: &JsValue, args: &[&JsValue]) -> R<JsValue> {
    let f = func(f);
    match args { [] => f.call0(this), [a] => f.call1(this, a), [a, b] => f.call2(this, a, b), [a, b, c] => f.call3(this, a, b, c),
        _ => { let arr = unsafe { new_array() }; for a in args { unsafe { push(&arr, a) } } f.apply(this, arr.unchecked_ref()) } }.map_err(err_in)
}

// ---- the exports (Solid's names and JS signatures)

#[wasm_bindgen(js_name = NotReadyError, constant)]
pub fn not_ready_error_class() -> JsValue { class("NotReadyError") }
#[wasm_bindgen(js_name = StatusError, constant)]
pub fn status_error_class() -> JsValue { class("StatusError") }
#[wasm_bindgen(js_name = TimeoutError, constant)]
pub fn timeout_error_class() -> JsValue { class("TimeoutError") }
#[wasm_bindgen(js_name = NoOwnerError, constant)]
pub fn no_owner_error_class() -> JsValue { class("NoOwnerError") }
#[wasm_bindgen(js_name = ContextNotFoundError, constant)]
pub fn context_not_found_error_class() -> JsValue { class("ContextNotFoundError") }
#[wasm_bindgen(js_name = "$REFRESH", constant)]
pub fn refresh_symbol_export() -> JsValue { refresh_symbol() }

/// `createSignal(value?, options?)`, or with a function: a writable memo
#[wasm_bindgen(js_name = createSignal)]
pub fn create_signal(first: JsValue, second: JsValue) -> Result<JsValue, JsValue> {
    let o = node_options(&second);
    let (a, set) = if unsafe { is_fn(&first) } { rethrow(s::createWritableMemo(compute_fn(&first), o.as_ref()))? } else { s::createSignal(val(&first), o.as_ref()) };
    Ok(pair(accessor_js(&a), setter_js(set)))
}
/// `createMemo(compute, options?)`
#[wasm_bindgen(js_name = createMemo)]
pub fn create_memo(compute: JsValue, options: JsValue) -> Result<JsValue, JsValue> {
    Ok(accessor_js(&rethrow(s::createMemo(compute_fn(&compute), node_options(&options).as_ref()))?))
}
/// `createEffect(compute, effectFn | { effect, error }, options?)`
#[wasm_bindgen(js_name = createEffect)]
pub fn create_effect(compute: JsValue, effect: JsValue, options: JsValue) -> Result<(), JsValue> {
    let o = effect_options(&options);
    let label = effect_label(&options);
    if effect.is_undefined() && dev() { return Err(err_out(s::missingEffectFn())) }
    if unsafe { is_fn(&effect) } { return rethrow(s::createEffect(compute_fn(&compute), effect_fn(&effect, &label), o.as_ref())) }
    match error_fn(&prop(&effect, "error")) {
        Some(error) => rethrow(s::createEffectBundle(compute_fn(&compute), s::EffectBundle { effect: effect_fn(&prop(&effect, "effect"), &label), error }, o.as_ref())),
        None => rethrow(s::createEffect(compute_fn(&compute), effect_fn(&prop(&effect, "effect"), &label), o.as_ref())),
    }
}
/// the `error(err, cleanup)` of an effect bundle, if it is a function
pub(crate) fn error_fn(error: &JsValue) -> Option<c::ErrorFn> {
    if !unsafe { is_fn(error) } { return None }
    let f = func(error);
    Some(Func::from_rc(Rc::new(move |e: Thrown, cleanup: Disposable| {
        let cl = js_fn0(move || cleanup().map(|_| JsValue::undefined()));
        let r = out(&call2(&f, &err_out(e), &cl)?);
        Ok(if unsafe { is_fn(&r) } { Some(void_fn(&r)) } else { None })
    })))
}
/// `createRenderEffect(compute, effectFn, options?)`
#[wasm_bindgen(js_name = createRenderEffect)]
pub fn create_render_effect(compute: JsValue, effect: JsValue, options: JsValue) -> Result<(), JsValue> {
    rethrow(s::createRenderEffect(compute_fn(&compute), effect_fn(&effect, &effect_label(&options)), effect_options(&options).as_ref()))
}
/// `createRoot((dispose) => T, options?)`
#[wasm_bindgen(js_name = createRoot)]
pub fn create_root(init: JsValue, options: JsValue) -> Result<JsValue, JsValue> {
    let f = func(&init);
    let id = opt_str(&options, "id");
    let transparent = opt_bool(&options, "transparent");
    let r = owner::createRoot(move |dispose| {
        let d = Closure::<dyn FnMut()>::new(move || { if let Err(e) = dispose() { wasm_bindgen::throw_val(err_out(e)) } }).into_js_value();
        call1(&f, &d)
    }, id, transparent);
    rethrow(r).map(|v| out(&v))
}
/// `flush()`, or `flush(fn)`: runs `fn`, then flushes
#[wasm_bindgen]
pub fn flush(f: JsValue) -> Result<JsValue, JsValue> {
    if unsafe { is_fn(&f) } { let f = func(&f); return rethrow(scheduler::flushFn(|| call0(&f))).map(|v| out(&v)) }
    rethrow(scheduler::flush()).map(|_| JsValue::undefined())
}
#[wasm_bindgen]
/// `untrack(fn, strictReadLabel?)`: the label omitted (`undefined`), a string (the dev strict-read warning names it),
/// or anything else (`false`: strict reads off inside)
pub fn untrack(f: JsValue, label: JsValue) -> Result<JsValue, JsValue> {
    let f = func(&f);
    let label = if label.is_undefined() { None } else { Some(label.as_string().filter(|s| !s.is_empty())) };
    rethrow(c::untrack(|| call0(&f), label)).map(|v| out(&v))
}
#[wasm_bindgen]
pub fn latest(f: JsValue) -> Result<JsValue, JsValue> { let f = func(&f); rethrow(verdict::latest(|| call0(&f))).map(|v| out(&v)) }
#[wasm_bindgen(js_name = isPending)]
pub fn is_pending(f: JsValue) -> Result<bool, JsValue> { let f = func(&f); rethrow(verdict::isPending(|| call0(&f))) }
#[wasm_bindgen(js_name = onCleanup)]
pub fn on_cleanup(f: JsValue) -> Result<JsValue, JsValue> { rethrow(s::onCleanup(void_fn(&f)))?; Ok(f) }
#[wasm_bindgen(js_name = getOwner)]
pub fn get_owner() -> JsValue { owner::getOwner().map(|o| node_js(&o)).unwrap_or(JsValue::NULL) }
#[wasm_bindgen(js_name = getNextChildId)]
pub fn get_next_child_id(o: JsValue) -> Result<String, JsValue> { rethrow(owner::getNextChildId(&node_of(&o))) }
#[wasm_bindgen(js_name = peekNextChildId)]
pub fn peek_next_child_id(o: JsValue) -> Result<String, JsValue> { rethrow(owner::peekNextChildId(&node_of(&o))) }
#[wasm_bindgen(js_name = resetErrorHalt)]
pub fn reset_error_halt() { scheduler::resetErrorHalt() }
/// `refresh(target)`: an accessor (it carries its node), or anything else Solid accepts
#[wasm_bindgen]
pub fn refresh(target: JsValue) -> Result<JsValue, JsValue> {
    rethrow(s::refresh(&crate::exports::refreshable(&target))).map(|p| promise_js(&p))
}
/// `resolve(fn)`: a promise of `fn`'s value once it is ready
#[wasm_bindgen]
pub fn resolve(f: JsValue) -> Result<JsValue, JsValue> {
    let f = func(&f);
    rethrow(s::resolve(Func::from_rc(Rc::new(move || call0(&f))))).map(|p| promise_js(&p))
}

/// `createLoadingBoundary(fn, fallback, options?)`
#[wasm_bindgen(js_name = createLoadingBoundary)]
pub fn create_loading_boundary(f: JsValue, fallback: JsValue, options: JsValue) -> Result<JsValue, JsValue> {
    use lazuli_signals::boundaries::{createLoadingBoundary, LoadingBoundaryOptions};
    let (f, fb) = (f.clone(), func(&fallback));
    let on = prop(&options, "on");
    let o = if unsafe { is_fn(&on) } { let on = func(&on); Some(LoadingBoundaryOptions { on: Some(Func::from_rc(Rc::new(move || call0(&on)))) }) } else { None };
    Ok(accessor_js(&rethrow(createLoadingBoundary(children_fn(f), Func::from_rc(Rc::new(move || call0(&fb))), o))?))
}
/// `createErrorBoundary(fn, fallback(error, reset))`
#[wasm_bindgen(js_name = createErrorBoundary)]
pub fn create_error_boundary(f: JsValue, fallback: JsValue) -> Result<JsValue, JsValue> {
    use lazuli_signals::boundaries::createErrorBoundary;
    let fb = func(&fallback);
    let show: lazuli_signals::boundaries::ErrorFallback = Func::from_rc(Rc::new(move |err: SourceAccessor, reset: Disposable| {
        let reset = Closure::<dyn FnMut()>::new(move || { if let Err(e) = reset() { wasm_bindgen::throw_val(err_out(e)) } }).into_js_value();
        call2(&fb, &accessor_js(&err), &reset)
    }));
    Ok(accessor_js(&rethrow(createErrorBoundary(children_fn(f), show))?))
}
/// a boundary's children function: what it returns is a children tree the core flattens (arrays and thunks as the
/// core's, see `child_in`)
fn children_fn(f: JsValue) -> s::Accessor {
    Func::from_rc(Rc::new(move || f.unchecked_ref::<Function>().call0(&JsValue::undefined()).map(|j| crate::exports::child_in(&j, false)).map_err(err_in)))
}
