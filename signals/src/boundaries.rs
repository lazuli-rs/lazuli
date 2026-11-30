//! Port of `src/boundaries.ts`: the display consumers between a frame reader and the root, `createLoadingBoundary`
//! (`<Loading>`) and `createErrorBoundary` (`<Errored>`). Also `flatten` (`src/flatten.ts`, carved out of this file
//! upstream; there is no `flatten.rs`).
//!
//! A boundary is an owner whose context names it (`BOUNDARY`), so every node created under it finds it in O(1) and
//! the enclosing boundaries through `_parent`; a `tree` (the content, flattened) and an `output` that shows the tree
//! or the fallback. The output is a frame reader (CONFIG_REDERIVE): status reaching it from its content re-derives it
//! instead of marking it, and its pass decides.
//!
//! Status: `GlobalQueue.notify` asks `catchStatus` before the root. The nearest collecting boundary of that status
//! records the reader and shows its fallback, and the root never hears of it: a fallback-caught flight holds nothing
//! (F-3, F-5). A loading boundary showing content forwards. The hold asks `hiddenBy`: a reader behind any fallback is
//! not on screen and holds nothing (F-3). Reveal: the seam (`boundarySeam`) drops readers that settled, died, or
//! landed and committed; a fallback with none left re-derives its output. A held reader is not settled: the content
//! reveals at the commit (#3540). `on` (loading only): a pass of it after the mount arms the boundary for the flush;
//! anything pending under it is collected and the fallback shows with the change's frame (D-17).
#![allow(dead_code)]
use crate::core::constants::*;
use crate::core::context::{ContextRecord, ContextSymbol};
use crate::core::core::{computed, read, recompute, runWithOwner, setSignal, signal, untrack};
use crate::core::dev;
use crate::core::error::{unwrapStatusError, NotReadyError, StatusError};
use crate::core::error_hooks::reportClientError;
use crate::core::graph::link;
use crate::core::heap::enqueueSub;
use crate::core::owner::{cleanup, createOwner, dispose, getOwner};
use crate::core::r#async::isThenable;
use crate::core::scheduler::{
    clock, flushTransaction, globalQueue, haltReactivity, haltReactivityAt, heldUnder, installBoundaryHooks, joinFuture,
    laneStageHook, passLane, schedule, setPassLane, swapHook, txOf, unhold, GlobalQueue__verdictLane, LaneErrored,
    QueueCallback, Tx,
};
use crate::core::types::{disposable, ComputeFn, Disposable, NodeOptions, WriteArg, N};
use crate::core::{unported, Global, R};
use crate::signals::{accessor, Accessor, SourceAccessor};
use crate::reveal::RevealController;
use port::{Array, Func, Map, Obj, Set, Slot, Thrown, Trace, Value};
use std::cell::Cell;
use std::rc::Rc;

/// a boundary (`Boundary` objects are shared by reference)
pub type B = Obj<Boundary>;
/// `_show: (b: Boundary) => unknown`
pub type ShowFn = Func<dyn Fn(&B) -> R<Value>>;
/// `object`: a reveal controller (reveal.rs) a Loading boundary is a slot of
pub type Controller = Obj<RevealController>;

pub struct Boundary {
    /// STATUS_PENDING (loading) or STATUS_ERROR.
    pub _type: u32,
    pub _parent: Option<B>,
    pub _owner: N,
    /// `null!` until `createBoundary` sets it
    pub _tree: Slot<Option<N>>,
    /// Null during the output's first pass (its post-check decides then).
    pub _output: Slot<Option<N>>,
    /// Frame readers under it carrying its status: caught, or (loading, showing content) forwarded — the `on` re-arm
    /// collects those. Each maps to what it waits on: itself, or (error) the source that threw.
    pub _readers: Map<N, N>,
    /// Loading: has shown content. Fresh again after an `on` re-arm found something pending.
    pub _initialized: Cell<bool>,
    /// Loading: `on` changed this flush — collecting until the seam.
    pub _armed: Cell<bool>,
    /// The lane the arming pass was work of (a display-ahead read in `on`): the swap it causes is that lane's.
    pub _armLane: Slot<Option<Tx>>,
    /// Next swap's lane. An error caught ahead carries the reader's lane; recovery of that fallback stays in its
    /// output's lane until it ends.
    pub _lane: Slot<Option<Tx>>,
    /// DEV: the arm was display-ahead (a lane) — no LOADING_ON_OUTSIDE_HOLD report.
    pub _ahead: Cell<bool>,
    /// The output's last pass chose the fallback: readers under it are off screen (`hiddenBy`).
    pub _fallback: Cell<bool>,
    /// User effects whose run came due behind the fallback: re-queued at the reveal (`heldRun`).
    pub _runs: Slot<Option<Set<N>>>,
    /// Reveal order (reveal.ts): the controller that owns this slot until it has shown content, and the state it
    /// forces — the fallback (`_gated`), or nothing at all (`_collapsed`).
    pub _reveal: Slot<Option<Controller>>,
    pub _gated: Cell<bool>,
    pub _collapsed: Cell<bool>,
    pub _error: Option<N>,
    pub _show: ShowFn,
    /// The fallback's own computed, in its own scope like `Show`'s function child: instantiated once per show and
    /// kept across the output's re-derives while it shows (#3991).
    pub _fb: Slot<Option<N>>,
}
impl Boundary {
    fn tree(&self) -> N { self._tree.get().expect("boundaries.rs: the boundary's tree") }
    fn output(&self) -> N { self._output.get().expect("boundaries.rs: the boundary's output") }
}

port::thread_local! {
    /// Context key: the nearest boundary of a node, inherited at creation.
    static BOUNDARY_: Obj<ContextSymbol> = Obj::new(ContextSymbol { description: Some(if cfg!(feature = "dev") { "boundary" } else { "" }.into()) });
    /// Context key: the reveal controller a Loading boundary created here is a slot of (reveal.ts); a boundary clears
    /// it for its content — only direct children are slots.
    static REVEAL_: Obj<ContextSymbol> = Obj::new(ContextSymbol { description: Some(if cfg!(feature = "dev") { "reveal" } else { "" }.into()) });
    /// Reveal order (reveal.ts), installed when something imports `createRevealOrder`.
    pub static revealHooks: Slot<Option<RevealHooks>> = const { Slot::new(None) };
    /// Boundaries with readers to sweep (or an arm to resolve) at the seam.
    static COLLECTING: Set<B> = Set::new();
    static INSTALLED: Cell<bool> = const { Cell::new(false) };
}
fn BOUNDARY() -> Obj<ContextSymbol> { BOUNDARY_.with(|s| s.clone()) }
/// `REVEAL`
pub fn REVEAL() -> Obj<ContextSymbol> { REVEAL_.with(|s| s.clone()) }
/// `collecting`
fn collecting() -> Set<B> { COLLECTING.with(|s| s.clone()) }

/// Reveal order (reveal.ts): a Loading boundary registers as a slot of the controller in its context, tells it when
/// its readiness changed, and leaves it when it has shown content.
#[derive(Clone)]
pub struct RevealHooks {
    pub _register: Func<dyn Fn(&Controller, &B) -> R<()>>,
    pub _unregister: Func<dyn Fn(&Controller, &B) -> R<()>>,
    pub _changed: Func<dyn Fn(&Controller) -> R<()>>,
}
// Every call site checks the hooks themselves first (not only the slot or controller, which are never set without
// them): a build that does not import `createRevealOrder` folds the reveal-order arms away.
pub fn setRevealHooks(h: RevealHooks) { revealHooks.set(Some(h)) }

/// `if (revealHooks && controller) revealHooks._changed(controller)`
fn revealChanged(c: Option<Controller>) -> R<()> {
    if let (Some(h), Some(c)) = (revealHooks.get(), c) { (h._changed)(&c)? }
    Ok(())
}

