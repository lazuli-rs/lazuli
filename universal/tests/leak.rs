//! Leak check (natively), in the style of lazuli-signals' `tests/leak_survey.rs`: a render of the tree host's app
//! (component, text inserts, a reconciled list, a spread), updated, reordered, disposed, everything dropped, then
//! `collect()`: what stays alive per repetition. Also `spread` with a reactive source and a ref, and a static
//! `insert`. On the web JS's collector frees all of it, so this runs natively only.
//!
//! `cargo test --test leak -- --nocapture --test-threads=1` prints the table.
#![cfg(not(limonite))]
#![allow(non_snake_case)]
mod host;
use host::*;
use lazuli_signals::core::owner::createRoot;
use lazuli_signals::core::scheduler::flush;
use lazuli_signals::signals::createSignal;
use lazuli_universal::{createComponent, createRenderer, Renderer};
use port::{collect, Func, Object, PropertyKey, Value};
use std::rc::Rc;

const N: usize = 100;

fn live() -> usize { collect(); gcmodule::count_thread_tracked() }

/// objects still alive per repetition of `once`, after a warm-up run (lazily made globals)
fn per_run(name: &str, once: impl Fn()) -> f64 {
    once();
    let before = live();
    for _ in 0..N { once() }
    let per = (live() as f64 - before as f64) / N as f64;
    println!("{name:<58} {per:>7.2} objects/run");
    per
}
fn li(r: &Renderer, i: usize) -> Value {
    let li = r.createElement("li", None).unwrap();
    r.insertNode(&li, &r.createTextNode(&i.to_string()).unwrap(), &Value::undefined()).unwrap();
    li
}

/// render, update through a signal, reorder the list, dispose
fn render_update_dispose() {
    let r = createRenderer(tree_options());
    let lis: Vec<Value> = (0..4).map(|i| li(&r, i)).collect();
    let (count, setCount) = createSignal(Value::with_eq(0.0), None);
    let (list, setList) = createSignal(items(&lis), None);
    let App = app(&r, count.to_fn(), list.to_fn());
    let props = Object::new();
    props.set(&PropertyKey::str("class"), Value::with_eq(String::from("app"))).unwrap();
    let root = make("root", "");
    let pv = props.to_value();
    let dispose = r.render(&Func::from_rc(Rc::new(move || createComponent(&App, pv.clone()))), &root).unwrap();
    write(&setCount, Value::with_eq(1.0));
    write(&setList, items(&[lis[3].clone(), lis[1].clone(), lis[2].clone(), lis[0].clone()]));
    write(&setList, items(&[lis[2].clone(), lis[0].clone()]));
    assert_eq!(html(&root), "<div class=\"app\"><span>1</span><p>n=1</p><ul><li>2</li><li>0</li></ul></div>");
    dispose().unwrap();
    flush().unwrap();
}

/// a spread of a reactive source (an accessor) with a ref, inside a root that is then disposed
fn spread_with_ref() {
    let r = createRenderer(tree_options());
    let el = r.createElement("div", None).unwrap();
    let make_props = |title: &str| {
        let o = Object::new();
        o.set(&PropertyKey::str("title"), Value::with_eq(title.to_string())).unwrap();
        o.set(&PropertyKey::str("ref"), Value::function(Func::from_rc(Rc::new(|_: &Value, _: &[Value]| Ok(Value::undefined()))))).unwrap();
        o.set(&PropertyKey::str("children"), Value::with_eq(String::from("kid"))).unwrap();
        o.to_value()
    };
    let (props, setProps) = createSignal(make_props("a"), None);
    let r2 = r.clone();
    let el2 = el.clone();
    let dispose = createRoot(move |dispose| {
        r2.spread(&el2, Value::new(props.to_fn()), false, None)?;
        Ok(dispose)
    }, None, false).unwrap();
    flush().unwrap();
    write(&setProps, make_props("b"));
    assert_eq!(html(&{ let w = make("w", ""); r.insertNode(&w, &el, &Value::undefined()).unwrap(); w }), "<div title=\"b\">kid</div>");
    dispose().unwrap();
    flush().unwrap();
}

/// a static insert (no effect) and a render of a static node, disposed
fn static_insert() {
    let r = createRenderer(tree_options());
    let parent = make("div", "");
    r.insert(&parent, items(&[li(&r, 1), Value::with_eq(String::from("x"))]), Value::undefined(), Value::undefined(), None).unwrap();
    let root = make("root", "");
    let n = li(&r, 2);
    let dispose = r.render(&Func::from_rc(Rc::new(move || Ok(n.clone()))), &root).unwrap();
    dispose().unwrap();
    flush().unwrap();
}

#[test]
fn no_leaks() {
    println!();
    let results = [
        per_run("render, update, reorder, dispose", render_update_dispose),
        per_run("spread of a reactive source with a ref, disposed", spread_with_ref),
        per_run("static insert; render of a static node, disposed", static_insert),
    ];
    assert!(results.iter().all(|r| *r == 0.0), "the renderer leaks: {results:?}");
}
