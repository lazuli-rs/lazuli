//! Port of `src/core/graph.ts`: dependency links (after alien-signals), dormancy of unobserved computations.
use super::constants::*;
use super::heap::deleteFromHeap;
use super::owner::{disposeChildren, runCleanup};
use super::scheduler::{bumpNotifyEpoch, dirtyQueue};
use super::types::{Link, L, N};
use super::Global;
use port::{Array, Func, Obj, Set, Slot};
use std::cell::Cell;

port::thread_local! {
    pub static slotUnobservedHook: Slot<Option<Func<dyn Fn(&N)>>> = const { Slot::new(None) };
    /// Last-one-out releases held back while a pass tears down the frame of an earlier pass that never committed
    /// (#4142); `recompute` collects them around that teardown and releases what is still unobserved when the pass ends.
    pub static deferredReleases: Slot<Option<Array<N>>> = const { Slot::new(None) };
    /// Deferred dormancy for never-observed auto-dispose computeds (#3078): reads queue the node here and the
    /// scheduler sweeps at the top of the next flush.
    pub static dormantNodes: Set<N> = Set::new();
}
pub fn setSlotUnobserved(f: Func<dyn Fn(&N)>) { slotUnobservedHook.set(Some(f)) }
pub fn deferReleases(list: Option<Array<N>>) -> Option<Array<N>> { deferredReleases.set(list.clone()); list }

// https://github.com/stackblitz/alien-signals/blob/v2.0.3/src/system.ts#L100
pub fn unlinkSubs(link: &L) -> Option<L> {
    let dep = &link._dep;
    let nextDep = link._nextDep.get();
    let nextSub = link._nextSub.get();
    let prevSub = link._prevSub.get();
    match &nextSub { Some(n) => n._prevSub.set(prevSub.clone()), None => dep._subsTail.set(prevSub.clone()) }
    match &prevSub {
        Some(p) => p._nextSub.set(nextSub),
        None => {
            dep._subs.set(nextSub.clone());
            if nextSub.is_none() {
                // Store slot nodes dispatch to the ONE shared hook. A user hook that throws is collected like a
                // cleanup (owner.ts): the unlink and the teardown around it carry on.
                if dep._config.get() & CONFIG_SLOT_NODE != 0 { if let Some(h) = slotUnobservedHook.get() { h(dep) } }
                else if let Some(u) = dep._x.get().and_then(|x| x._unobserved.get()) { runCleanup(&u) }
                // No more subscribers; only tear down if CONFIG_AUTO_DISPOSE is set. A pending node is exempt: its
                // in-flight async work is an observer. During a pass's teardown of its unfinished frame, the release
                // waits for the pass to end (`deferredReleases`, #4142).
                if dep.is_computed()
                    && dep._config.get() & CONFIG_AUTO_DISPOSE != 0
                    && dep._flags.get() & REACTIVE_ZOMBIE == 0
                    && dep._statusFlags.get() & STATUS_PENDING == 0
                {
                    match deferredReleases.get() { Some(d) => d.push(dep.clone()), None => unobserved(dep) }
                }
            }
        }
    }
    nextDep
}

pub fn trimStaleDeps(el: &N) {
    let depsTail = el._depsTail.get();
    let mut toRemove = match &depsTail { Some(t) => t._nextDep.get(), None => el._deps.get() };
    if toRemove.is_some() {
        while let Some(l) = toRemove { toRemove = unlinkSubs(&l) }
        match &depsTail { Some(t) => t._nextDep.set(None), None => el._deps.set(None) }
    }
}

/// Shared by unobserved() and the disposeChildren child loop. With `_depsTail` cleared, `trimStaleDeps` unlinks
/// the whole list and nulls `_deps`.
pub fn clearDeps(el: &N) {
    if el._deps.with(|d| d.is_some()) {
        el._depsTail.set(None);
        trimStaleDeps(el);
    }
}

pub fn unobserved(el: &N) {
    deleteFromHeap(el, &dirtyQueue());
    clearDeps(el);
    disposeChildren(el, true, false);
}

pub fn sweepDormant() {
    let d = dormantNodes.with(|d| d.clone());
    if d.size() == 0 { return }
    d.for_each(|el| {
        // Re-validate at sweep time: the node may have gained a subscriber, gone pending, lost its AUTO_DISPOSE bit
        // (#3024), or already been torn down.
        if el._subs.with(|s| s.is_none())
            && el._config.get() & CONFIG_AUTO_DISPOSE != 0
            && el._statusFlags.get() & STATUS_PENDING == 0
            && el._flags.get() & (REACTIVE_DISPOSED | REACTIVE_ZOMBIE) == 0
        {
            unobserved(&el);
        }
    });
    d.clear();
}

// https://github.com/stackblitz/alien-signals/blob/v2.0.3/src/system.ts#L52
/// Truthy when it reuses the link `sub`'s last pass made: a re-read.
pub fn link(dep: &N, sub: &N) -> Option<L> {
    let prevDep = sub._depsTail.get();
    if prevDep.as_ref().is_some_and(|p| p._dep.same(dep)) { return None }

    let mut nextDep: Option<L> = None;
    let isRecomputing = sub._flags.get() & REACTIVE_RECOMPUTING_DEPS != 0;
    if isRecomputing {
        nextDep = match &prevDep { Some(p) => p._nextDep.get(), None => sub._deps.get() };
        if let Some(n) = &nextDep { if n._dep.same(dep) {
            n._gen.set(sub._depGen.get());
            sub._depsTail.set(Some(n.clone()));
            return Some(n.clone());
        } }
    }

    // A link stamped with the current pass generation was created or reused in-order during this recompute, i.e.
    // it already sits in the validated [deps.._depsTail] prefix.
    let prevSub = dep._subsTail.get();
    if let Some(p) = &prevSub { if p._sub.same(sub) && (!isRecomputing || p._gen.get() == sub._depGen.get()) { return None } }

    let newLink = Obj::new(Link {
        _dep: dep.clone(),
        _sub: sub.clone(),
        _nextDep: Slot::new(nextDep),
        _prevSub: Slot::new(prevSub.clone()),
        _nextSub: Slot::new(None),
        _gen: Cell::new(sub._depGen.get()),
    });
    sub._depsTail.set(Some(newLink.clone()));
    dep._subsTail.set(Some(newLink.clone()));
    match &prevDep { Some(p) => p._nextDep.set(Some(newLink.clone())), None => sub._deps.set(Some(newLink.clone())) }
    match &prevSub { Some(p) => p._nextSub.set(Some(newLink.clone())), None => dep._subs.set(Some(newLink.clone())) }

    // New subscriber edge: staged-rewrite skips (§12d) must not miss it.
    bumpNotifyEpoch();
    None
}