// ---- owner context records

/// `owner._context[key]` (`None`: absent, the shared empty record included)
fn contextGet(owner: &N, key: &Obj<ContextSymbol>) -> Option<Value> {
    owner._context.with(|c| c.as_ref().and_then(|v| v.get::<ContextRecord>().get(key)))
}
/// `owner._context = { ...owner._context, [key]: value, .. }`: a new record, so a child's value never reaches a parent
pub fn spreadContext(owner: &N, entries: &[(Obj<ContextSymbol>, Value)]) {
    let record: ContextRecord = Map::new();
    if let Some(old) = owner._context.get() { old.get::<ContextRecord>().for_each(|k, v| record.set(k, v)) }
    for (k, v) in entries { record.set(k.clone(), v.clone()) }
    owner._context.set(Some(Value::new(record)));
}
/// `owner._context[REVEAL] as object | null` (a controller, or `null`/absent)
pub fn revealOf(owner: &N) -> Option<Controller> {
    contextGet(owner, &REVEAL()).filter(|v| v.is::<Option<Controller>>()).and_then(|v| v.get::<Option<Controller>>())
}
/// the value of `context[REVEAL]`: a controller or `null`
pub fn revealValue(c: Option<Controller>) -> Value { Value::new(c) }

fn boundaryOf(node: &N) -> Option<B> { contextGet(node, &BOUNDARY()).filter(|v| v.is::<B>()).map(|v| v.get::<B>()) }

fn sameOpt(a: &Option<N>, b: &Option<N>) -> bool {
    match (a, b) { (Some(a), Some(b)) => a.same(b), (None, None) => true, _ => false }
}

/// `for (const [k, v] of map)` with `break` (`f` answers whether to go on)
fn forEachMap<V: Clone + Trace>(m: &Map<N, V>, mut f: impl FnMut(N, V) -> bool) {
    let mut go = true;
    m.for_each(|k, v| if go { go = f(k, v) });
}
/// `for (const x of set)` with `break` and `throw` (`f` answers whether to go on)
fn forEachSet<T: port::Key>(s: &Set<T>, mut f: impl FnMut(T) -> R<bool>) -> R<()> {
    let mut out = Ok(());
    let mut go = true;
    s.for_each(|x| if go {
        match f(x) { Ok(true) => {} Ok(false) => go = false, Err(e) => { go = false; out = Err(e) } }
    });
    out
}

/// An error boundary at or above `b` shows its fallback: content under it is not on screen.
fn behindError(b: Option<&B>) -> bool {
    match b { None => false, Some(b) => (b._type == STATUS_ERROR && b._fallback.get()) || behindError(b._parent.as_ref()) }
}

/// Catches what reaches it: an error boundary always; a loading one until it has shown content, or while re-armed.
/// Behind an error fallback nothing is on screen, so the error boundary's recovery re-arms the subtree: a loading
/// boundary there has not shown content (D-41, F-4, #4627) — a query; the boundary is fresh again once it catches.
fn isCollecting(b: &B) -> bool {
    b._type == STATUS_ERROR || !b._initialized.get() || b._armed.get() || behindError(b._parent.as_ref())
}

/// The nearest loading boundary at or above `b` catches what is pending (#4926).
fn freshAbove(b: Option<&B>) -> bool {
    match b { None => false, Some(b) => if b._type & STATUS_PENDING != 0 { isCollecting(b) } else { freshAbove(b._parent.as_ref()) } }
}

/// The statuses that keep reader `r` of `b`: `b`'s own and pending — and, for a loading boundary behind an error
/// fallback, the error of a reader directly under it: there is nothing to reveal, the error shows above (#4870).
fn keeps(b: &B, r: &N) -> u32 {
    b._type
        | STATUS_PENDING
        | (if behindError(b._parent.as_ref()) && boundaryOf(r).is_some_and(|x| x.same(b)) { STATUS_ERROR } else { 0 })
}

/// A reader `b` waits on: recorded for its `on`, and `b` visited at the seam. (`source = node` by default.)
fn record(b: &B, node: &N, source: &N) {
    b._readers.set(node.clone(), source.clone());
    collecting().add(b.clone());
}

/// `error?.source`: the node a `StatusError` (or a `NotReadyError`) names
fn sourceOf(error: &Option<Thrown>) -> Option<N> {
    let e = error.as_ref()?;
    if let Some(s) = e.downcast_ref::<StatusError>() { return Some(s.source.clone()) }
    if let Some(s) = e.downcast_ref::<NotReadyError>() { return s.source.clone() }
    None
}
/// a thrown value as the value the error signal holds (`undefined` for none; a thrown JS value is itself)
fn thrownValue(e: &Option<Thrown>) -> Value {
    match e {
        None => Value::undefined(),
        Some(t) => match t.downcast_ref::<Value>() { Some(v) => v.clone(), None => Value::new(t.clone()) },
    }
}
/// `throw el._x?._error` (a missing error throws `undefined`)
fn errorOf(el: &N) -> Thrown {
    el._x.get().and_then(|x| x._error.get()).unwrap_or_else(|| Thrown::new(Value::undefined()))
}

/// The reader goes to the fallback: recorded, and the output re-derives (a no-op while the output's own pass is
/// running — its post-check decides). (`source = node` by default: `None`.)
fn caught(b: &B, node: &N, error: Option<Thrown>, source: Option<N>) -> R<()> {
    let mut source = source.unwrap_or_else(|| node.clone());
    if b._type == STATUS_ERROR {
        // The error's source is the retry target, but the reader's selected outcome owns publication. Do not lose a
        // latest/optimistic lane when converting its error into fallback content. (Only the lane engine makes lanes:
        // without it the clause folds away.)
        let lane = if laneStageHook.get().is_some() {
            passLane.get().or_else(|| {
                if node._x.get().is_some_and(|x| x._transaction.with(|t| t.as_ref().is_some_and(|t| t._lane.get()))) {
                    Some(txOf(node))
                } else {
                    None
                }
            })
        } else {
            None
        };
        if laneStageHook.get().is_some() && !b._fallback.get() { b._lane.set(lane.clone()) }
        // An error boundary waits on what THREW (`StatusError.source`), not on the reader that saw it, while the
        // error is settled only when its source is neither errored nor in flight and the reader is not pending on the
        // answer that replaces it (`prune`) — or when the reader is disposed (#4373). A source that died settles
        // nothing: the reader is waited on. `reset` re-runs the source.
        let error = error.or_else(|| node._x.get().and_then(|x| x._error.get()));
        source = sourceOf(&error).unwrap_or_else(|| node.clone());
        if source._flags.get() & REACTIVE_DISPOSED != 0 { source = node.clone() }
        let caughtE = error.map(unwrapStatusError);
        // Subsequent errors update the existing fallback through this signal; its message must publish with the
        // swap, including after a first show.
        if let (Some(h), Some(l)) = (laneStageHook.get(), &lane) { h(b._error.as_ref().unwrap(), l, true, &LaneErrored::False); }
        setSignal(b._error.as_ref().unwrap(), WriteArg::Value(thrownValue(&caughtE)))?;
        reportClientError(&caughtE.unwrap_or_else(|| Thrown::new(Value::undefined())), Some(&b._owner), Some(&source));
    }
    // A loading boundary that catches has not shown content: fresh until it does — already so unless it caught
    // behind an error fallback, which the recovery leaves catching (D-41, #4627); a re-arm's `flip` says it too.
    else {
        b._initialized.set(false);
    }
    record(b, node, &source);
    // A loading boundary behind an error fallback that catches a pending holds nothing above it (D-41, #4627).
    if b._armed.get() { flip(b) }
    // Already showing the fallback: one more reader to wait on changes nothing on screen. The fallback is
    // instantiated once per show — a later error reaches it through the `error` accessor, which is why it is one.
    if !b._fallback.get() { redraw(b) }
    revealChanged(b._reveal.get())?;
    Ok(())
}

