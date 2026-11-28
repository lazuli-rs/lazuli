//! Leak survey (natively): common app patterns, written as app code would write them (plain `Func::from_rc`
//! closures, no `Func::traced`), each repeated, then `collect()`: what stays alive per repetition. Writes happen
//! outside the root, as from an event handler (Solid's dev mode rejects a write inside an owned scope). On the web
//! JS's collector frees all of it, so this runs natively only.
//!
//! `cargo test --test leak_survey -- --nocapture --test-threads=1` prints the table.
#![cfg(not(limonite))]
use lazuli_signals::core::r#async::Flight;
use lazuli_signals::core::owner::createRoot;
use lazuli_signals::core::scheduler::flush;
use lazuli_signals::core::types::{disposable, WriteArg};
use lazuli_signals::map::{mapArray, MapFn};
use lazuli_signals::signals::{createEffect, createMemo, createSignal, onCleanup, Accessor, Setter};
use lazuli_signals::store::createStore;
use port::{collect, Func, Object, PropertyKey, Promise, Value};
use std::rc::Rc;

const N: usize = 200;

fn num(n: f64) -> Value { Value::with_eq(n) }
fn k(s: &str) -> PropertyKey { PropertyKey::str(s) }
fn live() -> usize { collect(); gcmodule::count_thread_tracked() }
fn compute(f: impl Fn() -> lazuli_signals::core::R<Value> + 'static) -> lazuli_signals::core::types::ComputeFn {
    Func::from_rc(Rc::new(move |_: Option<Value>| f()))
}
fn sink() -> lazuli_signals::signals::EffectFunction { Func::from_rc(Rc::new(|_: Value, _: Value| Ok(None))) }
fn write(set: &Setter, v: Value) { set(WriteArg::Value(v)).unwrap(); flush().unwrap(); }
fn array(items: impl IntoIterator<Item = f64>) -> Value {
    let a = Object::new_array();
    for (i, v) in items.into_iter().enumerate() { a.set(&PropertyKey::index(i as u32), num(v)).unwrap(); }
    a.to_value()
}

/// objects still alive per repetition of `once`, after a warm-up run (lazily made globals)
fn per_run(name: &str, once: impl Fn()) -> f64 {
    once();
    let before = live();
    for _ in 0..N { once() }
    let per = (live() as f64 - before as f64) / N as f64;
    println!("{name:<58} {per:>7.2} objects/run");
    per
}

/// a component: signal, memo of it, effect of the memo; written, then disposed
fn component() {
    let (dispose, set) = createRoot(|dispose| {
        let (count, set) = createSignal(num(1.0), None);
        let doubled = createMemo(compute(move || Ok(num(count.get()?.to_number() * 2.0))), None)?;
        createEffect(compute(move || doubled.get()), sink(), None)?;
        Ok((dispose, set))
    }, None, false).unwrap();
    flush().unwrap();
    write(&set, num(2.0));
    dispose().unwrap();
    flush().unwrap();
}

/// an effect whose effect function writes another signal (it captures the setter)
fn effect_writes_signal() {
    let (dispose, setA) = createRoot(|dispose| {
        let (a, setA) = createSignal(num(1.0), None);
        let (_b, setB) = createSignal(num(0.0), None);
        createEffect(compute(move || a.get()), Func::from_rc(Rc::new(move |v: Value, _: Value| { setB(WriteArg::Value(v))?; Ok(None) })), None)?;
        Ok((dispose, setA))
    }, None, false).unwrap();
    flush().unwrap();
    write(&setA, num(3.0));
    dispose().unwrap();
    flush().unwrap();
}

/// cleanups that capture their owner's state (an effect's returned cleanup, an `onCleanup`)
fn cleanup_captures_own_state() {
    let dispose = createRoot(|dispose| {
        let (s, set) = createSignal(num(1.0), None);
        let s2 = s.clone();
        createEffect(compute(move || s.get()), Func::from_rc(Rc::new(move |_: Value, _: Value| {
            let s3 = s2.clone();
            Ok(Some(disposable(move || { let _ = &s3; Ok(()) })))
        })), None)?;
        onCleanup(disposable(move || { let _ = &set; Ok(()) }))?;
        Ok(dispose)
    }, None, false).unwrap();
    flush().unwrap();
    dispose().unwrap();
    flush().unwrap();
}

