//! Port of `src/affects-marks.ts`: the mark core. A declared not-final state on a node that reads pending
//! (`isPending` → true) on the node and everything derived from it, without holding anything or entangling a reader.
//! Two declarers share it: `affects()` (affects.rs — a mark scoped to a transaction, with a store half) and
//! `createDeferred` (deferred.rs — a mark whose lifetime is the node's own flight).
//!
//! Representation: a count on the marked node (`_x._marks`). Coverage of the derivations is pull-derived at probe
//! time — `isPending`'s read walks the probed node's dependencies for a marked one (verdict.rs → `_marked`) — so
//! nothing is stored downstream and a mid-window recompute strands nothing. The push half is the verdict readers'
//! re-derivation when a node's marks start and end (`repoll`): the only notification a mark makes.
//!
//! The module's load-time `GlobalQueue._marked = ..; GlobalQueue._mark = mark;` is [`install`].
#![allow(non_snake_case, dead_code, unused_variables)]
use crate::core::constants::{CONFIG_AUTHORITATIVE, CONFIG_SLOT_NODE, CONFIG_VERDICT, REACTIVE_RECOMPUTING_DEPS, STATUS_ERROR};
use crate::core::core::ext;
use crate::core::heap::enqueueSub;
use crate::core::scheduler::{GlobalQueue__mark, GlobalQueue__marked};
use crate::core::types::{L, N};
use crate::core::Global;
use crate::store::store::hostOf;
use port::{Func, Set};
use std::cell::Cell;
use std::rc::Rc;

/// `Marked = Signal<any> | Computed<any>`
pub type Marked = N;

port::thread_local! {
    /// Live marks, every declarer — the gate on the probe's walk.
    static active: Cell<u32> = const { Cell::new(0) };
}

/// The verdict readers downstream of `node` — through derivations, stopping at effects — re-derive: the mark's one
/// notification. Truth readers too, but not through a derived store, whose leaves re-derive at its derive's write.
/// (`seen = new Set()` and `readers = CONFIG_VERDICT | CONFIG_AUTHORITATIVE` when `None`.)
pub fn repoll(node: &Marked, seen: Option<&Set<N>>, readers: Option<u32>) {
    let own;
    let seen = match seen { Some(s) => s, None => { own = Set::new(); &own } };
    let readers = readers.unwrap_or(CONFIG_VERDICT | CONFIG_AUTHORITATIVE);
    let mut s = node._subs.get();
    while let Some(l) = s {
        let sub = l._sub.clone();
        s = l._nextSub.get();
        if seen.has(&sub) { continue }
        seen.add(sub.clone());
        if sub._config.get() & readers != 0 { enqueueSub(&sub) }
        if sub._type.get() == 0 { repoll(&sub, Some(seen), Some(readers)) }
        // A derived store's derive: its leaves' readers derive from it too (store/projection.rs; a live target's
        // property, has and keys nodes).
        if let Some(fam) = sub._fam.get() {
            fam.live.for_each(|t| {
                for o in [t.n.get(), t.h.get()].into_iter().flatten() { o.for_each(|_, n| repoll(&n, Some(seen), Some(CONFIG_VERDICT))) }
                for n in [t.k.get(), t.dk.get()].into_iter().flatten() { repoll(&n, Some(seen), Some(CONFIG_VERDICT)) }
            });
        }
    }
}

/// A node is covered by a live mark iff it carries one, or derives — through its current dependencies — from one
/// that does (a store slot through its family's derive; never through an errored node, D-23).
fn marked(el: &Marked, seen: &Set<Marked>) -> bool {
    if el._x.get().is_some_and(|x| x._marks.get() != 0) { return true }
    let c = el;
    if c._statusFlags.get() & STATUS_ERROR != 0 || seen.has(el) { return false }
    seen.add(el.clone());
    if c._config.get() & CONFIG_SLOT_NODE != 0 {
        let derive = hostOf(c).and_then(|t| t._fam.get()).and_then(|f| f.node.get());
        return derive.is_some_and(|d| marked(&d, seen));
    }
    // `undefined` (not recomputing: the whole list) is `None`; `null` (no validated prefix yet) is `Some(None)`
    let tail: Option<Option<L>> = if c._flags.get() & REACTIVE_RECOMPUTING_DEPS != 0 { Some(c._depsTail.get()) } else { None };
    if !matches!(tail, Some(None)) {
        let mut d = c._deps.get();
        while let Some(link) = d {
            if marked(&link._dep, seen) { return true }
            if matches!(&tail, Some(Some(t)) if t.same(&link)) { break }
            d = link._nextDep.get();
        }
    }
    false
}

/// One mark on `node`. The declarer repolls once its bookkeeping is done.
pub fn mark(node: &Marked) {
    let x = ext(node);
    x._marks.set(x._marks.get() + 1);
    active.set(active.get() + 1);
}

/// Drops one mark from `node`: true when it was the last — the node's verdict readers have re-derived.
pub fn unmark(node: &Marked) -> bool {
    active.set(active.get() - 1);
    let x = node._x.get().unwrap();
    x._marks.set(x._marks.get() - 1);
    if x._marks.get() != 0 { return false }
    repoll(node, None, None);
    true
}

/// The module's load (imported by affects.ts, deferred.ts and store/projection.ts: each one's install runs it):
/// `GlobalQueue._marked = el => active !== 0 && marked(el, new Set())`,
/// `GlobalQueue._mark = mark`.
pub fn install() {
    port::thread_local! { static INSTALLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
    if INSTALLED.get() { return }
    INSTALLED.set(true);
    GlobalQueue__marked.set(Some(Func::from_rc(Rc::new(|el: &N| active.get() != 0 && marked(el, &Set::new())) as Rc<dyn Fn(&N) -> bool>)));
    GlobalQueue__mark.set(Some(Func::from_rc(Rc::new(mark) as Rc<dyn Fn(&N)>)));
}