/// A re-armed boundary found something pending: fresh again, and the swap the arming pass asked for is that pass's
/// lane's (if any): the output is the lane's work from its next pass's head — not a re-pass of the transaction
/// holding its pending content (#3540 `on: () => latest(dep)`).
fn flip(b: &B) {
    b._initialized.set(false);
    b._lane.set(b._armLane.get());
    let o = b.output();
    if b._lane.with(|l| l.is_none()) && o._config.get() & CONFIG_HELD != 0 && Some(txOf(&o)) != flushTransaction.get() { unhold(&o) }
    if let (Some(h), Some(l), Some(out)) = (laneStageHook.get(), b._lane.get(), b._output.get()) { h(&out, &l, true, &LaneErrored::False); }
}

pub fn redraw(b: &B) {
    if let Some(o) = b._output.get() {
        if o._flags.get() & (REACTIVE_DISPOSED | REACTIVE_ZOMBIE) == 0 {
            enqueueSub(&o);
            schedule();
        }
    }
}

/// `catchHook` (scheduler.ts): status from a frame reader, nearest boundary first. A loading boundary on the way
/// records a pending reader whether or not it catches it (its `on` may collect it later). Answers `false` (0),
/// `true` (1) or `CAUGHT_REARMED`.
fn catchStatus(node: &N, flags: u32, error: Option<&Thrown>) -> R<u32> {
    if flags == 0 {
        // A status cleared. Judged by the node's status now, against each boundary's own rule (`prune`'s mask). The
        // last reader a fallback waited on settling re-derives the output now, in the same heap. Others still
        // waiting: nothing on screen changes. `node` here is an effect reporting its own status (#4364). "Last" is
        // judged as the seam would (`prune`): readers the same held pass disposed are gone (#4526).
        if collecting().size() != 0 {
            let mut b = boundaryOf(node);
            while let Some(bb) = b {
                if bb._readers.get(node).map_or(0, |s| s._statusFlags.get()) & keeps(&bb, node) == 0
                    && bb._readers.delete(node)
                    && prune(&bb, Pass::Zero) == 0
                {
                    if bb._fallback.get() { redraw(&bb) }
                    revealChanged(bb._reveal.get())?;
                }
                b = bb._parent.clone();
            }
        }
        return Ok(0);
    }
    let mut b = boundaryOf(node);
    while let Some(bb) = b {
        if bb._type & flags == 0 {
            // A pending passing an error fallback by (D-38) is still a reader the content needs: revealed beside its
            // stale value, the frame tears (D-41, F-1, #4592).
            if bb._fallback.get() && bb._type > flags { record(&bb, node, node) }
            b = bb._parent.clone();
            continue;
        }
        if isCollecting(&bb) {
            caught(&bb, node, error.cloned(), None)?;
            return Ok(if bb._armed.get() { CAUGHT_REARMED } else { 1 });
        }
        record(&bb, node, node);
        b = bb._parent.clone();
    }
    Ok(0)
}

/// The nearest loading boundary that would catch `node` was re-armed this flush (`None`: `undefined`).
fn armedOver(node: &N) -> Option<bool> {
    let mut b = boundaryOf(node);
    while let Some(bb) = b {
        if bb._type & STATUS_PENDING != 0 && isCollecting(&bb) { return Some(bb._armed.get()) }
        b = bb._parent.clone();
    }
    None
}

/// `hiddenBy`'s answer: `undefined`/`false`, the boundary showing its fallback, or `true`/`1` (`h`)
#[derive(Clone)]
pub enum Hidden { No, By(B), Yes }
impl Hidden {
    /// truthy
    pub fn is(&self) -> bool { !matches!(self, Hidden::No) }
}

/// The nearest boundary on `r`'s chain showing its fallback, if any (`hiddenHook`: `r` is behind a fallback).
fn hiddenBy(r: &N, seen: Option<Set<N>>) -> Hidden {
    let mut b = boundaryOf(r);
    while let Some(bb) = b {
        if bb._fallback.get() { return Hidden::By(bb) }
        b = bb._parent.clone();
    }
    // An error boundary output passing a pending by (D-38) is on screen only through the render effects it reaches
    // (F-3). Reaching none, or only effects behind fallbacks, it holds nothing (F-4, D-12, #4638); `h` is `1` then.
    // Each node is walked once (`seen`), so a memo lattice costs its size.
    let mut h = Hidden::No;
    let mut s = r._subs.get();
    if seen.is_some() || r._config.get() & CONFIG_REDERIVE != 0 {
        let seen = seen.unwrap_or_default();
        h = if r._type.get() != EFFECT_RENDER { Hidden::Yes } else { Hidden::No };
        while let Some(l) = s.clone() {
            let before = seen.size();
            seen.add(l._sub.clone());
            h = if before == seen.size() { Hidden::Yes } else { hiddenBy(&l._sub, Some(seen.clone())) };
            if !h.is() { break }
            s = l._nextSub.get();
        }
    }
    h
}

/// `heldRunHook` (scheduler.ts): a queued run behind a fallback waits for the reveal (F-3). A user effect would read
/// a DOM that is not attached; a render update mounts Portals and head tags outside the hidden subtree. The reveal
/// re-queues the run by type (`release`).
fn heldRun(node: &N) -> bool {
    // (`hiddenBy` answers `h` only for a CONFIG_REDERIVE node or a recursion, never for an effect: only a boundary.)
    let b = match hiddenBy(node, None) { Hidden::By(b) => b, _ => return false };
    // A swap to the fallback still staged in a hold (an `on` re-arm the frame holds) has not reached the screen: the
    // content is still the display, and a run there applies now (D-17, F-1, #4987). So is one whose content a guess
    // lane carries beside it (#4999; lanes only, `laneStageHook`).
    let mask = if laneStageHook.get().is_some() { CONFIG_HELD | CONFIG_OVERRIDE } else { CONFIG_HELD };
    if b.output()._config.get() & mask != 0 { return false }
    if b._runs.with(|r| r.is_none()) { b._runs.set(Some(Set::new())) }
    b._runs.get().unwrap().add(node.clone());
    true
}

/// The reveal: the runs held behind the fallback are this flush's, each in its own phase — render updates with the
/// frame that attaches the content, user effects after it.
fn release(b: &B) {
    let Some(runs) = b._runs.get() else { return };
    runs.for_each(|n| {
        let r#type = n._type.get();
        let f: QueueCallback = if r#type == EFFECT_TRACKED {
            let run = n._run.get();
            Func::from_rc(Rc::new(move |_: u32| match &run { Some(r) => r(), None => Ok(()) }) as Rc<dyn Fn(u32) -> R<()>>)
        } else {
            match n._boundRunEffect.get() {
                Some(f) => f,
                None => {
                    // `GlobalQueue._runEffect.bind(null, n)`: effect.rs `runEffect` (traced: it holds the effect)
                    let f: QueueCallback = Func::traced(n.clone(), crate::core::effect::runEffect);
                    n._boundRunEffect.set(Some(f.clone()));
                    f
                }
            }
        };
        globalQueue().enqueue(if r#type == EFFECT_TRACKED { EFFECT_USER } else { r#type }, f, None);
    });
    b._runs.set(None);
}

/// `r`, held by error boundary `b` for the error `s` threw, is pending again after `s` answered, and a loading
/// boundary between them that has not shown content catches it: that boundary is its display, beside the recovered
/// content (D-41, F-4, #4627). Not while that boundary's swap to its fallback is staged in a hold (D-41, F-1).
fn caughtBelow(b: &B, r: &N, s: &N) -> bool {
    if !(s._statusFlags.get() & (STATUS_ERROR | STATUS_PENDING) != 0 || r._statusFlags.get() & STATUS_ERROR != 0) {
        let mut l = boundaryOf(r);
        while let Some(ll) = l {
            if ll.same(b) { break }
            if ll._type & STATUS_PENDING != 0 && isCollecting(&ll) { return ll.output()._config.get() & CONFIG_HELD == 0 }
            l = ll._parent.clone();
        }
    }
    false
}

