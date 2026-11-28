//! Port of `src/core/heap.ts`: the height-ordered heap of computations waiting to run.
use super::constants::*;
use super::scheduler::dirtyQueue;
use super::types::{Heap, N};
use super::R;

/// Schedule one subscriber to re-run on the next flush: inserted into the dirty heap with the `_min` cursor pulled
/// down. Tracked effects ride the heap too (GlobalQueue._update, #3291).
pub fn enqueueSub(node: &N) {
    let dq = dirtyQueue();
    if dq._min.get() > node._height.get() { dq._min.set(node._height.get()) }
    insertIntoHeap(node, &dq);
}

pub fn increaseHeapSize(n: usize, heap: &Heap) {
    if n > heap._heap.len() { heap._heap.set_length(n) }
}

fn actualInsertIntoHeap(n: &N, heap: &Heap) {
    // `((n._parent as Root)?._root ? _parentComputed?._height : (n._parent as Computed)?._height) ?? -1`: a plain
    // owner has no `_height`
    let parentHeight = match n._parent.get() {
        Some(p) if p._root.get() => p._parentComputed.get().filter(|c| c.is_computed()).map(|c| c._height.get()),
        Some(p) if p.is_computed() => Some(p._height.get()),
        _ => None,
    }.unwrap_or(-1);
    if parentHeight >= n._height.get() { n._height.set(parentHeight + 1) }
    let height = n._height.get();
    match heap._heap.get(height as usize) {
        None => heap._heap.set(height as usize, n.clone()),
        Some(heapAtHeight) => {
            let tail = heapAtHeight._prevHeap.get().unwrap();
            tail._nextHeap.set(Some(n.clone()));
            n._prevHeap.set(Some(tail));
            heapAtHeight._prevHeap.set(Some(n.clone()));
        }
    }
    if height > heap._max.get() { heap._max.set(height) }
}

pub fn insertIntoHeap(n: &N, heap: &Heap) {
    let flags = n._flags.get();
    // RECOMPUTING refusals are not always losses: a genuinely missed wake is latched link-side in insertSubs as
    // REACTIVE_MISSED_WAKE for recompute's tail (#3037).
    if flags & (REACTIVE_IN_HEAP | REACTIVE_RECOMPUTING_DEPS) != 0 { return }
    if flags & REACTIVE_CHECK != 0 {
        n._flags.set((flags & !(REACTIVE_CHECK | REACTIVE_DIRTY)) | REACTIVE_DIRTY | REACTIVE_IN_HEAP);
    } else {
        n._flags.set(flags | REACTIVE_IN_HEAP);
        // An unmarked node entering an already-marked heap is marked on the spot, keeping the markHeap memo valid
        // (#2922, #3350).
        if heap._marked.get() { markNode(n, REACTIVE_DIRTY) }
    }
    if flags & REACTIVE_IN_HEAP_HEIGHT == 0 { actualInsertIntoHeap(n, heap) }
}

pub fn insertIntoHeapHeight(n: &N, heap: &Heap) {
    let flags = n._flags.get();
    if flags & (REACTIVE_IN_HEAP | REACTIVE_RECOMPUTING_DEPS | REACTIVE_IN_HEAP_HEIGHT) != 0 { return }
    n._flags.set(flags | REACTIVE_IN_HEAP_HEIGHT);
    actualInsertIntoHeap(n, heap);
}

