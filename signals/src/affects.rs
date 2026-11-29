//! Port of `src/affects.ts`: `affects()`, the declaration verb of the pending model (A24 (4); the #2893 audit
//! corollaries; rebuilt on L2: transaction-inert).
//!
//! A mark is a declared in-flight change: the marked node — and everything derived from it — reads pending
//! (`isPending` → true) from the declaration until the surrounding transaction lands (an ambient mark, declared
//! outside one, releases at the next seam; either, on a node whose own flight is still up then, at the seam after that
//! flight lands). The marked values stay readable: no reader suspends on a mark, a mark holds nothing and entangles
//! nothing — it is not a node of its transaction (`blocked` never sees it), and a reader of marked data joins nothing
//! through it. A mark is never a re-ask, so a declared reload's own `refresh()` cannot silence it; a real error
//! outranks it.
//!
//! Representation: the mark core (affects-marks.ts, [`marks`]) — a count on the marked node, coverage pull-derived at
//! probe time, readers repolled at registration and release. Here: each mark's scope (the transaction's `_marks`, or
//! the ambient list) and the store half.
//!
//! Installed on `GlobalQueue` when imported: a program that never declares a mark carries none of this. Here
//! [`install`] runs at the first `affects()` (the hooks only release marks `affects()` registered).
use crate::core::constants::{CONFIG_SLOT_NODE, STATUS_PENDING};
use crate::core::dev;
use crate::core::error::JsError;
use crate::core::scheduler::{flushTransaction, installMarkHooks, resolveTx, schedule, Tx, GlobalQueue__slotFlight};
use crate::core::types::N;
use crate::core::{Global, R};
use crate::signals::Refreshable;
use crate::affects_marks::{mark, repoll, unmark, Marked};
use crate::store::affects::{installStoreAffects, releaseMarkScope, storeMarks};
use crate::store::target::{asTarget, StoreTarget};
use crate::store::types::TARGET_KEY;
use port::{Array, Func, Obj, Object, PropertyKey, Thrown, Value};
use std::cell::Cell;
use std::rc::Rc;

/// affects-marks.ts: the mark core (`crate::affects_marks`), under the name this module and deferred.rs use.
pub use crate::affects_marks as marks;

// ---- the store half (store/affects.rs)

/// `target?.[$TARGET]` of a store proxy (a get through the proxy: it can throw)
fn storeTarget(store: &Value) -> R<Option<Obj<StoreTarget>>> {
    match Object::from_value(store) { Some(o) => Ok(asTarget(&o.get(&TARGET_KEY())?)), None => Ok(None) }
}

port::thread_local! {
    /// Marks declared outside a transaction: released at the next seam.
    static ambient: Array<Marked> = Array::new();
    static INSTALLED: Cell<bool> = const { Cell::new(false) };
}
fn ambientList() -> Array<Marked> { ambient.with(|a| a.clone()) }

/// Releases one scope's marks (a landed transaction's, the ambient list at the seam): a node whose last mark drops
/// re-derives its verdict readers.
fn release(nodes: &Array<Marked>) {
    let mut i = 0;
    while i < nodes.len() {
        let n = nodes.get(i).unwrap();
        // A store mark's carrier: its scope (and the marks the nodes born in its window inherited) goes with the
        // last mark.
        if unmark(&n) { releaseMarkScope(&n) }
        i += 1;
    }
    nodes.set_length(0);
}

/// One registration: a count on the node, listed with the scope — the flush's transaction, or the ambient list
/// (released at the seam).
fn register(node: &Marked) {
    mark(node);
    let t = flushTransaction.get();
    match t {
        None => ambientList().push(node.clone()),
        Some(t) => {
            let u = resolveTx(&t);
            let list = match u._marks.get() { Some(l) => l, None => { let l = Array::new(); u._marks.set(Some(l.clone())); l } };
            list.push(node.clone());
        }
    }
    repoll(node, None, None);
}