/// `n` reads `s`, directly or through derivations wherever they live. Each upstream node is walked once (`seen`).
fn reads(n: &N, s: &N, seen: Option<Set<N>>) -> bool {
    let mut seen = seen;
    let mut l = n._deps.get();
    while let Some(link) = l {
        let h = link._dep.clone();
        if h.same(s) { return true }
        let st = seen.get_or_insert_with(Set::new).clone();
        let before = st.size();
        st.add(h.clone());
        if before < st.size() && reads(&h, s, Some(st)) { return true }
        l = link._nextDep.get();
    }
    false
}

/// `prune`'s `pass?: boolean | 0`
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pass { Undefined, Zero, True }

/// Drop the readers that settled or died. Settled: a loading reader no longer pending; an error's source neither
/// errored nor in flight, or no longer read by the reader that caught it (D-41, #4644). A held reader is not settled:
/// the content reveals at the commit. A reader pending again after the source that threw answered has no new answer
/// yet: the error stays the display (D-41), unless a loading boundary under the error one catches it (#4627).
///
/// `pass` 0: a reader clearing asks whether it was the last (`catchStatus`). The first kept reader ends the walk, so
/// a recovery of N readers walks each once (#4526).
pub fn prune(b: &B, pass: Pass) -> usize {
    let mask = b._type | STATUS_PENDING;
    let tree = b._tree.get();
    forEachMap(&b._readers, |r, s| {
        if (r._flags.get() | s._flags.get()) & REACTIVE_DISPOSED == 0 {
            let k = keeps(b, &r);
            // An error staged on its source is not settled: it publishes with the commit (D-41, #4364). Nor a verdict
            // reader queued to re-derive: its pass, not its source's settling, is its answer (F-9, #4568).
            if ((r._statusFlags.get() & k != 0 || (s._statusFlags.get() & k != 0 && reads(&r, &s, None)))
                && !(mask & STATUS_ERROR != 0 && caughtBelow(b, &r, &s)))
                || (mask & STATUS_ERROR != 0 && s._config.get() & CONFIG_STAGED_ERROR != 0)
                || (r._config.get() & CONFIG_VERDICT != 0 && r._flags.get() & REACTIVE_IN_HEAP != 0)
            {
                return pass != Pass::Zero;
            }
            if (!sameOpt(&Some(s.clone()), &tree) || b._armed.get()) && s._config.get() & (CONFIG_HELD | CONFIG_OVERRIDE) == CONFIG_HELD {
                // Landed, held: the content is that transaction's — the output's pass enters it and the reveal lands
                // with the reader's run. The seam, past its park decision, waits for the commit instead. A boundary
                // that has not shown content catches it instead: the fallback stays until the reader is committed
                // (#3540). Not an error boundary (born `_initialized`): what it caught in a hold was that hold's
                // staged error (D-41), and an answer landing in the same hold replaces it there (D-41, #4527).
                if pass != Pass::True || !b._initialized.get() { return true }
                joinFuture(Some(&txOf(&s)));
            }
        }
        b._readers.delete(&r);
        true
    });
    b._readers.size()
}

/// Reveal order: a slot is ready when its content can show — it has shown content, or nothing under it is unready
/// (the tree neither pending nor born held, no reader waited on).
pub fn ready(b: &B) -> bool {
    let tree = b.tree();
    b._initialized.get()
        || (tree._statusFlags.get() & STATUS_PENDING == 0
            && !(tree._config.get() & CONFIG_HELD != 0
                && b._output.get().is_none_or(|o| o._statusFlags.get() & STATUS_UNINITIALIZED != 0))
            && prune(b, Pass::Undefined) == 0)
}

/// `boundarySeamHook` (scheduler.ts), end of the seam: readers that settled, died, or landed and committed are
/// dropped; a fallback with none left reveals next round. An arm resolves: nothing collected, nothing happened.
fn boundarySeam() -> R<()> {
    let collecting = collecting();
    forEachSet(&collecting, |b| {
        let flags = b.output()._flags.get();
        if flags & REACTIVE_DISPOSED != 0 {
            collecting.delete(&b);
            return Ok(true);
        }
        // A parked frame's boundary (zombie) keeps its state for its revival.
        if flags & REACTIVE_ZOMBIE != 0 { return Ok(true) }
        // A fresh boundary's content that derives from a write a hold keeps reveals with that hold's commit (F-7,
        // D-12): the boundary waits on the held node, kept like a held reader until it commits (`prune`). The node a
        // settled reader reads (#4591); the node a first load it waits on reads (F-1, #4593); under an open action it
        // still reveals at its landing (#2937). Not a held reader: it reveals with its own commit.
        if !b._initialized.get() {
            forEachMap(&b._readers, |r, _| {
                let visit = |n: &N| {
                    if n._config.get() & CONFIG_HELD == 0 {
                        let mut d = n._deps.get();
                        while let Some(l) = d {
                            let h = l._dep.clone();
                            if h._config.get() & CONFIG_HELD != 0 && (n.same(&r) || txOf(&h)._open.get() == 0) { record(&b, &h, &h) }
                            d = l._nextDep.get();
                        }
                    }
                };
                if r._statusFlags.get() & STATUS_PENDING != 0 {
                    if let Some(ps) = r._x.get().and_then(|x| x._pendingSources.get()) { ps.for_each(|n| visit(&n)) }
                } else {
                    visit(&r);
                }
                true
            });
        }
        prune(&b, Pass::Undefined);
        let o = b.output();
        // A fallback staged into the very hold its readers landed in folds back: the content is ready when that hold
        // commits (D-17, #4379). A loading fallback only: an error boundary's is that hold's staged error (D-41, #4480).
        if b._type & STATUS_PENDING != 0 && !b._initialized.get() && o._config.get() & CONFIG_HELD != 0 && {
            let mut every = true;
            forEachMap(&b._readers, |_, s| {
                every = s._statusFlags.get() & STATUS_PENDING == 0 && s._config.get() & CONFIG_HELD != 0 && txOf(&s) == txOf(&o);
                every
            });
            every
        } {
            b._readers.clear();
            b._initialized.set(true);
        }
        if cfg!(feature = "dev") && b._armed.get() && !b._initialized.get() && !b._ahead.get() { reportOutsideHold(&b) }
        b._armed.set(false);
        if b._readers.size() == 0 {
            collecting.delete(&b);
            if b._fallback.get() { redraw(&b) }
            revealChanged(b._reveal.get())?;
        }
        Ok(true)
    })
}

