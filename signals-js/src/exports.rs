//! The rest of `src/index.ts`'s exports (and the `@internal` ones Solid's tests import), on web.rs's conversions, with
//! the adapters for JS objects Rust takes through a trait or an enum: a generator (`action`), an `AbortSignal`
//! (`until`), an observable or a subscribe function (`from`), and store/index.ts's exports (a store is a real JS
//! `Proxy`: `port::Object`'s JS value). The dev/observe tiers are not here.
//!
//! Left out: `verdict`, `clock` and `actionDepth` (live `export let` bindings: an export here is a value taken once),
//! `setConsoleFooter`, `forgetThrownRead` (dev tier); of the store utilities, `viewOf`, `omitView`, `mergeView`,
//! `resolvedTable`, `sourceOwners` and the `MergeView`/`OmitView` classes (they answer Rust records with no JS shape
//! yet).
#![allow(improper_ctypes, clashing_extern_declarations)]
use crate::web::*;
use lazuli_signals::boundaries::{flatten, FlattenOptions};
use lazuli_signals::core::action::{action, ActionGenerator, GenResult, GenStep};
use lazuli_signals::core::context::{createContext, getContext, setContext, Context};
use lazuli_signals::core::core as c;
use lazuli_signals::core::error_hooks::{configureClientErrors, ClientErrorContext, ClientErrorHook, ClientErrorsConfig};
use lazuli_signals::core::external::{enableExternalSource, ExternalSource, ExternalSourceConfig, ExternalSourceFactory};
use lazuli_signals::core::owner;
use lazuli_signals::core::r#async::{AsyncIterable, AsyncIterator, Flight, IterResult, IterStep};
use lazuli_signals::core::scheduler::{self, UntrackFn};
use lazuli_signals::core::types::{disposable, ComputeFn, Disposable, N};
use lazuli_signals::from::{self as from_mod, FromObserver, FromSource, ObservableSubscribe, SubscribeFn, Teardown};
use lazuli_signals::map::{self, Keyed, MapArrayOptions, MapFn, RepeatOptions};
use lazuli_signals::reveal::{createRevealOrder, RevealOrder, RevealOrderOptions};
use lazuli_signals::signals::{self as s, Accessor, SourceAccessor};
use port::web::{value_to_js, Js, JsAny};
use port::{Array, Func, Next, Promise, Slot, Thrown, Value};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

unsafe extern "C" {
    #[link_name = "js:= Promise.resolve($0)"]
    fn promise_resolve(v: &JsValue) -> JsValue;
    #[link_name = "js:= ({ value: $0, done: $1 })"]
    fn iter_result_obj(v: &JsValue, done: bool) -> JsValue;
    #[link_name = "js:= ({ [Symbol.asyncIterator]: $0 })"]
    fn async_iterable_obj(start: &JsValue) -> JsValue;
    #[link_name = "js:= ({ next: $0, return: $1 })"]
    fn iterator_obj(next: &JsValue, ret: &JsValue) -> JsValue;
    #[link_name = "js:= ({ next: $0 })"]
    fn iterator_obj_next(next: &JsValue) -> JsValue;
    #[link_name = "js:= (Object.defineProperty($0, $1, { value: $2 }), undefined)"]
    fn define_hidden(o: &JsValue, k: &JsValue, v: &JsValue);
    #[link_name = "js:= typeof Proxy === \"function\""]
    fn supports_proxy() -> bool;
    #[link_name = "js:= ({ id: Symbol($0), defaultValue: $1 })"]
    fn context_obj(description: &JsValue, default_value: &JsValue) -> JsValue;
    #[link_name = "js:= ({ next: $0, error: $1, complete: $2 })"]
    fn observer_obj(next: &JsValue, error: &JsValue, complete: &JsValue) -> JsValue;
    #[link_name = "js:= Symbol.observable"]
    fn symbol_observable() -> JsValue;
    #[link_name = "js:= new TypeError($0)"]
    fn type_error(m: &str) -> JsValue;
    #[link_name = "js:= new Error($0)"]
    fn error(m: &str) -> JsValue;
    #[link_name = "js:= typeof $0"]
    fn type_of(v: &JsValue) -> String;
    #[link_name = "js:= ({})"]
    fn object() -> JsValue;
    #[link_name = "js:= ({ once: $0 })"]
    fn once_options(once: bool) -> JsValue;
    // `ROOT_ERROR_HOOK` is a symbol property JS code sets on a root owner; the core keeps the hooks in a WeakMap. An
    // accessor for that one symbol on Object.prototype carries a write to the map (and a read back from it).
    #[link_name = "js:= ((__sym, __set) => { const m = new WeakMap(); Object.defineProperty(Object.prototype, __sym, { configurable: true, get() { return m.get(this); }, set(v) { m.set(this, v); __set([this, v]); } }); return __sym; })($0, $1)"]
    fn install_root_error_hook(symbol: &JsValue, set: &JsValue) -> JsValue;
}

fn undef() -> JsValue { JsValue::undefined() }
fn throw(e: JsValue) -> Thrown { err_in(e) }
/// `fn()`, its result as it is
fn rcall0(f: &JsValue) -> R<JsValue> { call_js(f, &undef(), &[]) }
/// an optional value: absent when `undefined`
fn opt_val(v: &JsValue) -> Option<Value> { if v.is_undefined() { None } else { Some(val(v)) } }
/// `owner: Owner | null`
fn owner_arg(v: &JsValue) -> Option<N> { if v.is_null_or_undefined() { None } else { Some(node_of(v)) } }
/// `() => T` as an `Accessor`
fn accessor_fn(f: &JsValue) -> Accessor { let f = f.clone(); Func::from_rc(Rc::new(move || call0(&func(&f))) as Rc<dyn Fn() -> R<Value>>) }
/// `() => void | (() => void)`: a callback that may return a cleanup (`label`: for the dev error on anything else;
/// `None`: anything else is a cleanup, as the core's unowned `onSettled` takes it)
fn tracked_fn(f: &JsValue, label: Option<&str>) -> lazuli_signals::core::effect::TrackedFn {
    let f = f.clone();
    let label = label.map(str::to_string);
    Func::from_rc(Rc::new(move || {
        let r = rcall0(&f)?;
        match &label {
            Some(label) => { invalid_cleanup(&r, label)?; Ok(if unsafe { is_fn(&r) } { Some(void_fn(&r)) } else { None }) }
            None => Ok(if unsafe { is_fn(&r) } { Some(void_fn(&r)) } else if r.is_undefined() { None } else { Some(disposable(|| Ok(()))) }),
        }
    }))
}
/// `() => void`, what it returns ignored
fn void_cb(f: &JsValue) -> Func<dyn Fn() -> R<()>> { let f = f.clone(); Func::from_rc(Rc::new(move || rcall0(&f).map(|_| ()))) }
/// a JS number as the Rust number the core reads (`Number(v)` in the TypeScript), anything else as it is
fn num_in(j: &JsValue) -> Value { match j.as_f64() { Some(x) => Value::with_eq(x), None => val(j) } }
/// what `refresh` and `affects` take: an accessor carries its node under `$REFRESH`
/// (a store proxy first, `target?.[$TARGET]`: a projection's proxy answers `$REFRESH` too, with its family's node)
pub(crate) fn refreshable(target: &JsValue) -> s::Refreshable {
    if unsafe { is_object(target) } && !unsafe { get_prop(target, &sym_js(&st::TARGET())) }.is_undefined() {
        return s::Refreshable::Store(val(target));
    }
    let n = unsafe { get_prop(target, &refresh_symbol()) };
    if n.is_undefined() { s::Refreshable::Other(val(target)) } else { s::Refreshable::Accessor(SourceAccessor { node: node_of(&n) }) }
}
fn string_array(a: &Array<String>) -> JsValue {
    let arr = unsafe { new_array() };
    for i in 0..a.len() { unsafe { push(&arr, &JsValue::from_str(&a.get(i).unwrap_or_default())) } }
    arr
}