/// Declares that in-flight work will change the targeted data: the source — and everything derived from it — reads
/// as pending (`isPending` → `true`) from the declaration until the surrounding transaction settles — or, if the
/// source's own fetch is still in flight then (a declared reload's `refresh()`), until that fetch lands. A mark is a
/// promise of change, not an absence of value: the marked values stay readable, no reader suspends on one, and it
/// holds nothing. Typically called at the top of an `action` alongside optimistic writes. Outside any transaction
/// the mark is released at the end of the current flush.
///
/// `affects(accessor)`, `affects(store)`, `affects(store, key)` (`key`: `Some`).
///
/// ```text
/// const reload = action(function* () { affects(thing); refresh(thing); yield api.done(); });
/// ```
pub fn affects(target: &Refreshable, key: Option<Value>) -> R<()> {
    install();
    // (dev: `arguments.length > 2` — "extra keys are not a path": a Rust call has one optional key.)
    // A store (the store half, store/affects.ts): the slot's leaf, or the record's carrier and every live node under
    // it.
    let t = match target { Refreshable::Store(s) | Refreshable::Other(s) => storeTarget(s)?, _ => None };
    if let Some(t) = t {
        installStoreAffects();
        let key = key.as_ref().and_then(PropertyKey::from_value);
        let nodes = storeMarks(&t, key.as_ref())?;
        let mut i = 0;
        while i < nodes.len() {
            register(&nodes.get(i).unwrap());
            i += 1;
        }
        schedule();
        return Ok(());
    }
    let node: Option<Marked> = match target { Refreshable::Accessor(a) => Some(a.node.clone()), _ => None };
    let Some(node) = node else {
        if cfg!(feature = "dev") {
            return Err(invalid(concat!(
                "affects() expects a Solid source accessor or a store. Pass the store proxy (optionally ",
                "with a property key) or the original accessor, not a wrapper function or an already-read value."
            )));
        }
        return Ok(());
    };
    if cfg!(feature = "dev") && key.is_some() {
        return Err(invalid(concat!(
            "affects() keys are only valid on store targets. An accessor is a single slot — pass it ",
            "alone, or target the store record that owns the property."
        )));
    }
    register(&node);
    schedule();
    Ok(())
}

/// `never`: returns the error to throw
fn invalid(detail: &str) -> Thrown {
    let message = format!("[INVALID_AFFECTS_TARGET] {detail}");
    dev::emitDiagnostic("INVALID_AFFECTS_TARGET", "write", "error", &message);
    Thrown::new(JsError(message))
}

/// The module's load-time `installMarkHooks(..)`, run once.
pub fn install() {
    if INSTALLED.get() { return }
    INSTALLED.set(true);
    crate::affects_marks::install();
    installMarkHooks(
        Func::from_rc(Rc::new(|nodes: &Array<N>| {
            // A landing's mark on a node whose own flight is up (a declared reload's quiet re-ask the action did not
            // wait for) stays to the seam after that flight lands, as an ambient one does: the reload's window is the
            // flight's (#4349). The rest release with the transaction.
            let done: Array<Marked> = Array::new();
            let mut i = 0;
            while i < nodes.len() {
                let n = nodes.get(i).unwrap();
                if inFlight(&n) { ambientList().push(n) } else { done.push(n) }
                i += 1;
            }
            nodes.set_length(0);
            release(&done);
        }) as Rc<dyn Fn(&Array<N>)>),
        Func::from_rc(Rc::new(|parked: Option<&Tx>| {
            let amb = ambientList();
            if amb.len() == 0 { return }
            // The flush parked: the declaration's window is the frame's — the marks are its transaction's ("nothing
            // async below ⇒ no window").
            if let Some(parked) = parked {
                let list = match parked._marks.get() { Some(l) => l, None => { let l = Array::new(); parked._marks.set(Some(l.clone())); l } };
                let mut i = 0;
                while i < amb.len() {
                    list.push(amb.get(i).unwrap());
                    i += 1;
                }
                amb.set_length(0);
                return;
            }
            // Nothing parked, but a marked node's own flight is up (a declared reload's quiet re-ask — the node's, or
            // a store leaf's family derive): the window is the flight's; the mark stays to the seam after the
            // landing. The rest release: verdict-only, nothing to show.
            let mut kept = 0;
            let done: Array<Marked> = Array::new();
            let mut i = 0;
            while i < amb.len() {
                let n = amb.get(i).unwrap();
                if inFlight(&n) { amb.set(kept, n); kept += 1 } else { done.push(n) }
                i += 1;
            }
            amb.set_length(kept);
            if done.len() != 0 { release(&done) }
        }) as Rc<dyn Fn(Option<&Tx>)>),
    );
}

fn inFlight(n: &Marked) -> bool {
    (n._statusFlags.get() & STATUS_PENDING) != 0
        || ((n._config.get() & CONFIG_SLOT_NODE) != 0 && GlobalQueue__slotFlight.get().is_some_and(|f| f(n)))
}