pub fn deleteFromHeap(n: &N, heap: &Heap) {
    let flags = n._flags.get();
    if flags & (REACTIVE_IN_HEAP | REACTIVE_IN_HEAP_HEIGHT) == 0 { return }
    n._flags.set(flags & !(REACTIVE_IN_HEAP | REACTIVE_IN_HEAP_HEIGHT));
    let height = n._height.get() as usize;
    if n._prevHeap.get().is_some_and(|p| p.same(n)) { heap._heap.clear_at(height) }
    else {
        let next = n._nextHeap.get();
        let dhh = heap._heap.get(height).unwrap();
        let end = next.clone().unwrap_or_else(|| dhh.clone());
        let prev = n._prevHeap.get().unwrap();
        if n.same(&dhh) { match &next { Some(x) => heap._heap.set(height, x.clone()), None => heap._heap.clear_at(height) } }
        else { prev._nextHeap.set(next) }
        end._prevHeap.set(Some(prev));
    }
    n._prevHeap.set(Some(n.clone()));
    n._nextHeap.set(None);
}

pub fn markHeap(heap: &Heap) {
    if heap._marked.get() { return }
    heap._marked.set(true);
    let mut i = 0;
    while i <= heap._max.get() {
        let mut el = heap._heap.get(i as usize);
        while let Some(e) = el {
            if e._flags.get() & REACTIVE_IN_HEAP != 0 { markNode(&e, REACTIVE_DIRTY) }
            el = e._nextHeap.get();
        }
        i += 1;
    }
}

pub fn markNode(el: &N, newState: u32) {
    let flags = el._flags.get();
    if (flags & (REACTIVE_CHECK | REACTIVE_DIRTY)) >= newState { return }
    el._flags.set((flags & !(REACTIVE_CHECK | REACTIVE_DIRTY)) | newState);
    let mut link = el._subs.get();
    while let Some(l) = link {
        markNode(&l._sub, REACTIVE_CHECK);
        link = l._nextSub.get();
    }
}

pub fn runHeap(heap: &Heap, recompute: &dyn Fn(&N) -> R<()>) -> R<()> {
    heap._marked.set(false);
    heap._min.set(0);
    while heap._min.get() <= heap._max.get() {
        let mut el = heap._heap.get(heap._min.get() as usize);
        while let Some(e) = el {
            if e._flags.get() & REACTIVE_IN_HEAP != 0 { recompute(&e)? } else { adjustHeight(&e, heap) }
            el = heap._heap.get(heap._min.get() as usize);
        }
        heap._min.set(heap._min.get() + 1);
    }
    heap._max.set(0);
    Ok(())
}

fn adjustHeight(el: &N, heap: &Heap) {
    deleteFromHeap(el, heap);
    let mut newHeight = el._height.get();
    let mut d = el._deps.get();
    while let Some(l) = d {
        let dep = &l._dep;
        if dep.is_computed() && dep._height.get() >= newHeight { newHeight = dep._height.get() + 1 }
        d = l._nextDep.get();
    }
    if el._height.get() != newHeight {
        el._height.set(newHeight);
        liftOwned(el, newHeight);
        // (Not an owner reading it: it sits below its child by construction, REACTIVE_OWNER_READS.)
        let mut s = el._subs.get();
        while let Some(l) = s {
            if !el._parent.get().is_some_and(|p| p.same(&l._sub)) { insertIntoHeapHeight(&l._sub, heap) }
            s = l._nextSub.get();
        }
    }
}

/// A raised node's owned computations (through roots) move above it (#4848).
pub fn liftOwned(o: &N, h: i32) {
    let mut c = o._firstChild.get();
    while let Some(ch) = c {
        if ch._root.get() { liftOwned(&ch, h) }
        else if ch._height.get() <= h {
            // A child waiting in the heap moves with it: left at its seat it runs before the owner whose run
            // disposes it.
            let f = ch._flags.get() & (REACTIVE_IN_HEAP | REACTIVE_IN_HEAP_HEIGHT);
            let dq = dirtyQueue();
            deleteFromHeap(&ch, &dq);
            ch._height.set(h + 1);
            if f != 0 { if f & REACTIVE_IN_HEAP != 0 { insertIntoHeap(&ch, &dq) } else { insertIntoHeapHeight(&ch, &dq) } }
            liftOwned(&ch, h + 1);
        }
        c = ch._nextSibling.get();
    }
}