/// DEV, at the re-arm that flipped a boundary to its fallback: a source it now waits on is also read by a frame
/// reader outside it — the frame waits on the very source, and the fallback can never be seen. Reported once, at the
/// change, naming the source; a display-ahead arm (`latest()` in `on`) is the user's choice and not reported.
fn reportOutsideHold(b: &B) {
    // A frame reader of the source outside `b`: a render effect, or another boundary's tree — reading it directly or
    // through one pending memo (a boundary's content memo).
    fn outside(b: &B, reader: &N, hop: bool) -> bool {
        if reader._statusFlags.get() & STATUS_PENDING == 0 || reader._flags.get() & REACTIVE_DISPOSED != 0 { return false }
        if reader._type.get() != EFFECT_RENDER && !boundaryOf(reader).is_some_and(|x| x._tree.get().is_some_and(|t| t.same(reader))) {
            if hop {
                let mut s = reader._subs.get();
                while let Some(l) = s {
                    if outside(b, &l._sub, false) { return true }
                    s = l._nextSub.get();
                }
            }
            return false;
        }
        // Behind a fallback, or under a boundary whose output only such content reads — an error boundary built
        // outside `b`: the fallback is seen (D-17, #4639).
        let rb = boundaryOf(reader);
        if hiddenBy(reader, None).is()
            || rb.as_ref().is_some_and(|rb| rb._tree.get().is_some_and(|t| t.same(reader)) && rb._output.get().is_some_and(|o| hiddenBy(&o, None).is()))
        {
            return false;
        }
        let mut o = boundaryOf(reader);
        while let Some(oo) = o {
            if oo.same(b) { return false }
            o = oo._parent.clone();
        }
        true
    }
    let mut done = false;
    forEachMap(&b._readers, |r, _| {
        let Some(sources) = r._x.get().and_then(|x| x._pendingSources.get()) else { return true };
        sources.for_each(|source| {
            if done { return }
            // Only the flight the change itself started (D-17): an outside reader of an earlier write's flight holds
            // nothing the change waits on.
            if source._time.get() != clock.get() { return }
            let mut s = source._subs.get();
            while let Some(l) = s {
                s = l._nextSub.get();
                if !outside(b, &l._sub, true) { continue }
                let name = source._name.get().to_option();
                let what = match &name { Some(n) if !n.is_empty() => format!("`{n}`"), _ => "a source it is waiting on".into() };
                let message = format!(
                    "[LOADING_ON_OUTSIDE_HOLD] `on` re-armed a Loading boundary, but {what} is also read outside it and holds the frame: the fallback can never be seen — the frame waits on the very source the boundary is waiting on. Move the outside read under the boundary so one hold owns the data. (Reading `latest()` in `on` shows the fallback now, beside the held frame.)"
                );
                dev::reportDiagnosticData("LOADING_ON_OUTSIDE_HOLD", "async", "warn", &message, name.clone(), &[("source", name)], Some(&b._owner));
                done = true;
                return;
            }
        });
        !done
    });
}

/// `on` changed after the mount: fresh again if anything under it is pending now; collecting for the rest of the
/// flush either way.
fn arm(b: &B) {
    if !b._initialized.get() {
        // Already re-armed and on its fallback, as the frame's work — and the `on` pass arms again as lane work: its
        // verdict was provisional, and the swap it asked for is display-ahead after all (#3528). Re-home the swap:
        // the output re-runs as the lane's, shown now beside the held frame.
        if b._fallback.get() && b._lane.with(|l| l.is_none()) && b._armLane.with(|l| l.is_none()) && passLane.get().is_some() {
            b._armLane.set(passLane.get());
            if cfg!(feature = "dev") { b._ahead.set(true) }
            // The swap the frame's pass staged (held with the frame) is void: the lane's pass stages it anew (`flip`
            // lists the output in the lane, which voids its staging), as a watcher's provisional value is voided at
            // the seam (verdict.ts `verdictSeam`).
            flip(b);
            redraw(b);
        }
        return;
    }
    b._armed.set(true);
    // The swap is the change's work: the output joins it (D-12, #3540).
    let o = b.output();
    o._config.set(o._config.get() & !CONFIG_FRAME);
    // A verdict read in `on` (`isPending`, or a memo of one — #3528) whose frame has no transaction yet: the swap is
    // still display-ahead — the frame gets one now, and the swap is its verdict lane's work, shown ahead of the
    // frame's own runs (#3528).
    let mut lane = passLane.get();
    if lane.is_none() && globalQueue()._running.get() && getOwner().is_some_and(|c| c._config.get() & CONFIG_VERDICT != 0) {
        joinFuture(None);
        lane = Some((GlobalQueue__verdictLane.get().unwrap())(&flushTransaction.get().unwrap()));
    }
    if cfg!(feature = "dev") { b._ahead.set(lane.is_some()) }
    b._armLane.set(lane);
    collecting().add(b.clone());
    let n = b._readers.size();
    heldUnder(&b._owner, flushTransaction.get().as_ref(), &|r: &N| record(b, r, r));
    forEachMap(&b._readers, |r, _| {
        if b._readers.size() != n || (r._statusFlags.get() & STATUS_PENDING != 0 && r._flags.get() & REACTIVE_DISPOSED == 0) {
            // What it collects was forwarded to the boundaries above too; it is this boundary's alone now, the nearest
            // catcher: an outer one re-armed by the same tick does not wait for it (D-12).
            let mut a = b._parent.clone();
            while let Some(aa) = a {
                // An outer error boundary keys its readers too, but waits on their sources: a re-armed Loading taking
                // the pending does not settle it.
                if aa._type & STATUS_PENDING != 0 { forEachMap(&b._readers, |o, _| { aa._readers.delete(&o); true }) }
                a = aa._parent.clone();
            }
            flip(b);
            redraw(b);
            return false;
        }
        true
    });
}

/// The error boundary's `reset`: re-run what threw (a comparator throw names a signal — nothing to re-run).
fn reset(b: &B) -> R<()> {
    // A snapshot: a source failing again is caught — and re-added — mid-walk.
    let snapshot: Set<N> = Set::new();
    forEachMap(&b._readers, |_, s| { snapshot.add(s); true });
    forEachSet(&snapshot, |r| {
        if r.is_computed() && r._flags.get() & REACTIVE_DISPOSED == 0 { recompute(&r, false)? }
        Ok(true)
    })?;
    schedule();
    Ok(())
}

/// Dev CHECK: the `on` dependencies evaluated to a function — the accessor itself, a stable value that is never
/// called, so nothing is read and the boundary never re-arms. Checked on the first run only: the shape is static.
fn reportOnAccessor(b: &B) {
    dev::reportDiagnosticAt(
        "LOADING_ON_ACCESSOR",
        "async",
        "warn",
        concat!(
            "[LOADING_ON_ACCESSOR] A Loading boundary's `on` received a function. `on` takes the ",
            "dependency's value — `on={route()}`, or `on={[query(), page()]}` for several — and an ",
            "accessor passed instead is never called, so nothing is read and the boundary never re-arms."
        ),
        &b._owner,
    );
}

/// `typeof v === "function"` for the function values this layer makes
fn isFunctionValue(v: &Value) -> bool {
    v.is::<Accessor>() || v.is::<SourceAccessor>() || v.is::<Func<dyn Fn(Value) -> R<Value>>>() || v.is::<Disposable>()
}

fn computeFn(f: impl Fn(Option<Value>) -> R<Value> + 'static) -> ComputeFn {
    Func::from_rc(Rc::new(f) as Rc<dyn Fn(Option<Value>) -> R<Value>>)
}