// ---- signals.ts

/// `createOptimistic(value?, options?)`, or with a function: the memo form
#[wasm_bindgen(js_name = createOptimistic)]
pub fn create_optimistic(first: JsValue, second: JsValue) -> Result<JsValue, JsValue> {
    let o = node_options(&second);
    let (a, set) = if unsafe { is_fn(&first) } { rethrow(s::createOptimisticMemo(compute_fn(&first), o.as_ref()))? } else { s::createOptimistic(val(&first), o.as_ref()) };
    Ok(pair(accessor_js(&a), setter_js(set)))
}
/// `createTrackedEffect(compute, options?)`
#[wasm_bindgen(js_name = createTrackedEffect)]
pub fn create_tracked_effect(compute: JsValue, options: JsValue) -> Result<(), JsValue> {
    let o = if unsafe { is_object(&options) } { Some(s::BaseEffectOptions { name: opt_str(&options, "name"), loc: opt_str(&options, "loc") }) } else { None };
    let label = opt_str(&options, "name").filter(|n| !n.is_empty()).unwrap_or_else(|| "trackedEffect".into());
    rethrow(s::createTrackedEffect(tracked_fn(&compute, Some(&label)), o.as_ref()))
}
/// `createReaction(effectFn | { effect, error }, options?)`: returns `track(fn)`
#[wasm_bindgen(js_name = createReaction)]
pub fn create_reaction(effect: JsValue, options: JsValue) -> JsValue {
    let o = effect_options(&options);
    let r = if unsafe { is_fn(&effect) } { s::createReaction(effect_fn(&effect, "Reaction"), o.as_ref()) } else {
        let e = effect_fn(&prop(&effect, "effect"), "Reaction");
        match error_fn(&prop(&effect, "error")) {
            Some(error) => s::createReactionBundle(s::EffectBundle { effect: e, error }, o.as_ref()),
            None => s::createReaction(e, o.as_ref()),
        }
    };
    js_fn1(move |tracking| r(void_cb(&tracking)).map(|_| undef()))
}

