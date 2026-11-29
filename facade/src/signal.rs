//! The typed layer's first piece: [`Signal<T>`], a `Copy` handle to a lazuli-signals signal.
//!
//! A handle is an id into this thread's table of signals, not a reference-counted pointer, so closures capture it
//! by copy (`move |_| count.update(..)` leaves `count` usable) and a closure holding it forms no reference cycle (the
//! native collector needs none to free it). The slot is freed when the owner the signal was created under is
//! disposed; reading a freed signal panics ("disposed"), as reading a disposed signal is a bug.
use lazuli_signals::core::types::{disposable, WriteArg};
use lazuli_signals::signals::{createSignal, onCleanup, Setter, SourceAccessor};
use port::{Func, Value};
use std::cell::RefCell;
use std::marker::PhantomData;
use std::rc::Rc;

/// What a signal can hold: compared with `==` (an equal write notifies no one, as Solid's `===`). Plain app data:
/// natively the collector does not look into it, so a signal holding object handles that form a cycle is not freed
/// (signals and items are ids, not handles, so holding them is fine).
pub trait SignalValue: Clone + PartialEq + 'static {}
impl<T: Clone + PartialEq + 'static> SignalValue for T {}

struct Slot { gen: u32, entry: Option<(SourceAccessor, Setter)> }
port::thread_local! {
    static TABLE: RefCell<Vec<Slot>> = const { RefCell::new(Vec::new()) };
    static FREE: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
}

/// A signal of `T`: `get` reads it (tracked inside computations), `set`/`update` write it
pub struct Signal<T> { id: u32, gen: u32, _t: PhantomData<fn() -> T> }
impl<T> Clone for Signal<T> { fn clone(&self) -> Self { *self } }
impl<T> Copy for Signal<T> {}

/// (debug builds, `limonite_debug`) a signal's latest value, where rt.js's DevTools formatter finds it
/// (`globalThis.__lazuliSignals`: id → port's Value); `None`: the signal is gone
#[allow(unexpected_cfgs)]
#[cfg(all(limonite, limonite_debug))]
fn debug_value(id: u32, v: Option<&Value>) {
    #[allow(improper_ctypes)]
    unsafe extern "C" {
        #[link_name = "js:= ((globalThis.__lazuliSignals ??= new Map()).set($0, $1), undefined)"] fn put(id: u32, v: &Value);
        #[link_name = "js:= (globalThis.__lazuliSignals?.delete($0), undefined)"] fn forget(id: u32);
    }
    match v { Some(v) => unsafe { put(id, v) }, None => unsafe { forget(id) } }
}
#[allow(unexpected_cfgs)]
#[cfg(not(all(limonite, limonite_debug)))]
#[inline(always)]
fn debug_value(_id: u32, _v: Option<&Value>) {}

/// `createSignal(value)`, as a `Copy` handle
pub fn signal<T: SignalValue>(value: T) -> Signal<T> {
    let first = Value::untraced_eq(value);
    let (get, set) = createSignal(first.clone(), None);
    let (id, gen) = TABLE.with(|t| {
        let mut t = t.borrow_mut();
        match FREE.with(|f| f.borrow_mut().pop()) {
            Some(id) => { let s = &mut t[id as usize]; s.gen += 1; s.entry = Some((get, set)); (id, s.gen) }
            None => { t.push(Slot { gen: 0, entry: Some((get, set)) }); ((t.len() - 1) as u32, 0) }
        }
    });
    debug_value(id, Some(&first));
    // freed with its owner (outside any owner it lives as long as the thread)
    let _ = onCleanup(disposable(move || {
        TABLE.with(|t| { let mut t = t.borrow_mut(); let s = &mut t[id as usize]; if s.gen == gen { s.entry = None; FREE.with(|f| f.borrow_mut().push(id)); debug_value(id, None) } });
        Ok(())
    }));
    Signal { id, gen, _t: PhantomData }
}

impl<T: SignalValue> Signal<T> {
    fn entry(&self) -> (SourceAccessor, Setter) {
        TABLE.with(|t| {
            let t = t.borrow();
            let s = &t[self.id as usize];
            match (&s.entry, s.gen == self.gen) { (Some(e), true) => e.clone(), _ => panic!("lazuli: a signal read or written after its owner was disposed") }
        })
    }
    /// Whether its owner is still there (a signal written later, from a promise, checks this first)
    pub fn is_live(&self) -> bool { TABLE.with(|t| t.borrow().get(self.id as usize).is_some_and(|s| s.gen == self.gen && s.entry.is_some())) }
    /// The value; inside a computation, also a dependency. A plain signal is never pending, so this cannot fail.
    pub fn get(&self) -> T { self.entry().0.get().expect("lazuli: reading a signal threw").get::<T>() }
    /// Writes `value` (seen after the next flush, as in Solid 2)
    pub fn set(&self, value: T) {
        let v = Value::untraced_eq(value);
        debug_value(self.id, Some(&v));
        (self.entry().1)(WriteArg::Value(v)).expect("lazuli: writing a signal threw");
    }
    /// Changes the value in place, from the latest written value: two updates in one handler both count
    pub fn update(&self, f: impl FnOnce(&mut T) + 'static) {
        let f = RefCell::new(Some(f));
        let id = self.id;
        let upd = Func::from_rc(Rc::new(move |v: Value| {
            let mut t = v.get::<T>();
            if let Some(f) = f.borrow_mut().take() { f(&mut t) }
            let v = Value::untraced_eq(t);
            debug_value(id, Some(&v));
            Ok(v)
        }) as Rc<dyn Fn(Value) -> lazuli_signals::core::R<Value>>);
        (self.entry().1)(WriteArg::Update(upd)).expect("lazuli: writing a signal threw");
    }
}