/// `mapArray` over a signal of rows (`row_signals`: each row makes its own signal), the rows replaced `rounds`
/// times, then the root disposed
fn list(rounds: usize, row_signals: bool) {
    let (dispose, setItems) = createRoot(|dispose| {
        let (items, setItems) = createSignal(array((0..5).map(|i| i as f64)), None);
        let rows = mapArray(items.to_fn(), MapFn::One(Func::from_rc(Rc::new(move |v: Value| {
            if row_signals { let (row, _) = createSignal(v, None); row.get() } else { Ok(v) }
        }))), None)?;
        createEffect(compute(move || rows.get()), sink(), None)?;
        Ok((dispose, setItems))
    }, None, false).unwrap();
    flush().unwrap();
    for round in 0..rounds { write(&setItems, array((0..5).map(|i| (round * 10 + i + 100) as f64))) }
    dispose().unwrap();
    flush().unwrap();
}

/// a store read by an effect and written through its setter, then disposed and its handles dropped
fn store_with_setter() {
    let (dispose, handles) = createRoot(|dispose| {
        let init = Object::new();
        init.set(&k("a"), num(1.0))?;
        let (s, set) = createStore(&init, None)?;
        let s2 = s.clone();
        createEffect(compute(move || s2.get(&k("a"))), sink(), None)?;
        Ok((dispose, (s, set)))
    }, None, false).unwrap();
    flush().unwrap();
    (handles.1)(Func::from_rc(Rc::new(|d: Object| { d.set(&k("a"), num(2.0))?; Ok(Value::undefined()) }))).unwrap();
    flush().unwrap();
    dispose().unwrap();
    flush().unwrap();
    drop(handles);
}

/// a root dropped without being disposed (as in JS when nothing references it)
fn undisposed_root() {
    let set = createRoot(|_dispose| {
        let (count, set) = createSignal(num(1.0), None);
        createEffect(compute(move || count.get()), sink(), None)?;
        Ok(set)
    }, None, false).unwrap();
    flush().unwrap();
    write(&set, num(2.0));
}

/// an async memo (`effect`: read by an effect) whose promise settles (`settle`: 0 never, 1 resolved, 2 rejected)
/// after the root is disposed, or before it (`before`)
fn async_memo(effect: bool, settle: u8, before: bool) {
    let (dispose, resolvers) = createRoot(|dispose| {
        let (p, r) = Promise::<Value>::with_resolvers();
        let memo = createMemo(compute(move || Ok(Value::new(Flight::Promise(p.clone())))), None)?;
        if effect { let m: Accessor = memo.to_fn(); createEffect(compute(move || m()), sink(), None)?; }
        Ok((dispose, r))
    }, None, false).unwrap();
    flush().unwrap();
    let settle_now = |r: &port::Resolvers<Value>| match settle {
        1 => { r.resolve(num(1.0)); port::run(); flush().unwrap() }
        2 => { r.reject(port::Thrown::new(String::from("no"))); port::run(); flush().unwrap() }
        _ => {}
    };
    if before { settle_now(&resolvers) }
    dispose().unwrap();
    flush().unwrap();
    if !before { settle_now(&resolvers) }
    drop(resolvers);
    port::run();
    flush().unwrap();
}

#[test]
fn survey() {
    println!();
    let results = [
        per_run("component (signal, memo, effect), disposed", component),
        per_run("effect writes another signal, disposed", effect_writes_signal),
        per_run("cleanups capture their owner's state, disposed", cleanup_captures_own_state),
        per_run("mapArray rows replaced 3x, disposed", || list(3, true)),
        per_run("store + setter + effect, disposed, handles dropped", store_with_setter),
        per_run("root dropped without dispose", undisposed_root),
        per_run("async memo settling after dispose", || async_memo(true, 1, false)),
    ];
    let leaking = results.iter().filter(|r| **r > 0.5).count();
    println!("{leaking} of {} patterns leave objects behind", results.len());
}

/// the variants that narrowed the `mapArray` and async leaks down (kept as regression checks)
#[test]
fn variants() {
    println!();
    let results = [
        per_run("list: 0 rounds, plain rows", || list(0, false)),
        per_run("list: 3 rounds, plain rows", || list(3, false)),
        per_run("list: 0 rounds, row signals", || list(0, true)),
        per_run("async: never settles", || async_memo(false, 0, false)),
        per_run("async: resolved after dispose, no effect", || async_memo(false, 1, false)),
        per_run("async: rejected after dispose", || async_memo(true, 2, false)),
        per_run("async: resolved before dispose", || async_memo(true, 1, true)),
    ];
    assert!(results.iter().all(|r| *r == 0.0), "a fixed pattern leaks again: {results:?}");
}