/// `options.signal` of `until`: the JS `AbortSignal` (anything with its surface)
struct JsAbortSignal { signal: JsValue, listeners: RefCell<Vec<(Func<dyn Fn()>, JsValue)>> }
impl s::GlobalAbortSignal for JsAbortSignal {
    fn aborted(&self) -> bool { unsafe { truthy(&prop(&self.signal, "aborted")) } }
    fn reason(&self) -> Thrown { err_in(prop(&self.signal, "reason")) }
    fn addEventListener(&self, r#type: &str, listener: Func<dyn Fn()>, once: bool) {
        let l = listener.clone();
        let j = js_fn0(move || { l(); Ok(undef()) });
        self.listeners.borrow_mut().push((listener, j.clone()));
        let add = prop(&self.signal, "addEventListener");
        if let Err(e) = call_js(&add, &self.signal, &[&JsValue::from_str(r#type), &j, &unsafe { once_options(once) }]) { wasm_bindgen::throw_val(err_out(e)) }
    }
    fn removeEventListener(&self, r#type: &str, listener: &Func<dyn Fn()>) {
        let j = { let mut ls = self.listeners.borrow_mut(); ls.iter().position(|(f, _)| f.same(listener)).map(|i| ls.remove(i).1) };
        let Some(j) = j else { return };
        let remove = prop(&self.signal, "removeEventListener");
        if let Err(e) = call_js(&remove, &self.signal, &[&JsValue::from_str(r#type), &j]) { wasm_bindgen::throw_val(err_out(e)) }
    }
}
/// `until(fn, { timeout?, signal? }?)`
#[wasm_bindgen]
pub fn until(f: JsValue, options: JsValue) -> Result<JsValue, JsValue> {
    // The core tells "not yet" by Rust truthiness: a falsy JS value crosses as `false` (a truthy one, which is what
    // the promise resolves with, as it is).
    let pred: Accessor = Func::from_rc(Rc::new(move || { let j = rcall0(&f)?; Ok(if unsafe { truthy(&j) } { val(&j) } else { Value::with_eq(false) }) }) as Rc<dyn Fn() -> R<Value>>);
    let o = if unsafe { is_object(&options) } {
        let signal = prop(&options, "signal");
        Some(s::UntilOptions {
            timeout: prop(&options, "timeout").as_f64(),
            signal: if unsafe { is_object(&signal) } { Some(Rc::new(JsAbortSignal { signal, listeners: RefCell::new(Vec::new()) }) as Rc<dyn s::GlobalAbortSignal>) } else { None },
        })
    } else { None };
    rethrow(s::until(pred, o)).map(|p| promise_js(&p))
}
#[wasm_bindgen(js_name = onSettled)]
pub fn on_settled(callback: JsValue) -> Result<(), JsValue> {
    // Owned, it runs as a tracked effect named "onSettled"; unowned, any return but `undefined` is the core's
    // SETTLED_CLEANUP_UNOWNED (as `onSettled` tells them apart)
    let owned = owner::getOwner().is_some_and(|o| o._config.get() & lazuli_signals::core::constants::CONFIG_CHILDREN_FORBIDDEN == 0);
    rethrow(s::onSettled(tracked_fn(&callback, if owned { Some("onSettled") } else { None })))
}
#[wasm_bindgen(js_name = onFlush)]
pub fn on_flush(callback: JsValue) { s::onFlush(void_cb(&callback)) }

// ---- action.ts

/// The running body of an action: a JS generator (or async generator) object
struct JsGenerator(JsValue);
impl ActionGenerator for JsGenerator {
    fn next(&self, v: Value) -> R<GenResult> { gen_result(call_js(&prop(&self.0, "next"), &self.0, &[&out(&v)])?) }
    fn throw(&self, e: Thrown) -> R<GenResult> { gen_result(call_js(&prop(&self.0, "throw"), &self.0, &[&err_out(e)])?) }
}
fn gen_result(r: JsValue) -> R<GenResult> {
    Ok(if unsafe { is_thenable(&r) } { GenResult::Async(Promise::from_js_decoded(raw(&r), gen_step)) } else { GenResult::Sync(gen_step(raw(&r))) })
}
/// `{ done, value }`; a yielded thenable is a flight the action waits for
fn gen_step(r: Js) -> GenStep {
    let r = js(r);
    let v = prop(&r, "value");
    if unsafe { truthy(&prop(&r, "done")) } { return GenStep::Done(val(&v)) }
    let w = unsafe { assimilable(&v) };
    if !w.is_undefined() {
        let f = Value::new(Flight::Promise(Promise::from_js_decoded(raw(&w), settled_in)));
        remember(&f, &v);
        return GenStep::Yield(f);
    }
    GenStep::Yield(val(&v))
}
unsafe extern "C" {
    // A yielded value as a thenable the core can wait on, or `undefined` for a plain value (`isThenable`: an object
    // with a `then` method). The core cannot meet a `then` getter or method that throws (a `port::Promise` cannot):
    // the throw becomes a rejection, delivered when `then` is called, synchronously, as the TypeScript's catch does;
    // a callback after the first, or a throw after one, is ignored (A+ 2.3.3.3.4.1). A native promise as it is.
    #[link_name = "js:= ((v) => { if (v === null || typeof v !== \"object\") return undefined; let then; try { then = v.then; } catch (e) { return { then(f, r) { r(e); } }; } if (typeof then !== \"function\") return undefined; if (v instanceof Promise) return v; return { then(f, r) { let called = false; try { then.call(v, x => { if (!called) { called = true; f(x); } }, e => { if (!called) { called = true; r(e); } }); } catch (e) { if (!called) { called = true; r(e); } } } }; })($0)"]
    fn assimilable(v: &JsValue) -> JsValue;
}
/// `action(genFn)`: `(...args) => Promise`
#[wasm_bindgen(js_name = action)]
pub fn action_export(gen_fn: JsValue) -> JsValue {
    let a = action(move |args: JsValue| -> R<Rc<dyn ActionGenerator>> {
        let it = func(&gen_fn).apply(&undef(), args.unchecked_ref()).map_err(err_in)?;
        Ok(Rc::new(JsGenerator(it)))
    });
    js_fn_args(move |args| a(args).map(|p| promise_js(&p)))
}

// ---- map.ts

/// a list as the core reads it: a JS array as an `Array`; anything else reads as `[]`
/// (a JS array, a store's proxy among them, goes in as the object it is: map.rs reads it through `port::Object`, so a
/// trap's throw — a pending store's `NotReadyError` — is an `Err` the list's computation catches)
/// Any object counts, as map.ts reads `list.length` and its slots: a seedless derived store's root is a record that a
/// list landing makes array-like.
fn list_in(j: &JsValue) -> Value {
    if !unsafe { is_object(j) } { return Value::undefined() }
    val(j)
}
/// `mapArray(list, map, { keyed?, fallback?, name? }?)`
#[wasm_bindgen(js_name = mapArray)]
pub fn map_array(list: JsValue, map_fn: JsValue, options: JsValue) -> Result<JsValue, JsValue> {
    let l: Accessor = Func::from_rc(Rc::new(move || Ok(list_in(&rcall0(&list)?))) as Rc<dyn Fn() -> R<Value>>);
    let m = func(&map_fn);
    let mf = if unsafe { length(&map_fn) } > 1.0 {
        MapFn::Two(Func::from_rc(Rc::new(move |v: Value, i: Value| call2(&m, &out(&v), &out(&i))) as Rc<dyn Fn(Value, Value) -> R<Value>>))
    } else {
        MapFn::One(Func::from_rc(Rc::new(move |v: Value| call1(&m, &out(&v))) as Rc<dyn Fn(Value) -> R<Value>>))
    };
    let o = if unsafe { is_object(&options) } {
        let keyed = prop(&options, "keyed");
        let fallback = prop(&options, "fallback");
        Some(MapArrayOptions {
            keyed: if unsafe { is_fn(&keyed) } { let k = func(&keyed); Keyed::By(Func::from_rc(Rc::new(move |item: Value| call1(&k, &out(&item))))) }
                else if unsafe { is_false(&keyed) } { Keyed::Index } else { Keyed::Identity },
            fallback: if unsafe { is_fn(&fallback) } { Some(accessor_fn(&fallback)) } else { None },
            name: opt_str(&options, "name"),
        })
    } else { None };
    Ok(accessor_js(&rethrow(map::mapArray(l, mf, o))?))
}
/// `repeat(count, map, { from?, fallback?, name? }?)`
#[wasm_bindgen]
pub fn repeat(count: JsValue, map_fn: JsValue, options: JsValue) -> Result<JsValue, JsValue> {
    let n: Accessor = Func::from_rc(Rc::new(move || Ok(num_in(&rcall0(&count)?))) as Rc<dyn Fn() -> R<Value>>);
    let m = func(&map_fn);
    let mf = Func::from_rc(Rc::new(move |i: f64| call1(&m, &JsValue::from_f64(i))) as Rc<dyn Fn(f64) -> R<Value>>);
    let o = if unsafe { is_object(&options) } {
        let (from, fallback) = (prop(&options, "from"), prop(&options, "fallback"));
        Some(RepeatOptions {
            from: if unsafe { is_fn(&from) } { Some(Func::from_rc(Rc::new(move || Ok(num_in(&rcall0(&from)?))) as Rc<dyn Fn() -> R<Value>>)) } else { None },
            fallback: if unsafe { is_fn(&fallback) } { Some(accessor_fn(&fallback)) } else { None },
            name: opt_str(&options, "name"),
        })
    } else { None };
    Ok(accessor_js(&rethrow(map::repeat(n, mf, o))?))
}

// ---- flatten.ts (boundaries.rs)

/// a children tree as the core reads it: a zero-argument function is a thunk (its result read the same way when it is
/// called), an array an `Array`; booleans and `""` as Rust values (non-rendered), `null` as `undefined` when skipped
pub(crate) fn child_in(j: &JsValue, skip: bool) -> Value {
    if unsafe { is_fn(j) } && unsafe { length(j) } == 0.0 {
        let f = j.clone();
        let v = Value::new::<Accessor>(Func::from_rc(Rc::new(move || Ok(child_in(&rcall0(&f)?, skip))) as Rc<dyn Fn() -> R<Value>>));
        remember(&v, j);
        return v;
    }
    if unsafe { is_array(j) } {
        let a = Array::new();
        for i in 0..unsafe { length(j) } as usize { a.push(child_in(&unsafe { at(j, i as f64) }, skip)) }
        return Value::new(a);
    }
    if let Some(b) = j.as_bool() { return Value::with_eq(b) }
    if j.as_string().is_some_and(|s| s.is_empty()) { return Value::with_eq(String::new()) }
    if skip && j.is_null() { return Value::undefined() }
    val(j)
}
/// `flatten(children, { skipNonRendered?, doNotUnwrap? }?)`
#[wasm_bindgen(js_name = flatten)]
pub fn flatten_export(children: JsValue, options: JsValue) -> Result<JsValue, JsValue> {
    let o = if unsafe { is_object(&options) } { Some(FlattenOptions { skipNonRendered: opt_bool(&options, "skipNonRendered"), doNotUnwrap: opt_bool(&options, "doNotUnwrap") }) } else { None };
    let skip = o.is_some_and(|o| o.skipNonRendered);
    rethrow(flatten(child_in(&children, skip), o)).map(|v| out(&v))
}

// ---- deferred.ts, reveal.ts, affects.ts

/// `createDeferred` and `affects` stand on affects-marks.ts, which lazuli-signals has as stubs that panic, and a panic
/// poisons the whole module (every later call throws). Until it is ported they throw at once instead: turn this on
/// with the port.
const AFFECTS_MARKS_PORTED: bool = true;
fn marks_unported(name: &str) -> JsValue {
    unsafe { error(&format!("lazuli: {name} is not available yet: affects-marks.ts is not ported")) }
}

#[wasm_bindgen(js_name = createDeferred)]
pub fn create_deferred(f: JsValue, options: JsValue) -> Result<JsValue, JsValue> {
    if !AFFECTS_MARKS_PORTED { return Err(marks_unported("createDeferred")) }
    Ok(accessor_js(&rethrow(lazuli_signals::deferred::createDeferred(compute_fn(&f), node_options(&options).as_ref()))?))
}
/// `createRevealOrder(fn, { order?, collapsed? }?)`
#[wasm_bindgen(js_name = createRevealOrder)]
pub fn create_reveal_order(f: JsValue, options: JsValue) -> Result<JsValue, JsValue> {
    let (order, collapsed) = (prop(&options, "order"), prop(&options, "collapsed"));
    let o = RevealOrderOptions {
        order: if unsafe { is_fn(&order) } {
            Some(Func::from_rc(Rc::new(move || Ok(match rcall0(&order)?.as_string().as_deref() {
                Some("together") => RevealOrder::Together, Some("natural") => RevealOrder::Natural, _ => RevealOrder::Sequential,
            })) as Rc<dyn Fn() -> R<RevealOrder>>))
        } else { None },
        collapsed: if unsafe { is_fn(&collapsed) } { Some(Func::from_rc(Rc::new(move || Ok(unsafe { truthy(&rcall0(&collapsed)?) })) as Rc<dyn Fn() -> R<bool>>)) } else { None },
    };
    let f = func(&f);
    rethrow(createRevealOrder(move || call0(&f), Some(o))).map(|v| out(&v))
}
/// `affects(target, key?)`
#[wasm_bindgen]
pub fn affects(target: JsValue, key: JsValue) -> Result<(), JsValue> {
    if !AFFECTS_MARKS_PORTED { return Err(marks_unported("affects")) }
    rethrow(lazuli_signals::affects::affects(&refreshable(&target), opt_val(&key)))
}

// ---- from.ts

/// `Teardown`: a function, an object with `unsubscribe()`, or nothing
fn teardown(t: JsValue) -> Teardown {
    if unsafe { is_fn(&t) } { return Teardown::Fn(void_fn(&t)) }
    let u = prop(&t, "unsubscribe");
    if unsafe { is_object(&t) } && unsafe { is_fn(&u) } { return Teardown::Unsubscribe(disposable(move || call_js(&u, &t, &[]).map(|_| ()))) }
    Teardown::None
}
fn observer_js(next: from_mod::NextFn, err: from_mod::ErrorFn, complete: from_mod::CompleteFn) -> (JsValue, JsValue, JsValue) {
    (js_fn1(move |v| { next(val(&v)); Ok(undef()) }), js_fn1(move |e| { err(err_in(e)); Ok(undef()) }), js_fn0(move || { complete(); Ok(undef()) }))
}
/// `obs.subscribe({ next, error, complete })`
fn observable_subscribe(obs: JsValue) -> ObservableSubscribe {
    Func::from_rc(Rc::new(move |o: FromObserver| {
        let (n, e, c) = observer_js(o.next, o.error, o.complete);
        Ok(teardown(call_js(&prop(&obs, "subscribe"), &obs, &[&unsafe { observer_obj(&n, &e, &c) }])?))
    }))
}
/// a Rust async iterable as a JS one (its `next()` returning a buffered result bare, as the core's does); it carries
/// the Rust iterable, so returning it from a computation hands the core that, not a wrapper of it
pub(crate) fn iterable_js(it: AsyncIterable) -> JsValue {
    let i = it.clone();
    let o = unsafe { async_iterable_obj(&js_fn0(move || Ok(iterator_js(i()?)))) };
    let v = Value::new(Flight::Iterable(it));
    unsafe { define_hidden(&o, &class("ITERABLE"), &js(value_to_js(&v))) }
    remember(&v, &o);
    o
}
fn iter_js(r: &IterResult) -> JsValue { unsafe { iter_result_obj(&out(&r.value), r.done) } }
fn iter_promise_js(p: Promise<IterResult>) -> JsValue {
    promise_js(&p.then(|r: IterResult| Ok(Next::Value(Value::with_eq(JsAny(raw(&iter_js(&r)))))), |e| Err(e)))
}
fn iterator_js(i: AsyncIterator) -> JsValue {
    let n = i.next.clone();
    let next = js_fn0(move || Ok(match n()? { IterStep::Ready(r) => iter_js(&r), IterStep::Later(p) => iter_promise_js(p) }));
    match i.r#return {
        Some(rf) => {
            let ret = js_fn0(move || Ok(match rf()? {
                Some(p) => iter_promise_js(p),
                None => unsafe { promise_resolve(&iter_result_obj(&undef(), true)) },
            }));
            unsafe { iterator_obj(&next, &ret) }
        }
        None => unsafe { iterator_obj_next(&next) },
    }
}
/// `from(source)`: a subscribe function, an Observable (or its interop method), or an async iterable
#[wasm_bindgen(js_name = from)]
pub fn from_export(source: JsValue) -> Result<JsValue, JsValue> {
    let src = if unsafe { is_fn(&source) } {
        let f = source.clone();
        FromSource::Subscribe(Func::from_rc(Rc::new(move |next, err, complete| {
            let (n, e, c) = observer_js(next, err, complete);
            Ok(teardown(call_js(&f, &undef(), &[&n, &e, &c])?))
        }) as Rc<dyn Fn(from_mod::NextFn, from_mod::ErrorFn, from_mod::CompleteFn) -> R<Teardown>>) as SubscribeFn)
    } else {
        let sym = unsafe { symbol_observable() };
        let mut interop = if sym.is_undefined() { undef() } else { unsafe { get_prop(&source, &sym) } };
        if interop.is_null_or_undefined() { interop = prop(&source, "@@observable") }
        if unsafe { is_fn(&interop) } {
            let s2 = source.clone();
            FromSource::Interop(Func::from_rc(Rc::new(move || {
                let obs = call_js(&interop, &s2, &[])?;
                Ok(if unsafe { truthy(&obs) } && unsafe { is_fn(&prop(&obs, "subscribe")) } { Some(observable_subscribe(obs)) } else { None })
            })))
        } else if unsafe { truthy(&source) } && unsafe { is_fn(&prop(&source, "subscribe")) } {
            FromSource::Observable(observable_subscribe(source.clone()))
        } else if unsafe { is_async_iterable(&source) } {
            FromSource::Iterable(async_iterable(source.clone()))
        } else { FromSource::Other(val(&source)) }
    };
    Ok(iterable_js(rethrow(from_mod::from(src))?))
}

// ---- owner.ts, core.ts

#[wasm_bindgen(js_name = createOwner)]
pub fn create_owner(options: JsValue) -> Result<JsValue, JsValue> {
    Ok(node_js(&rethrow(owner::createOwner(opt_str(&options, "id"), opt_bool(&options, "transparent")))?))
}
#[wasm_bindgen(js_name = runWithOwner)]
pub fn run_with_owner(o: JsValue, f: JsValue) -> Result<JsValue, JsValue> {
    let f = func(&f);
    rethrow(c::runWithOwner(owner_arg(&o), || call0(&f))).map(|v| out(&v))
}
#[wasm_bindgen(js_name = isDisposed)]
pub fn is_disposed(o: JsValue) -> bool { owner::isDisposed(&node_of(&o)) }
#[wasm_bindgen(js_name = getObserver)]
pub fn get_observer() -> JsValue { owner::getObserver().map(|o| node_js(&o)).unwrap_or(JsValue::NULL) }
#[wasm_bindgen(js_name = isEqual)]
pub fn is_equal(a: JsValue, b: JsValue) -> bool { c::isEqual(&val(&a), &val(&b)) }
/// (core/index.js re-exports constants.js; the ones Solid's tests import)
#[wasm_bindgen(js_name = CONFIG_TRANSPARENT, constant)]
pub fn config_transparent() -> JsValue { JsValue::from_f64(lazuli_signals::core::constants::CONFIG_TRANSPARENT as f64) }
#[wasm_bindgen(js_name = SUPPORTS_PROXY, constant)]
pub fn supports_proxy_export() -> JsValue { JsValue::from_bool(unsafe { supports_proxy() }) }

#[wasm_bindgen(js_name = setSnapshotCapture)]
pub fn set_snapshot_capture(active: JsValue) { c::setSnapshotCapture(unsafe { truthy(&active) }) }
/// `markSnapshotScope(owner, served?)`: with `served` given (even `undefined`) it is a hydrated computed's answer
#[wasm_bindgen(js_name = markSnapshotScope, constant)]
pub fn mark_snapshot_scope() -> JsValue {
    js_fn_args(|args| {
        let served = if unsafe { length(&args) } >= 2.0 { Some(val(&unsafe { at(&args, 1.0) })) } else { None };
        c::markSnapshotScope(&node_of(&unsafe { at(&args, 0.0) }), served);
        Ok(undef())
    })
}
#[wasm_bindgen(js_name = releaseSnapshotScope)]
pub fn release_snapshot_scope(o: JsValue) { c::releaseSnapshotScope(&node_of(&o)) }
#[wasm_bindgen(js_name = clearSnapshots)]
pub fn clear_snapshots() { c::clearSnapshots() }

// ---- context.ts

/// `createContext(defaultValue?, description?)`: `{ id, defaultValue }` (the Rust context under a private symbol).
/// Whether `defaultValue` was passed at all matters (dev), so this is a function of any number of arguments.
#[wasm_bindgen(js_name = createContext, constant)]
pub fn create_context() -> JsValue {
    js_fn_args(|args| {
        let (d, desc) = (unsafe { at(&args, 0.0) }, unsafe { at(&args, 1.0) });
        let ctx = createContext(if unsafe { length(&args) } >= 1.0 { Some(val(&d)) } else { None }, desc.as_string());
        let o = unsafe { context_obj(&desc, &d) };
        if ctx._undefinedDefault { unsafe { set_prop(&o, &JsValue::from_str("_undefinedDefault"), &JsValue::from_bool(true)) } }
        unsafe { define_hidden(&o, &class("CONTEXT"), &js(value_to_js(&Value::new(ctx)))) }
        Ok(o)
    })
}
/// The Rust context of a JS context. Solid's own `getContext`/`setContext` read only `context.id` (a symbol) and
/// `context.defaultValue`, so a context made elsewhere, as solid-js's `createContext` makes its provider function
/// with those two properties, is one too: the first time it is seen, it gets a Rust context of its own, kept on it.
fn context_of(o: &JsValue) -> R<Context> {
    let h = unsafe { get_prop(o, &class("CONTEXT")) };
    if !h.is_undefined() { return Ok(val(&h).get::<Context>()) }
    let id = if o.is_undefined() || o.is_null() { undef() } else { prop(o, "id") };
    if unsafe { type_of(&id) } != "symbol" { return Err(throw(unsafe { type_error("expected a context: createContext's, or an object with an `id` symbol and a `defaultValue`") })) }
    // (the description only names the context in dev messages, which this build has none of)
    let ctx = createContext(Some(val(&prop(o, "defaultValue"))), None);
    unsafe { define_hidden(o, &class("CONTEXT"), &js(value_to_js(&Value::new(ctx.clone())))) }
    Ok(ctx)
}
/// `owner: Owner | null = getOwner()`
fn owner_or_current(o: &JsValue) -> Option<N> { if o.is_undefined() { owner::getOwner() } else { owner_arg(o) } }
#[wasm_bindgen(js_name = getContext)]
pub fn get_context(context: JsValue, o: JsValue) -> Result<JsValue, JsValue> {
    let ctx = rethrow(context_of(&context))?;
    rethrow(getContext(&ctx, owner_or_current(&o))).map(|v| out(&v))
}
#[wasm_bindgen(js_name = setContext)]
pub fn set_context(context: JsValue, value: JsValue, o: JsValue) -> Result<(), JsValue> {
    let ctx = rethrow(context_of(&context))?;
    rethrow(setContext(&ctx, opt_val(&value), owner_or_current(&o)))
}

// ---- scheduler.ts, external.ts, error-hooks.ts

#[wasm_bindgen(js_name = enforceLoadingBoundary)]
pub fn enforce_loading_boundary(enabled: JsValue) { scheduler::enforceLoadingBoundary(unsafe { truthy(&enabled) }) }

/// `enableExternalSource({ factory, untrack? })`
#[wasm_bindgen(js_name = enableExternalSource)]
pub fn enable_external_source(config: JsValue) {
    let factory = prop(&config, "factory");
    let untrack = prop(&config, "untrack");
    let factory: ExternalSourceFactory = Func::from_rc(Rc::new(move |f: ComputeFn, trigger: Disposable| {
        let jf = js_fn1(move |x| f(opt_val(&x)).map(|v| out(&v)));
        let jt = js_fn0(move || trigger().map(|_| undef()));
        let src = call_js(&factory, &undef(), &[&jf, &jt])?;
        Ok(ExternalSource { track: compute_fn(&prop(&src, "track")), dispose: void_fn(&prop(&src, "dispose")) })
    }));
    let untrack: Option<UntrackFn> = if unsafe { is_fn(&untrack) } {
        Some(Func::from_rc(Rc::new(move |f: &dyn Fn() -> R<Value>| {
            // `f` lives for this call: the JS function standing for it refuses to run once the call has returned
            let p: *const (dyn Fn() -> R<Value> + '_) = f;
            let p: *const (dyn Fn() -> R<Value> + 'static) = unsafe { core::mem::transmute(p) };
            let alive = Rc::new(Cell::new(true));
            let result: Rc<Slot<Option<Value>>> = Rc::new(Slot::new(None));
            let (a, r) = (alive.clone(), result.clone());
            let jf = js_fn0(move || {
                if !a.get() { return Err(throw(unsafe { error("untrack: the function was called after untrack returned") })) }
                let v = unsafe { (*p)() }?;
                r.set(Some(v.clone()));
                Ok(out(&v))
            });
            let j = call_js(&untrack, &undef(), &[&jf]);
            alive.set(false);
            let j = j?;
            // (what `fn` returned, as the Rust value it was, when the hook passed it through)
            Ok(match result.take() { Some(v) if c::isEqual(&val(&out(&v)), &val(&j)) => v, _ => val(&j) })
        }) as Rc<dyn Fn(&dyn Fn() -> R<Value>) -> R<Value>>))
    } else { None };
    enableExternalSource(ExternalSourceConfig { factory, untrack })
}
/// (core/index.js) @internal
#[wasm_bindgen(js_name = _resetExternalSourceConfig)]
pub fn reset_external_source_config() { lazuli_signals::core::external::_resetExternalSourceConfig() }

/// `(error, { ownerPath?, boundaryPath? }) => void`
fn client_hook(f: &JsValue) -> ClientErrorHook {
    let f = f.clone();
    Func::from_rc(Rc::new(move |e: &Thrown, ctx: &ClientErrorContext| {
        let o = unsafe { object() };
        if let Some(p) = &ctx.ownerPath { unsafe { set_prop(&o, &JsValue::from_str("ownerPath"), &string_array(p)) } }
        if let Some(p) = &ctx.boundaryPath { unsafe { set_prop(&o, &JsValue::from_str("boundaryPath"), &string_array(p)) } }
        call_js(&f, &undef(), &[&err_out(e.clone()), &o]).map(|_| ())
    }))
}
#[wasm_bindgen(js_name = configureClientErrors)]
pub fn configure_client_errors(config: JsValue) -> Result<(), JsValue> {
    let on = prop(&config, "onError");
    if unsafe { truthy(&config) } && !on.is_undefined() && !unsafe { is_fn(&on) } {
        return Err(unsafe { type_error(&format!("Invalid onError: expected a function, received {}.", type_of(&on))) });
    }
    configureClientErrors(if unsafe { truthy(&config) } { Some(ClientErrorsConfig { onError: if unsafe { is_fn(&on) } { Some(client_hook(&on)) } else { None } }) } else { None });
    Ok(())
}
/// `ROOT_ERROR_HOOK`: `Symbol.for("solid-js/root-error-hook")`; `owner[ROOT_ERROR_HOOK] = hook` parks the hook for the
/// core
#[wasm_bindgen(js_name = ROOT_ERROR_HOOK, constant)]
pub fn root_error_hook() -> JsValue {
    let set = js_fn1(|args| {
        let (this, v) = (unsafe { at(&args, 0.0) }, unsafe { at(&args, 1.0) });
        let n = node_of(&this);
        if unsafe { is_fn(&v) } { scheduler::ROOT_ERROR_HOOK.with(|m| m.set(n, client_hook(&v))) } else { scheduler::ROOT_ERROR_HOOK.with(|m| { m.delete(&n); }) }
        Ok(undef())
    });
    unsafe { install_root_error_hook(&class("ROOT_ERROR_HOOK"), &set) }
}

// ---- @internal (index.ts, core/index.js)

#[wasm_bindgen(js_name = runRefCallback)]
pub fn run_ref_callback(f: JsValue) -> Result<(), JsValue> { rethrow(c::runRefCallback(|| rcall0(&f).map(|_| ()))) }
#[wasm_bindgen(js_name = strictReadTracked)]
pub fn strict_read_tracked(f: JsValue, label: JsValue) -> Result<JsValue, JsValue> {
    let f = func(&f);
    rethrow(c::strictReadTracked(|| call0(&f), label.as_string().as_deref())).map(|v| out(&v))
}
#[wasm_bindgen(js_name = setWriteHook)]
pub fn set_write_hook(hook: JsValue) {
    c::setWriteHook(if unsafe { is_fn(&hook) } {
        Some(Func::from_rc(Rc::new(move |n: Option<c::WriteSubject<'_>>| {
            let arg = match n { Some(c::WriteSubject::Node(n)) => node_js(n), Some(c::WriteSubject::Store(o)) => out(&o.to_value()), None => undef() };
            call_js(&hook, &undef(), &[&arg]).map(|_| ())
        })))
    } else { None })
}
#[wasm_bindgen(js_name = setSignalIdentities)]
pub fn set_signal_identities(on: JsValue) { lazuli_signals::core::identities::setSignalIdentities(unsafe { truthy(&on) }) }
#[wasm_bindgen(js_name = setReadWatch)]
pub fn set_read_watch(watch: JsValue) {
    lazuli_signals::core::identities::setReadWatch(if unsafe { is_fn(&watch) } {
        Some(Func::from_rc(Rc::new(move |n: &N| { if let Err(e) = call_js(&watch, &undef(), &[&node_js(n)]) { wasm_bindgen::throw_val(err_out(e)) } })))
    } else { None })
}
#[wasm_bindgen(js_name = signalName)]
pub fn signal_name(node: JsValue) -> Option<String> {
    if node.is_null_or_undefined() { return None }
    lazuli_signals::core::identities::signalName(Some(lazuli_signals::core::identities::Named::Signal(&node_of(&node))))
}
#[wasm_bindgen(js_name = setSwapHook)]
pub fn set_swap_hook(f: JsValue) { scheduler::setSwapHook(void_cb(&f)) }
#[wasm_bindgen(js_name = isHidden)]
pub fn is_hidden(node: JsValue) -> bool { scheduler::isHidden(&node_of(&node)) }
#[wasm_bindgen(js_name = heldRead)]
pub fn held_read() -> u32 { c::heldRead() }
#[wasm_bindgen(js_name = runAsSolidCopy)]
pub fn run_as_solid_copy(f: JsValue) -> Result<JsValue, JsValue> {
    let f = func(&f);
    rethrow(lazuli_signals::core::copies::runAsSolidCopy(|| call0(&f))).map(|v| out(&v))
}
#[wasm_bindgen(js_name = checkForeignOwnerless)]
pub fn check_foreign_ownerless() { lazuli_signals::core::copies::checkForeignOwnerless() }

/// `__smallMoveHits()` (map.ts, @internal): how many keyed reconciliations took the small-move path
#[wasm_bindgen(js_name = __smallMoveHits)]
pub fn small_move_hits() -> u32 { lazuli_signals::map::__smallMoveHits() }

// ---- store/index.ts

use lazuli_signals::store::{self as st, projection, store_path, utils};
use lazuli_signals::store::types::{DraftFn, KeyFn, ProjectionKey, ProjectionOptions, StoreOptions, StoreSetter};
use port::{Obj, Object, PropertyKey, Symbol};

/// The store exports stand on store.ts (store.rs, another group's port, in progress), whose stubs panic, and a panic
/// poisons the whole module (every later call throws, store or not). Until it is ported they throw at once instead:
/// turn this on with the port. (`$PROXY`.., `storePath`, `merge`/`omit` and the source helpers are not gated.)
const STORES_PORTED: bool = true;
fn stores(name: &str) -> Result<(), JsValue> {
    crate::web::install_errors();
    if STORES_PORTED { Ok(()) } else { Err(unsafe { error(&format!("lazuli: {name} is not available yet: store.ts is not ported")) }) }
}

/// a `port::Symbol` as the JS symbol it is
pub(crate) fn sym_js(s: &Symbol) -> JsValue { js(value_to_js(&Value::with_eq(s.clone()))) }
/// a JS object (a plain object, an array, a store proxy) as an `Object`
fn obj_in(v: &JsValue) -> R<Object> {
    Object::from_value(&val(v)).ok_or_else(|| throw(unsafe { type_error("lazuli: expected an object") }))
}
fn obj_out(o: &Object) -> JsValue { out(&o.to_value()) }
/// a JS property key (a string, a symbol, a number as its string)
fn key_in(v: &JsValue) -> R<PropertyKey> {
    if let Some(n) = v.as_f64() { return Ok(PropertyKey::str(&if n.fract() == 0.0 && n.abs() < 1e21 { format!("{}", n as i64) } else { format!("{n}") })) }
    PropertyKey::from_value(&val(v)).ok_or_else(|| throw(unsafe { type_error("lazuli: expected a property key") }))
}
/// `(item) => key` from JS
fn key_fn(f: &JsValue) -> KeyFn { let f = func(f); Func::from_rc(Rc::new(move |item: &Value| call1(&f, &out(item)))) }
/// `key?: string | ((item) => any) | null`: `None` when `undefined`
fn projection_key(k: &JsValue) -> Option<ProjectionKey> {
    if k.is_undefined() { None } else if k.is_null() { Some(ProjectionKey::Null) }
    else if unsafe { is_fn(k) } { Some(ProjectionKey::Fn(key_fn(k))) }
    else { Some(ProjectionKey::Name(k.as_string().unwrap_or_else(|| unsafe { type_of(k) }))) }
}
fn store_options(o: &JsValue) -> Option<StoreOptions> {
    if !unsafe { is_object(o) } { return None }
    Some(StoreOptions { name: opt_str(o, "name"), loc: opt_str(o, "loc"), shallow: opt_bool(o, "shallow") })
}
fn projection_options(o: &JsValue) -> Option<ProjectionOptions> {
    if !unsafe { is_object(o) } { return None }
    Some(ProjectionOptions {
        name: opt_str(o, "name"), loc: opt_str(o, "loc"), shallow: opt_bool(o, "shallow"),
        key: projection_key(&prop(o, "key")), seedLoadingValue: opt_bool(o, "seedLoadingValue"),
    })
}
/// `(draft) => T | void | Promise | AsyncIterable` from JS (the derive: what it returns as a computation's result)
fn draft_fn(f: &JsValue) -> DraftFn {
    let f = func(f);
    Func::from_rc(Rc::new(move |draft: Object| call1(&f, &obj_out(&draft)).and_then(computed_result)))
}
/// `() => T | Promise | AsyncIterable` from JS (a seedless derive)
fn seedless_fn(f: &JsValue) -> Func<dyn Fn() -> R<Value>> {
    let f = func(f);
    Func::from_rc(Rc::new(move || call0(&f).and_then(computed_result)))
}
/// a store's setter for JS: `setStore(fn)`
fn store_setter_js(set: StoreSetter) -> JsValue {
    js_fn1(move |f| { set(draft_fn(&f))?; Ok(undef()) })
}
fn store_pair((store, set): (Object, StoreSetter)) -> JsValue { pair(obj_out(&store), store_setter_js(set)) }

#[wasm_bindgen(js_name = "$PROXY", constant)]
pub fn proxy_symbol() -> JsValue { sym_js(&st::PROXY()) }
#[wasm_bindgen(js_name = "$TARGET", constant)]
pub fn target_symbol() -> JsValue { sym_js(&st::TARGET()) }
#[wasm_bindgen(js_name = "$TRACK", constant)]
pub fn track_symbol() -> JsValue { sym_js(&st::TRACK()) }
#[wasm_bindgen(js_name = "$RECORD", constant)]
pub fn record_symbol() -> JsValue { sym_js(&st::RECORD()) }

/// `createStore(initialValue, options?)`, `createStore(fn, seed?: null, options?)`, `createStore(fn, seed, options?)`
#[wasm_bindgen(js_name = createStore)]
pub fn create_store(first: JsValue, second: JsValue, third: JsValue) -> Result<JsValue, JsValue> {
    stores("createStore")?;
    if unsafe { is_fn(&first) } {
        let o = projection_options(&third);
        let r = if second.is_null_or_undefined() { st::createStore_fn(seedless_fn(&first), o.as_ref()) }
            else { st::createStore_seeded(draft_fn(&first), &rethrow(obj_in(&second))?, o.as_ref()) };
        return rethrow(r).map(store_pair);
    }
    let v = rethrow(obj_in(&first))?;
    rethrow(st::createStore(&v, store_options(&second).as_ref())).map(store_pair)
}
/// `createProjection(fn, seed?, options?)`
#[wasm_bindgen(js_name = createProjection)]
pub fn create_projection(f: JsValue, seed: JsValue, options: JsValue) -> Result<JsValue, JsValue> {
    stores("createProjection")?;
    let o = projection_options(&options);
    let r = if seed.is_null_or_undefined() { projection::createProjectionSeedless(draft_fn(&f), o.as_ref()) }
        else { projection::createProjection(draft_fn(&f), &rethrow(obj_in(&seed))?, o.as_ref()) };
    rethrow(r).map(|p| obj_out(&p))
}
/// `createOptimisticStore(initialValue, options?)`, `(fn, seed?: null, options?)`, `(fn, seed, options?)`
#[wasm_bindgen(js_name = createOptimisticStore)]
pub fn create_optimistic_store(first: JsValue, second: JsValue, third: JsValue) -> Result<JsValue, JsValue> {
    stores("createOptimisticStore")?;
    if unsafe { is_fn(&first) } {
        let o = projection_options(&third);
        let r = if second.is_null_or_undefined() { st::createOptimisticStore_fn(seedless_fn(&first), o) }
            else { st::createOptimisticStore_seeded(draft_fn(&first), &rethrow(obj_in(&second))?, o) };
        return rethrow(r).map(store_pair);
    }
    let v = rethrow(obj_in(&first))?;
    rethrow(st::createOptimisticStore(&v, store_options(&second))).map(store_pair)
}
/// `reconcile(value, key = "id")`: a setter transform
#[wasm_bindgen]
pub fn reconcile(value: JsValue, key: JsValue) -> Result<JsValue, JsValue> {
    stores("reconcile")?;
    let f = st::reconcile(val(&value), projection_key(&key));
    Ok(js_fn1(move |state| f(val(&state)).map(|v| out(&v))))
}
#[wasm_bindgen]
pub fn snapshot(value: JsValue) -> Result<JsValue, JsValue> { stores("snapshot")?; rethrow(st::snapshot(val(&value))).map(|v| out(&v)) }
#[wasm_bindgen]
pub fn deep(value: JsValue) -> Result<JsValue, JsValue> { stores("deep")?; rethrow(st::deep(val(&value))).map(|v| out(&v)) }
#[wasm_bindgen(js_name = isWrappable)]
pub fn is_wrappable(v: JsValue) -> Result<bool, JsValue> { stores("isWrappable")?; rethrow(st::isWrappable(&val(&v))) }
#[wasm_bindgen(js_name = markRaw)]
pub fn mark_raw(v: JsValue) -> Result<JsValue, JsValue> { stores("markRaw")?; rethrow(st::markRaw(val(&v))).map(|v| out(&v)) }
#[wasm_bindgen(js_name = storeIsShallow)]
pub fn store_is_shallow(p: JsValue) -> Result<bool, JsValue> { stores("storeIsShallow")?; rethrow(st::storeIsShallow(&val(&p))) }
#[wasm_bindgen(js_name = storeHasFamily)]
pub fn store_has_family(p: JsValue) -> Result<bool, JsValue> { stores("storeHasFamily")?; rethrow(st::storeHasFamily(&val(&p))) }
#[wasm_bindgen(js_name = storeHasOptimisticFamily)]
pub fn store_has_optimistic_family(p: JsValue) -> Result<bool, JsValue> { stores("storeHasOptimisticFamily")?; rethrow(st::storeHasOptimisticFamily(&val(&p))) }
/// @internal `storeName(x)`
#[wasm_bindgen(js_name = storeName)]
pub fn store_name(x: JsValue) -> Result<JsValue, JsValue> {
    stores("storeName")?;
    let v = opt_val(&x);
    rethrow(lazuli_signals::store::edges::storeName(v.as_ref())).map(|n| n.map(|n| JsValue::from_str(&n)).unwrap_or(undef()))
}

/// one `storePath` part: keys (an array), a filter (a function), a range (`{ from?, to?, by? }`) or a key
fn path_part(p: &JsValue) -> R<store_path::Part> {
    if unsafe { is_array(p) } {
        let n = unsafe { length(p) } as usize;
        return Ok(store_path::Part::Keys((0..n).map(|i| key_in(&unsafe { at(p, i as f64) })).collect::<R<_>>()?));
    }
    if unsafe { is_fn(p) } {
        let f = func(p);
        return Ok(store_path::Part::Filter(Func::from_rc(Rc::new(move |item: Value, i: f64| {
            call2(&f, &out(&item), &JsValue::from_f64(i)).map(|r| r.truthy())
        }))));
    }
    if unsafe { is_object(p) } {
        let num = |k: &str| prop(p, k).as_f64();
        return Ok(store_path::Part::Range(store_path::StorePathRange { from: num("from"), to: num("to"), by: num("by") }));
    }
    Ok(store_path::Part::Key(key_in(p)?))
}
/// `storePath(...path, value)`, with `storePath.DELETE`
#[wasm_bindgen(js_name = storePath, constant)]
pub fn store_path_export() -> JsValue {
    let f = js_fn_args(|args| {
        let n = unsafe { length(&args) } as usize;
        let parts = (0..n.saturating_sub(1)).map(|i| path_part(&unsafe { at(&args, i as f64) })).collect::<R<Vec<_>>>()?;
        let last = if n == 0 { undef() } else { unsafe { at(&args, (n - 1) as f64) } };
        let setter = if unsafe { is_fn(&last) } {
            let g = func(&last);
            store_path::PathSetter::Update(Func::from_rc(Rc::new(move |prev: Value| call1(&g, &out(&prev)))))
        } else { store_path::PathSetter::Value(val(&last)) };
        let path = store_path::storePath(parts, setter);
        Ok(js_fn1(move |state| { path(val(&state))?; Ok(undef()) }))
    });
    unsafe { set_prop(&f, &JsValue::from_str("DELETE"), &sym_js(&store_path::storePath__DELETE())) }
    f
}

/// one argument of `merge`/`omit`
fn props_source(v: &JsValue) -> utils::PropsSource {
    if unsafe { is_fn(v) } { utils::PropsSource::Fn(accessor_fn(v)) } else { utils::PropsSource::Value(val(v)) }
}
/// `merge(...sources)`
#[wasm_bindgen(js_name = merge, constant)]
pub fn merge_export() -> JsValue {
    js_fn_args(|args| {
        let n = unsafe { length(&args) } as usize;
        let sources: Vec<utils::PropsSource> = (0..n).map(|i| props_source(&unsafe { at(&args, i as f64) })).collect();
        utils::merge(&sources).map(|v| out(&v))
    })
}
/// `omit(props, ...keys)`
#[wasm_bindgen(js_name = omit, constant)]
pub fn omit_export() -> JsValue {
    js_fn_args(|args| {
        let n = unsafe { length(&args) } as usize;
        let props = props_source(&unsafe { at(&args, 0.0) });
        // `keys.length === 1 && typeof keys[0] === "function"`: a predicate
        let first = unsafe { at(&args, 1.0) };
        if n == 2 && unsafe { is_fn(&first) } {
            let f = func(&first);
            let hidden = Func::from_rc(Rc::new(move |k: &PropertyKey| call1(&f, &out(&k.to_value())).map(|r| r.truthy())) as Rc<dyn Fn(&PropertyKey) -> R<bool>>);
            return utils::omitBy(&props, hidden).map(|o| obj_out(&o));
        }
        let keys = (1..n).map(|i| key_in(&unsafe { at(&args, i as f64) })).collect::<R<Vec<_>>>()?;
        utils::omit(&props, keys).map(|o| obj_out(&o))
    })
}
/// `mergeSources(o)`: a merge view's sources, else `undefined`
#[wasm_bindgen(js_name = mergeSources)]
pub fn merge_sources(o: JsValue) -> Result<JsValue, JsValue> {
    rethrow(utils::mergeSources(&val(&o))).map(|s| s.map(|a| out(&Value::new(a))).unwrap_or(undef()))
}
// ---- the view records (`MergeView`, `OmitView`) consumers read: a JS object of each class holding the Rust record
// (`instanceof OmitView` is how @solidjs/web tells them apart), unwrapped again where they come back
#[allow(improper_ctypes)]
unsafe extern "C" {
    #[link_name = "js:= (globalThis.__lazuliOmitView ??= class OmitView { constructor(h) { this[\"@lazuli/view\"] = h; } })"]
    fn omit_view_class() -> JsValue;
    #[link_name = "js:= (globalThis.__lazuliMergeView ??= class MergeView { constructor(h, sources, kinds) { this[\"@lazuli/view\"] = h; this.sources = sources; this.kinds = kinds; } })"]
    fn merge_view_class() -> JsValue;
    #[link_name = "js:= new $0($1)"]
    fn new_omit(c: &JsValue, h: &JsValue) -> JsValue;
    #[link_name = "js:= new $0($1, $2, $3)"]
    fn new_merge(c: &JsValue, h: &JsValue, sources: &JsValue, kinds: &JsValue) -> JsValue;
    #[link_name = "js:= ($0 !== null && typeof $0 === \"object\" && \"@lazuli/view\" in $0) ? $0[\"@lazuli/view\"] : $0"]
    fn view_handle(v: &JsValue) -> JsValue;
    #[link_name = "js:= new Map()"]
    fn new_map() -> JsValue;
    #[link_name = "js:= ($0.set($1, $2), undefined)"]
    fn map_set(m: &JsValue, k: &JsValue, v: &JsValue);
}
fn omit_view_js(r: Obj<utils::OmitView>) -> JsValue { unsafe { new_omit(&omit_view_class(), &out(&Value::new(r))) } }
fn merge_view_js(r: Obj<utils::MergeView>) -> JsValue {
    let kinds = unsafe { new_array() };
    for i in 0..r.kinds.len() { unsafe { push(&kinds, &JsValue::from_f64(r.kinds.get(i).unwrap_or(0) as f64)) } }
    let sources = out(&Value::new(r.sources.clone()));
    unsafe { new_merge(&merge_view_class(), &out(&Value::new(r)), &sources, &kinds) }
}
/// a source as the core takes it: a view record's JS object is the record again
fn source_in(s: &JsValue) -> Value { val(&unsafe { view_handle(s) }) }
#[wasm_bindgen(js_name = OmitView, constant)]
pub fn omit_view_export() -> JsValue { unsafe { omit_view_class() } }
#[wasm_bindgen(js_name = MergeView, constant)]
pub fn merge_view_export() -> JsValue { unsafe { merge_view_class() } }
/// `viewOf(o)`: the record behind a merge() or omit() proxy, else `undefined`
#[wasm_bindgen(js_name = viewOf)]
pub fn view_of(o: JsValue) -> Result<JsValue, JsValue> {
    Ok(match rethrow(utils::viewOf(&val(&o)))? {
        None => undef(),
        Some(utils::ViewRecord::Omit(r)) => omit_view_js(r),
        Some(utils::ViewRecord::Merge(r)) => merge_view_js(r),
    })
}
#[wasm_bindgen(js_name = mergeView)]
pub fn merge_view(o: JsValue) -> Result<JsValue, JsValue> { Ok(rethrow(utils::mergeView(&val(&o)))?.map(merge_view_js).unwrap_or(undef())) }
#[wasm_bindgen(js_name = omitView)]
pub fn omit_view(o: JsValue) -> Result<JsValue, JsValue> { Ok(rethrow(utils::omitView(&val(&o)))?.map(omit_view_js).unwrap_or(undef())) }
/// `resolvedTable(o)`: a view's key → owning leaf table, as a `Map`, else `undefined`
#[wasm_bindgen(js_name = resolvedTable)]
pub fn resolved_table(o: JsValue) -> Result<JsValue, JsValue> {
    let Some(t) = rethrow(utils::resolvedTable(&val(&o)))? else { return Ok(undef()) };
    let m = unsafe { new_map() };
    t.for_each(|k, leaf| unsafe { map_set(&m, &out(&k.to_value()), &out(&leaf.to_value())) });
    Ok(m)
}
/// `sourceOwners(s, keys, owners)`: appends to the two arrays
#[wasm_bindgen(js_name = sourceOwners)]
pub fn source_owners(s: JsValue, keys: JsValue, owners: JsValue) -> Result<(), JsValue> {
    let (mut ks, mut os) = (Vec::new(), Vec::new());
    rethrow(obj_in(&s).and_then(|o| utils::sourceOwners(&o, &mut ks, &mut os)))?;
    for (k, o) in ks.iter().zip(os.iter()) { unsafe { push(&keys, &out(&k.to_value())); push(&owners, &out(&o.to_value())) } }
    Ok(())
}
#[wasm_bindgen(js_name = sourceKeys)]
pub fn source_keys(s: JsValue, kind: u32) -> Result<JsValue, JsValue> {
    let keys = rethrow(utils::sourceKeys(&source_in(&s), kind))?;
    let arr = unsafe { new_array() };
    for k in keys { unsafe { push(&arr, &out(&k.to_value())) } }
    Ok(arr)
}
#[wasm_bindgen(js_name = sourceHas)]
pub fn source_has(s: JsValue, kind: u32, key: JsValue) -> Result<bool, JsValue> {
    rethrow(key_in(&key).and_then(|k| utils::sourceHas(&source_in(&s), kind, &k)))
}
#[wasm_bindgen(js_name = sourceGet)]
pub fn source_get(s: JsValue, kind: u32, key: JsValue) -> Result<JsValue, JsValue> {
    let k = rethrow(key_in(&key))?;
    rethrow(utils::sourceGet(&source_in(&s), kind, &k)).map(|v| out(&v))
}
#[wasm_bindgen(js_name = hasStaticKeys)]
pub fn has_static_keys(o: JsValue) -> Result<bool, JsValue> { rethrow(obj_in(&o).and_then(|o| utils::hasStaticKeys(&o))) }
#[wasm_bindgen(js_name = isStatic)]
pub fn is_static(o: JsValue, key: JsValue) -> Result<bool, JsValue> {
    rethrow(obj_in(&o).and_then(|o| key_in(&key).and_then(|k| utils::isStatic(&o, &k))))
}
#[wasm_bindgen(js_name = SOURCE_PLAIN, constant)]
pub fn source_plain() -> JsValue { JsValue::from_f64(utils::SOURCE_PLAIN as f64) }
#[wasm_bindgen(js_name = SOURCE_OMIT, constant)]
pub fn source_omit() -> JsValue { JsValue::from_f64(utils::SOURCE_OMIT as f64) }
#[wasm_bindgen(js_name = SOURCE_PROXY, constant)]
pub fn source_proxy() -> JsValue { JsValue::from_f64(utils::SOURCE_PROXY as f64) }
#[wasm_bindgen(js_name = SOURCE_MEMO, constant)]
pub fn source_memo() -> JsValue { JsValue::from_f64(utils::SOURCE_MEMO as f64) }
#[wasm_bindgen(js_name = SOURCE_MERGE, constant)]
pub fn source_merge() -> JsValue { JsValue::from_f64(utils::SOURCE_MERGE as f64) }
