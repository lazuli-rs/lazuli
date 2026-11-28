//! Natively, a store is freed by the cycle collector once nothing reaches it: its targets, proxies, slot nodes and
//! their comparators form cycles (a slot node's `_host` and `_equals` hold its target; the target holds its nodes;
//! an effect's bound runner holds the effect). On the web JS's collector frees it, unobservably, so this runs
//! natively only.
#![cfg(not(limonite))]
use lazuli_signals::core::effect::{effect, EffectOptions};
use lazuli_signals::core::owner::createRoot;
use lazuli_signals::core::scheduler::flush;
use lazuli_signals::store::store::createStore;
use lazuli_signals::store::types::DraftFn;
use port::{collect, Func, Object, PropertyKey, Thrown, Trace, Value};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

fn k(s: &str) -> PropertyKey { PropertyKey::str(s) }
fn num(n: f64) -> Value { Value::with_eq(n) }
fn obj(v: &Value) -> Object { Object::from_value(v).expect("an object") }

/// counts drops: a value the store's data holds
#[derive(Clone)]
struct Probe(Rc<Cell<u32>>);
impl Drop for Probe { fn drop(&mut self) { self.0.set(self.0.get() + 1) } }
impl Trace for Probe { fn is_type_tracked() -> bool { false } }

/// `effect(() => s.nested.x + s.a, v => seen.push(v))`. Its compute function declares the store it reads
/// (`Func::traced`): a closure capturing the store with `Func::from_rc` is invisible to the collector, and a cycle
/// through it (store → slot node → effect → closure → store) is never freed while the effect subscribes.
fn watch(s: &Object, seen: &Rc<RefCell<Vec<f64>>>) -> Result<(), Thrown> {
    let l = seen.clone();
    effect(
        Func::traced(s.clone(), |s: &Object, _: Option<Value>| Ok(Value::with_eq(obj(&s.get(&k("nested"))?).get(&k("x"))?.to_number() + s.get(&k("a"))?.to_number()))),
        Func::from_rc(Rc::new(move |v: Value, _: Value| { l.borrow_mut().push(v.to_number()); Ok(None) })),
        None,
        Some(EffectOptions { user: true, ..Default::default() }),
    )
}

/// `createStore({ a: 1, nested: { x: 1, probe } })` read by an effect in a root, then `nested.x` written (the effect
/// reruns): the root's dispose, and the store's and its source's handles
fn store_in_a_root(drops: &Rc<Cell<u32>>) -> (Rc<dyn Fn() -> Result<(), Thrown>>, Vec<Box<dyn std::any::Any>>) {
    let init = Object::new();
    init.set(&k("a"), num(1.0)).unwrap();
    let nested = Object::new();
    nested.set(&k("x"), num(1.0)).unwrap();
    // one probe value, shared by the source object and the clone the write below makes of it
    nested.set(&k("probe"), Value::new(Probe(drops.clone()))).unwrap();
    init.set(&k("nested"), nested.to_value()).unwrap();
    let (s, set) = createStore(&init, None).unwrap();
    let seen = Rc::new(RefCell::new(vec![]));
    let (s1, seen1) = (s.clone(), seen.clone());
    let dispose = createRoot(move |dispose| { watch(&s1, &seen1)?; Ok(dispose) }, None, false).unwrap();
    flush().unwrap();
    let d: DraftFn = Func::from_rc(Rc::new(|d: Object| { obj(&d.get(&k("nested"))?).set(&k("x"), num(5.0))?; Ok(Value::undefined()) }));
    set(d).unwrap();
    flush().unwrap();
    assert_eq!(*seen.borrow(), [2.0, 6.0]);
    (dispose, vec![Box::new(s), Box::new(set), Box::new(init), Box::new(nested)])
}

#[test]
fn store_is_freed_after_its_root_is_disposed() {
    let drops = Rc::new(Cell::new(0));
    let (dispose, handles) = store_in_a_root(&drops);
    collect();
    assert_eq!(drops.get(), 0, "the store is reachable: nothing is freed");
    dispose().unwrap();
    flush().unwrap();
    drop(dispose);
    collect();
    assert_eq!(drops.get(), 0, "the caller still holds the store and its source: nothing is freed");
    drop(handles);
    let freed = collect();
    assert!(freed > 0);
    assert_eq!(drops.get(), 1, "the store, its nodes and the source object are freed (freed {freed})");
}

// A root dropped without being disposed (unreachable, as in JS when nothing references it): its effect still
// subscribes, so its slot nodes stay in their targets' dictionaries, each holding its target by `_host` and `_equals`.
#[test]
fn store_is_freed_with_an_undisposed_root() {
    let drops = Rc::new(Cell::new(0));
    let (dispose, handles) = store_in_a_root(&drops);
    drop(dispose);
    collect();
    assert_eq!(drops.get(), 0, "the caller still holds the store and its source: nothing is freed");
    drop(handles);
    let freed = collect();
    assert_eq!(drops.get(), 1, "the store, its nodes, the root and its effect are freed (freed {freed})");
}