fn createBoundary(r#type: u32, f: Accessor, show: ShowFn, onFn: Option<Accessor>) -> R<SourceAccessor> {
    install();
    if cfg!(feature = "dev") && getOwner().is_none() {
        let message = "[NO_OWNER_BOUNDARY] Boundaries created outside a reactive context will never be disposed.";
        let boundaryType = if r#type == STATUS_PENDING { "loading" } else { "error" };
        dev::reportDiagnosticData("NO_OWNER_BOUNDARY", "lifecycle", "warn", message, None, &[("boundaryType", Some(boundaryType.into()))], None);
    }
    let owner = createOwner(None, false)?;
    let b: B = Obj::new(Boundary {
        _type: r#type,
        _parent: boundaryOf(&owner),
        _owner: owner.clone(),
        _tree: Slot::new(None),
        _output: Slot::new(None),
        _readers: Map::new(),
        // Loading only: an error boundary has no first-content wait (`prune`).
        _initialized: Cell::new(r#type == STATUS_ERROR),
        _armed: Cell::new(false),
        _armLane: Slot::new(None),
        _lane: Slot::new(None),
        _ahead: Cell::new(false),
        _fallback: Cell::new(false),
        _runs: Slot::new(None),
        _reveal: Slot::new(None),
        _gated: Cell::new(false),
        _collapsed: Cell::new(false),
        _error: if r#type == STATUS_ERROR { Some(signal(Value::undefined(), Some(&ERROR_SIGNAL()))) } else { None },
        _show: show,
        _fb: Slot::new(None),
    });
    let controller = if r#type == STATUS_PENDING { revealOf(&owner) } else { None };
    if getOwner().is_some() {
        let (b2, c2) = (b.clone(), controller.clone());
        cleanup(
            disposable(move || {
                collecting().delete(&b2);
                if let (Some(h), Some(c)) = (revealHooks.get(), &c2) { (h._unregister)(c, &b2)? }
                Ok(())
            }),
            getOwner(),
        );
    }
    // The `on` dependencies live OUTSIDE the boundary, as the condition of a `<Show>` wrapping it would: created
    // before the owner's context names it. A source of it going pending re-runs it (CONFIG_REDERIVE) rather than
    // marking it: the pass catches the NotReady — it is a notification, it does not suspend the parent — and re-arms.
    if let Some(onFn) = onFn {
        let mounted = Rc::new(Cell::new(false));
        let b2 = b.clone();
        let on = runWithOwner(Some(owner.clone()), || {
            computed(
                computeFn(move |_| {
                    match onFn() {
                        Ok(deps) => {
                            if cfg!(feature = "dev") && !mounted.get() && isFunctionValue(&deps) { reportOnAccessor(&b2) }
                        }
                        Err(e) => {
                            // (D-42, dev: this catch is the re-arm's mechanism, not a user's.)
                            if cfg!(feature = "dev") { dev::forgetThrownRead() }
                            if !e.is::<NotReadyError>() {
                                let me = getOwner().unwrap();
                                if !globalQueue().notify(&me, STATUS_ERROR, STATUS_ERROR, Some(e.clone()))? {
                                    if cfg!(feature = "dev") { haltReactivityAt(Some(e.clone()), getOwner()) } else { haltReactivity(Some(e.clone())) }
                                    return Err(e);
                                }
                                return Ok(Value::undefined());
                            }
                        }
                    }
                    if mounted.get() { arm(&b2) } else { mounted.set(true) }
                    Ok(Value::undefined())
                }),
                None,
            )
        })?;
        on._config.set(on._config.get() | CONFIG_REDERIVE);
    }
    let mut entries = vec![(BOUNDARY(), Value::new(b.clone()))];
    if revealHooks.get().is_some() { entries.push((REVEAL(), revealValue(None))) }
    spreadContext(&owner, &entries);
    let tree = runWithOwner(Some(owner.clone()), || {
        // OBSERVE: `{ name: "children" }` and `{ name: "boundary" }`.
        let c = computed(computeFn(move |_| f()), None)?;
        computed(computeFn(move |_| flatten(read(&c)?, None)), None)
    })?;
    b._tree.set(Some(tree.clone()));
    // A slot of the reveal order in its context (reveal.ts): gated until the controller releases it — before the
    // output's first pass.
    if let (Some(h), Some(c)) = (revealHooks.get(), &controller) { (h._register)(c, &b)? }
    let (b2, tree2) = (b.clone(), tree.clone());
    // Boundary structure, not a user source: its value is fallback-or-content and legitimately swaps mid-hydration
    // (resume), so it must never be frozen by snapshot capture. OBSERVE: `name: "value"`.
    let output = computed(
        computeFn(move |_| outputPass(&b2, &tree2, r#type)),
        Some(&NodeOptions { _noSnapshot: true, ..NodeOptions::default() }),
    )?;
    output._config.set(output._config.get() | CONFIG_REDERIVE);
    // The tree is structure too (the output's pass marks the output).
    tree._config.set(tree._config.get() | CONFIG_FRAME);
    b._output.set(Some(output.clone()));
    Ok(accessor(output))
}

/// The output's pass (the function `createBoundary` gives `computed`).
fn outputPass(b: &B, tree: &N, r#type: u32) -> R<Value> {
    // Structure, not a derivation of its content (CONFIG_FRAME, #4283): it reads a hold it is not part of as the
    // screen, as the render effect flattening the same children without a boundary would. Not while a re-arm's swap
    // is the change's work (`arm`), until that swap commits (D-12, #3540).
    let selfN = getOwner().unwrap();
    // Reading the retained tree need not read the leaf that recovered. Keep the ahead swap's lane for recovery as
    // well as for the fallback; otherwise that successful answer is parked in the input's hold.
    if laneStageHook.get().is_some() && b._type == STATUS_ERROR {
        if b._fallback.get() && selfN._config.get() & CONFIG_OVERRIDE != 0 && b._lane.with(|l| l.is_none()) { b._lane.set(Some(txOf(&selfN))) }
        if let Some(l) = b._lane.get() {
            setPassLane(Some(l));
            selfN._flags.set(selfN._flags.get() | REACTIVE_LANE_READ);
            b._lane.set(None);
        }
    }
    if !b._armed.get() && selfN._config.get() & CONFIG_HELD == 0 { selfN._config.set(selfN._config.get() | CONFIG_FRAME) }
    // Reveal order (reveal.ts): a gated slot shows its fallback — or, in a collapsed tail, nothing — whatever its
    // content's state; the controller is told the pass ran (its readiness may have changed) and releases it in turn.
    if b._gated.get() {
        // Linked without being read: the tree settling (or changing) re-derives this pass, which is how the
        // controller hears of it. It may release this very slot: the pass goes on to show it — the redraw it asks for
        // is refused mid-pass and not needed.
        link(tree, &selfN);
        revealChanged(b._reveal.get())?;
        if b._gated.get() {
            if b._collapsed.get() {
                b._fallback.set(true);
                return Ok(Value::undefined());
            }
            return fallback(b);
        }
    }
    // A tree carrying a status is not read: an errored memo's re-read retries it (F-9), and a pending one read as lane
    // work would serve its committed value (D-25) where the swap must still be the fallback. Linked, so its recovery
    // re-derives this pass. A swap to the fallback staged in a hold leaves the content on screen: a lane pass derives
    // it with its guesses (D-17, D-33, F-1, #4999).
    let shown = laneStageHook.get().is_some()
        && !b._initialized.get()
        && selfN._config.get() & CONFIG_HELD != 0
        && !selfN._value.get().strict_eq(&b._fb.get().map_or_else(Value::undefined, |fb| fb._value.get()));
    let status = tree._statusFlags.get() & (STATUS_PENDING | STATUS_ERROR);
    if status != 0 {
        link(tree, &selfN);
        if status & r#type != 0 {
            if isCollecting(b) {
                caught(b, tree, None, None)?;
                return fallback(b);
            }
            // Forwarded: a loading boundary showing content keeps it and holds the frame like any reader.
            record(b, tree, tree);
        }
        // An error boundary on its fallback is the display of everything under it (F-3, F-12): a retry pending there
        // keeps the fallback and holds nothing outside it. Not when the loading boundary above has not shown content
        // (fresh, or behind an error fallback, #4627): that boundary catches the pending (F-4, #4926).
        if r#type == STATUS_ERROR && b._fallback.get() && !freshAbove(Some(b)) { return fallback(b) }
        // A pending passes an error boundary by (D-38); an error, a loading one; a loading boundary showing content
        // forwards its pending.
        return Err(errorOf(tree));
    }
    if isCollecting(b) {
        // A boundary mounted over a held value shows its fallback now and the content at the commit (F-7, #3540):
        // entering the transaction would make the output born held. One with a committed value reads a held tree and
        // enters: the landing reveals the content.
        if b._readers.size() != 0 && selfN._statusFlags.get() & STATUS_UNINITIALIZED != 0 && selfN._config.get() & CONFIG_HELD == 0 {
            return fallback(b);
        }
        // Readers under it still unready: the fallback, the tree untouched. The seam re-derives this pass when they
        // settle.
        if prune(b, Pass::True) != 0 && !shown { return fallback(b) }
    }
    let value = match (|| -> R<Value> {
        let value = read(tree)?;
        // Returned content that is a store carries its family's error: the probe reads it here, where the boundary
        // catches it (F-12, D-41). Left to `handleAsync`'s probe, it is the output's own error.
        if b._error.is_some() { untrack(|| Ok(isThenable(&value)), None)?; }
        Ok(value)
    })() {
        Ok(v) => v,
        Err(e) => {
            if if e.is::<NotReadyError>() { r#type == STATUS_PENDING } else { r#type == STATUS_ERROR } {
                if isCollecting(b) {
                    // (D-42, dev: the boundary IS the catcher the throw is addressed to.)
                    if cfg!(feature = "dev") { dev::forgetThrownRead() }
                    caught(b, tree, Some(e), None)?;
                    return fallback(b);
                }
                // Forwarded: a loading boundary showing content keeps it and holds the frame like any reader.
                record(b, tree, tree);
            }
            // A pending passes an error boundary by (D-38).
            return Err(e);
        }
    };
    // Readers under it still unready: the fallback. So is a tree the read itself ran into a pending: as lane work it
    // is served the committed tree (D-25), and the pass under it could not re-derive this one mid-pass (#4856).
    if isCollecting(b) {
        if tree._statusFlags.get() & r#type & STATUS_PENDING != 0 { caught(b, tree, None, None)? }
        if b._readers.size() != 0 { return if shown && passLane.get().is_some() { Ok(value) } else { fallback(b) } }
    }
    b._initialized.set(true);
    // OBSERVE: `attrHooks.boundaryFallback(b, b._tree, false)`, the fallback stops showing.
    if b._fallback.get() { if let Some(h) = swapHook.get() { h()? } }
    b._fallback.set(false);
    // The fallback dies when the content that replaces it is on screen — with this flush's commits when the pass is
    // the frame's, at the landing when the frame parks — not now: a held swap keeps the fallback on screen, live,
    // until it commits. A pass back to the fallback before then finds it still built and keeps it. A fallback the
    // screen does not show (a swap staged with a held frame, replaced before it commits) dies now: what it reads
    // holds nothing (S-22 row 3′, #4268).
    let fb = b._fb.get();
    let drop: Rc<dyn Fn() -> R<()>> = {
        let (b, fb) = (b.clone(), fb.clone());
        Rc::new(move || {
            if !b._fallback.get() && sameOpt(&b._fb.get(), &fb) {
                let fb = fb.clone().unwrap();
                // A fallback that threw (a rethrow the boundary does not handle) is what an enclosing boundary waits
                // on: it died, and the seam of another round drops it there (#4270).
                if fb._statusFlags.get() & STATUS_ERROR != 0 { schedule() }
                dispose(&fb);
                b._fb.set(None);
            }
            Ok(())
        })
    };
    if let Some(fbn) = &fb {
        if !b.output()._value.get().strict_eq(&fbn._value.get()) {
            drop()?;
        } else {
            globalQueue().enqueue(EFFECT_RENDER, Func::from_rc(Rc::new(move |_: u32| drop()) as Rc<dyn Fn(u32) -> R<()>>), None);
        }
    }
    release(b);
    // Shown: the slot leaves its reveal order (a later re-arm gates nobody else; the frontier moves on).
    if let (Some(h), Some(controller)) = (revealHooks.get(), b._reveal.get()) {
        b._reveal.set(None);
        (h._changed)(&controller)?;
    }
    Ok(value)
}

fn fallback(b: &B) -> R<Value> {
    // (The output's pass.)
    let out = getOwner().unwrap();
    // The swap a display-ahead re-arm asked for: this pass is the lane's — a lane read by construction
    // (REACTIVE_LANE_READ: `recompute`'s tail keeps the pass in the lane).
    if let Some(l) = b._lane.get() {
        // TEST: `shadowSwapSeat(out, b._lane)`.
        setPassLane(Some(l));
        out._flags.set(out._flags.get() | REACTIVE_LANE_READ);
        b._lane.set(None);
    }
    // OBSERVE: `attrHooks.boundaryFallback(b, b._tree, true, out)`, a loading boundary starts showing its fallback.
    // The content goes behind the fallback: off screen (F-3), and so are its head tags (`swapHook`, #4873).
    if !b._fallback.get() { if let Some(h) = swapHook.get() { h()? } }
    b._fallback.set(true);
    // Built in its own scope, like `Show`'s function child, once per show (D-41: the fallback is the display until a
    // new answer replaces the error): a re-derive of the output while it shows keeps the built fallback, its DOM and
    // focus with it (#3991). A later error reaches it through the error accessor. Created beside the output — in its
    // owner, outside the boundary: its errors and runs are the enclosing boundary's — with the output's id, so what
    // it builds gets the ids a build under the output would; disposed once content is on screen. Lazy, so its first
    // pass runs in the output's read below: the pass that creates it is the output's (D-25; #4428).
    if b._fb.with(|f| f.is_none()) {
        let bb = b.clone();
        let fb = runWithOwner(out._parent.get(), || {
            computed(computeFn(move |_| (bb._show)(&bb)), Some(&NodeOptions { id: out.id.get().to_option(), lazy: true, ..NodeOptions::default() }))
        })?;
        b._fb.set(Some(fb));
    }
    // The swap is structure (#3540): what the fallback reads ahead — a verdict (`latest()`), a lane — is the
    // fallback's display-ahead, not the swap's: the output's pass stays where it was (F-6, #4337).
    let p = passLane.get();
    let f = out._flags.get();
    // TEST: `shadowSeatSave(out)`.
    let v = read(&b._fb.get().unwrap())?;
    setPassLane(p);
    // TEST: `shadowSeatRestore(out, saved)`.
    let flags = out._flags.get();
    out._flags.set(flags ^ ((flags ^ f) & (REACTIVE_PROBED | REACTIVE_LANE_READ)));
    Ok(v)
}

/// `const ERROR_SIGNAL = { ownedWrite: true, _noSnapshot: true }`
fn ERROR_SIGNAL() -> NodeOptions { NodeOptions { ownedWrite: true, _noSnapshot: true, ..NodeOptions::default() } }

/// `options?: { on?: () => any }`
#[derive(Clone, Default)]
pub struct LoadingBoundaryOptions {
    /// a dependency list: a tracked function whose reads re-arm the boundary (its value is never compared)
    pub on: Option<Accessor>,
}

/// The primitive behind `<Loading>`: catches pending async reads inside `fn` and renders `fallback` until they settle.
/// `options.on`: a write to anything it reads makes the boundary fresh again — if something under it is pending it
/// shows `fallback` until the new content is ready (DEV warns `LOADING_ON_OUTSIDE_HOLD` when the same data is read
/// outside the boundary and the fallback can never be seen). The children stay alive behind the fallback.
pub fn createLoadingBoundary(f: Accessor, fallback: Accessor, options: Option<LoadingBoundaryOptions>) -> R<SourceAccessor> {
    let show: ShowFn = Func::from_rc(Rc::new(move |_: &B| fallback()) as Rc<dyn Fn(&B) -> R<Value>>);
    createBoundary(STATUS_PENDING, f, show, options.and_then(|o| o.on))
}

/// `fallback: (error: Accessor<unknown>, reset: () => void) => U`
pub type ErrorFallback = Func<dyn Fn(SourceAccessor, Disposable) -> R<Value>>;

/// The primitive behind `<Errored>`: catches thrown errors inside `fn` and invokes `fallback(error, reset)` instead.
/// `error` is an accessor for the latest captured error; `reset()` recomputes the failing sources.
pub fn createErrorBoundary(f: Accessor, fallback: ErrorFallback) -> R<SourceAccessor> {
    let show: ShowFn = Func::from_rc(Rc::new(move |b: &B| {
        let bb = b.clone();
        fallback(accessor(b._error.clone().unwrap()), disposable(move || reset(&bb)))
    }) as Rc<dyn Fn(&B) -> R<Value>>);
    createBoundary(STATUS_ERROR, f, show, None)
}

/// `held?: unknown` truthy (`freshHook`'s second argument)
fn truthy(v: Option<&Value>) -> bool { v.is_some_and(|v| v.truthy()) }

/// Module evaluation: `installBoundaryHooks(..)` — present exactly when something imports a boundary. An app without
/// one pays the three null checks and nothing else. Runs once; `createBoundary` calls it (core.rs `init` should too:
/// `index.ts` imports this module, so the hooks are always there in Solid).
pub fn install() {
    if INSTALLED.with(|c| c.replace(true)) { return }
    installBoundaryHooks(
        Func::from_rc(Rc::new(|node: &N, flags: u32, error: Option<&Thrown>| Ok(catchStatus(node, flags, error)? != 0))
            as Rc<dyn Fn(&N, u32, Option<&Thrown>) -> R<bool>>),
        Func::from_rc(Rc::new(|node: &N, held: Option<&Value>| {
            if truthy(held) { return 0 }
            if node._statusFlags.get() & STATUS_UNINITIALIZED != 0 {
                catchStatus(node, STATUS_PENDING, None).unwrap_or_else(|_| {
                    unported("scheduler.ts freshHook: a throw out of catchStatus (FreshFn cannot return R)")
                })
            } else {
                armedOver(node).map_or(0, |a| a as u32)
            }
        }) as Rc<dyn Fn(&N, Option<&Value>) -> u32>),
        Func::from_rc(Rc::new(|r: &N| hiddenBy(r, None).is()) as Rc<dyn Fn(&N) -> bool>),
        Func::from_rc(Rc::new(boundarySeam) as Rc<dyn Fn() -> R<()>>),
        Func::from_rc(Rc::new(heldRun) as Rc<dyn Fn(&N) -> bool>),
    );
}

// ---- flatten.ts (CARVE 4: `flatten` lived in this file; it is the general children resolver the renderers walk)

/// `options?: { skipNonRendered?, doNotUnwrap? }`
#[derive(Clone, Copy, Default)]
pub struct FlattenOptions {
    pub skipNonRendered: bool,
    pub doNotUnwrap: bool,
}

/// `typeof x === "function" && !x.length`: a zero-argument function value (an `Accessor` or a `SourceAccessor`; on
/// the web also a JS function taking no arguments, as children made by Solid's own JSX are)
fn isThunk(v: &Value) -> bool { v.is::<Accessor>() || v.is::<SourceAccessor>() || isJsThunk(v) }
#[cfg(limonite)]
fn isJsThunk(v: &Value) -> bool {
    v.is::<port::web::JsAny>() && v.is_function() && port::Object::from_value(v).and_then(|o| o.get(&port::PropertyKey::str("length")).ok()).is_some_and(|l| l.to_number() == 0.0)
}
#[cfg(not(limonite))]
fn isJsThunk(_: &Value) -> bool { false }
/// `x()` for a thunk
fn callThunk(v: &Value) -> R<Value> {
    if v.is::<SourceAccessor>() { v.get::<SourceAccessor>().get() } else if v.is::<Accessor>() { (v.get::<Accessor>())() } else { v.call(&Value::undefined(), &[]) }
}
/// `Array.isArray(x)` (on the web a JS array too: children made by Solid's own JSX)
fn isArray(v: &Value) -> bool { v.is::<Array<Value>>() || isJsArray(v) }
#[cfg(limonite)]
fn isJsArray(v: &Value) -> bool { v.is::<port::web::JsAny>() && port::Object::from_value(v).is_some_and(|o| o.is_array()) }
#[cfg(not(limonite))]
fn isJsArray(_: &Value) -> bool { false }
/// The array's items, as an `Array` (a JS array's copied: flatten only reads them)
fn arrayItems(v: &Value) -> R<Array<Value>> {
    if v.is::<Array<Value>>() { return Ok(v.get::<Array<Value>>()) }
    let (o, out) = (port::Object::from_value(v).expect("an array"), Array::new());
    let len = o.get(&port::PropertyKey::str("length"))?.to_number() as u32;
    for i in 0..len { out.push(o.get(&port::PropertyKey::index(i))?) }
    Ok(out)
}
/// `x == null || x === true || x === false || x === ""` (no `null` in this port: `undefined` stands for both)
fn nonRendered(v: &Value) -> bool {
    v.is_undefined() || v.is::<bool>() || (v.is::<String>() && v.get::<String>().is_empty()) || (v.is::<&'static str>() && v.get::<&'static str>().is_empty())
}

/// Resolves nested accessors and arrays in a children tree to their rendered values. See the `children()` helper in
/// solid-js for the memoized form.
pub fn flatten(children: Value, options: Option<FlattenOptions>) -> R<Value> {
    let mut children = children;
    if isThunk(&children) {
        if options.is_some_and(|o| o.doNotUnwrap) { return Ok(children) }
        loop {
            children = callThunk(&children)?;
            if !isThunk(&children) { break }
        }
    }
    if options.is_some_and(|o| o.skipNonRendered) && nonRendered(&children) { return Ok(Value::undefined()) }

    if isArray(&children) {
        let results: Array<Value> = Array::new();
        if flattenArray(&arrayItems(&children)?, &results, options)? {
            let options = options.map(|o| FlattenOptions { doNotUnwrap: false, ..o }).unwrap_or_default();
            let f: Accessor = Func::from_rc(Rc::new(move || {
                let nested: Array<Value> = Array::new();
                flattenArray(&results, &nested, Some(options))?;
                Ok(Value::new(nested))
            }) as Rc<dyn Fn() -> R<Value>>);
            return Ok(Value::new(f));
        }
        return Ok(Value::new(results));
    }
    Ok(children)
}

fn flattenArray(children: &Array<Value>, results: &Array<Value>, options: Option<FlattenOptions>) -> R<bool> {
    let mut notReady: Option<Thrown> = None;
    let mut needsUnwrap = false;
    let mut i = 0;
    while i < children.len() {
        let r = (|| -> R<()> {
            let mut child = children.get(i).unwrap_or_else(Value::undefined);
            if isThunk(&child) {
                if options.is_some_and(|o| o.doNotUnwrap) {
                    results.push(child);
                    needsUnwrap = true;
                    return Ok(());
                }
                loop {
                    child = callThunk(&child)?;
                    if !isThunk(&child) { break }
                }
            }
            if isArray(&child) {
                // OR, don't overwrite: an accessor already pushed under doNotUnwrap still needs the resolving wrapper
                // even when a later sibling fragment contains no functions (#3133).
                needsUnwrap = flattenArray(&arrayItems(&child)?, results, options)? || needsUnwrap;
            } else if options.is_some_and(|o| o.skipNonRendered) && nonRendered(&child) {
                // skip
            } else {
                results.push(child);
            }
            Ok(())
        })();
        if let Err(e) = r {
            if !e.is::<NotReadyError>() { return Err(e) }
            notReady = Some(e);
        }
        i += 1;
    }
    if let Some(e) = notReady { return Err(e) }
    Ok(needsUnwrap)
}

// ---- what the cycle collector follows (natively)
#[cfg(not(limonite))]
mod trace {
    use super::*;
    use gcmodule::Tracer;
    impl Trace for Boundary {
        fn trace(&self, t: &mut Tracer) {
            self._parent.trace(t); self._owner.trace(t); self._tree.trace(t); self._output.trace(t); self._readers.trace(t);
            self._armLane.trace(t); self._lane.trace(t); self._runs.trace(t); self._reveal.trace(t); self._error.trace(t);
            self._fb.trace(t);
        }
        fn is_type_tracked() -> bool { true }
    }
}
impl port::WeakKeyed for Boundary {}
