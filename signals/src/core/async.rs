//! Port of `src/core/async.ts`: pending sources, flights (a computation's thenable or async iterable), their
//! landing and errors, and the status notification that walks a node's dependents.
//!
//! A flight is a [`Flight`]: `Flight::Promise` (a `PromiseLike`, as a `port::Promise<Value>`) or `Flight::Iterable`
//! (an `AsyncIterable`: its `[Symbol.asyncIterator]` method). A computation returns one in its `Value`
//! (`Value::new(Flight::Promise(p))`), as JS returns the promise itself; so does an action's `yield`.
//! The JS tests on the value (`typeof then === "function"`, `[Symbol.asyncIterator]`) are `v.is::<Flight>()` and a
//! match on it. A flight's identity (`el._x._inFlight !== result`) is [`Flight::same`].
#![allow(non_snake_case, dead_code)]
use super::constants::*;
use super::core::{context, ext, setSignal, statusNotifierOf};
use super::error::{JsError, NotReadyError, StatusError};
use super::graph::{trimStaleDeps, unobserved};
use super::heap::enqueueSub;
use super::owner::{cleanup, disposeChildren};
use super::scheduler::{
    clock, flush, freshHook, globalQueue, guessing, holdWorkHook, joinFuture, laneStageHook, passLane, pendingNodes,
    queuePendingNode, question, reasks, schedule, stageMarkHook, storeParkHook, txOf, unhold, LaneErrored, MAINLINE_QUESTION,
};
use super::types::{disposable, Disposable, WriteArg, L, N};
use super::{Global, R};
use port::{Array, Func, Next, Promise, Set, Slot, Thrown, Value};
use std::cell::Cell;
use std::rc::Rc;

// ---- flights

/// `PromiseLike<T> | AsyncIterable<T>`: an answer still to come
#[derive(Clone)]
pub enum Flight {
    Promise(Promise<Value>),
    Iterable(AsyncIterable),
}
impl Flight {
    /// the same flight (JS's `===` on the thenable or iterable)
    pub fn same(&self, other: &Flight) -> bool {
        match (self, other) {
            (Flight::Promise(a), Flight::Promise(b)) => a.same(b),
            (Flight::Iterable(a), Flight::Iterable(b)) => a.same(b),
            _ => false,
        }
    }
}
#[cfg(not(limonite))]
impl port::Trace for Flight {
    fn trace(&self, t: &mut gcmodule::Tracer) { if let Flight::Iterable(f) = self { f.trace(t) } }
    fn is_type_tracked() -> bool { true }
}

/// `AsyncIterable<T>`: its `[Symbol.asyncIterator]()` method, which starts an iteration (and may throw)
pub type AsyncIterable = Func<dyn Fn() -> R<AsyncIterator>>;

/// `AsyncIterator<T>`
#[derive(Clone)]
pub struct AsyncIterator {
    /// `it.next()`: a promise of a result, or (accepted as `for await` accepts it) a bare result
    pub next: Func<dyn Fn() -> R<IterStep>>,
    /// `it.return?.()`; what it returns matters only as a thenable, whose rejection is swallowed
    pub r#return: Option<Func<dyn Fn() -> R<Option<Promise<IterResult>>>>>,
}
#[cfg(not(limonite))]
impl port::Trace for AsyncIterator {
    fn trace(&self, t: &mut gcmodule::Tracer) { self.next.trace(t); self.r#return.trace(t) }
    fn is_type_tracked() -> bool { true }
}

/// `IteratorResult<T>`: `{ done, value }`
#[derive(Clone)]
pub struct IterResult {
    pub done: bool,
    pub value: Value,
}

/// What `it.next()` returns
#[derive(Clone)]
pub enum IterStep {
    /// a bare `IteratorResult`, a settled step
    Ready(IterResult),
    /// `PromiseLike<IteratorResult>`
    Later(Promise<IterResult>),
}

/// `commit: (value: T) => void` of a setter landing (store/projection.ts)
pub type CommitFn = Func<dyn Fn(Value) -> R<()>>;
/// `fail: (error: unknown) => void`: the flight's error handler (`handleError`)
pub type FailFn = Func<dyn Fn(Thrown) -> R<()>>;
/// `setter: (value, wasUninitialized, fail) => boolean`: a store derive's landing (`landBySetter`)
pub type SetterFn = Func<dyn Fn(Value, u32, FailFn) -> R<bool>>;
/// `onError: (error, pending) => void`; `pending`: a NotReady rejection, not an error
pub type OnErrorFn = Func<dyn Fn(Thrown, bool) -> R<()>>;

// ---- small readers of the TypeScript's optional chains

/// `el._x?._pendingSources?.has(s)`
fn pendingHas(el: &N, s: &N) -> bool { el._x.get().and_then(|x| x._pendingSources.get()).is_some_and(|p| p.has(s)) }
/// `set.values().next().value`
fn firstOf(s: &Set<N>) -> Option<N> {
    let mut first = None;
    s.for_each(|n| if first.is_none() { first = Some(n) });
    first
}
/// `e instanceof NotReadyError && e.source`
fn notReadySource(e: &Thrown) -> Option<N> { e.downcast_ref::<NotReadyError>().and_then(|n| n.source.clone()) }
/// `el._x?._inFlight === flight`
fn inFlightIs(el: &N, flight: &Flight) -> bool { el._x.get().and_then(|x| x._inFlight.get()).is_some_and(|f| f.same(flight)) }
/// `x?._error === error` (both absent counts as equal, as `undefined === undefined`)
fn sameError(a: &Option<Thrown>, b: &Option<Thrown>) -> bool {
    match (a, b) { (None, None) => true, (Some(a), Some(b)) => a.same(b), _ => false }
}
/// a thrown `undefined`
fn thrownUndefined() -> Thrown { Thrown::new(Value::undefined()) }

// ---- pending sources

/// One Set, created lazily, holds every pending source: a single slot promoted to a Set had dual state that
/// stranded pending entries (#2893).
pub fn addPendingSource(el: &N, source: &N) -> bool {
    if pendingHas(el, source) { return false }
    let x = ext(el);
    let sources = match x._pendingSources.get() {
        Some(s) => s,
        None => { let s = Set::new(); x._pendingSources.set(Some(s.clone())); s }
    };
    sources.add(source.clone());
    true
}

pub fn removePendingSource(el: &N, source: &N) -> bool {
    let sources = el._x.get().and_then(|x| x._pendingSources.get());
    let Some(sources) = sources else { return false };
    if !sources.delete(source) { return false }
    if sources.size() == 0 { el._x.get().unwrap()._pendingSources.set(None) }
    true
}

/// `el._x._inFlight = null`
pub fn clearInFlight(el: &N) {
    if let Some(x) = el._x.get() { x._inFlight.set(None) }
}

/// Node-owned and never shared: dropping the reference is the clear.
fn clearPendingSources(el: &N) {
    if let Some(x) = el._x.get() { x._pendingSources.set(None) }
}

/// A rejection-pending clears only through the settle walk over the source's subscribers, so it can retry only when
/// a live dep is the source or carries it. A disposed dep holds nothing (F-3, #5003); nor does a settled source (F-2).
pub fn retryReaches(el: &N, source: &N) -> bool {
    let mut d = el._deps.get();
    while let Some(l) = d {
        let dep = &l._dep;
        if dep._flags.get() & REACTIVE_DISPOSED == 0
            && (if dep.same(source) { dep._statusFlags.get() & STATUS_PENDING != 0 } else { pendingHas(dep, source) })
        {
            return true;
        }
        d = l._nextDep.get();
    }
    false
}

/// Park a loading-window node on an unready source (`e`, a `NotReadyError`): registered for the source's settle,
/// with no visible pending and no propagation.
pub fn parkLoadingWindow(el: &N, e: &Thrown) {
    ext(el)._blocked.set(Some(true));
    let source = notReadySource(e);
    if let Some(s) = &source { addPendingSource(el, s); }
    // A settled error stays the answer: overwriting it here would leak a NotReadyError from an invisible park (#2989).
    if el._statusFlags.get() & STATUS_ERROR == 0 { setPendingError(el, source.as_ref(), Some(e)) }
}

/// `_error` becomes a `NotReadyError` of `source` (`error` itself when it is one of `source`); no source clears it.
pub fn setPendingError(el: &N, source: Option<&N>, error: Option<&Thrown>) {
    let Some(source) = source else {
        if let Some(x) = el._x.get() { x._error.set(None) }
        return;
    };
    let isOfSource = |e: &Thrown| e.downcast_ref::<NotReadyError>().is_some_and(|n| n.source.as_ref().is_some_and(|s| s.same(source)));
    let current = match error {
        Some(e) if isOfSource(e) => Some(e.clone()),
        _ => el._x.get().and_then(|x| x._error.get()),
    };
    ext(el)._error.set(Some(match current {
        Some(c) if isOfSource(&c) => c,
        _ => Thrown::traced(NotReadyError::new(Some(source.clone()))),
    }));
}

/// `fn(sub, link)` for each subscriber of `el`; a throw from `fn` ends the walk.
pub fn forEachDependent(el: &N, f: &mut dyn FnMut(&N, &L) -> R<()>) -> R<()> {
    let mut s = el._subs.get();
    while let Some(l) = s {
        f(&l._sub, &l)?;
        s = l._nextSub.get();
    }
    Ok(())
}

/// Depth first. `fn` sees every arrival (`seen` on a diamond's second); returning false leaves the node unmarked so
/// a later branch may walk it (`undefined` from the TS callback is `true` here).
fn walkDependents(el: &N, f: &mut dyn FnMut(&N, bool) -> R<bool>) -> R<()> {
    let visited: Set<N> = Set::new();
    fn visit(node: &N, visited: &Set<N>, f: &mut dyn FnMut(&N, bool) -> R<bool>) -> R<()> {
        let seen = visited.has(node);
        if f(node, seen)? && !seen {
            visited.add(node.clone());
            forEachDependent(node, &mut |n, _| visit(n, visited, &mut *f))?;
        }
        Ok(())
    }
    forEachDependent(el, &mut |n, _| visit(n, &visited, &mut *f))
}

/// A lazy node left with no subscribers while pending is kept alive by its flight, so whatever clears that pending
/// must release it (#2934). A node already queued releases at its pass's tail (D-22, #4474).
pub fn releaseIfSettledUnobserved(node: &N) {
    if node.is_computed()
        && node._config.get() & CONFIG_AUTO_DISPOSE != 0
        && node._subs.with(|s| s.is_none())
        && node._flags.get() & REACTIVE_ZOMBIE == 0
        && node._statusFlags.get() & STATUS_PENDING == 0
    {
        if node._flags.get() & REACTIVE_IN_HEAP != 0 { node._flags.set(node._flags.get() | REACTIVE_RELEASE_AFTER) }
        else { unobserved(node) }
    }
}

/// After an error propagates, release stranded lazy nodes. Collect first so `unobserved()` never unlinks under the
/// walk.
pub fn releaseSettledDependents(el: &N) {
    let candidates: Array<N> = Array::new();
    // (The visit cannot throw.)
    let _ = walkDependents(el, &mut |node, seen| {
        if !seen && node._subs.with(|s| s.is_none()) && node._config.get() & CONFIG_AUTO_DISPOSE != 0 { candidates.push(node.clone()) }
        Ok(true)
    });
    candidates.for_each(|node| releaseIfSettledUnobserved(&node));
}

/// An error a held node's pass found is an answer of that frame, staged like a value and published at the commit
/// (D-41). Not for a lane pass, nor a node born held. Returns whether it was staged. (The staged `StatusError` is
/// `_pendingValue`, as `Value::new(thrown)`.)
pub fn stageError(el: &N, error: &Thrown, inPass: bool) -> R<bool> {
    // Staged even before the flush joins a hold: the seam decides, as for a value (#4109, S-38). Not a projection's
    // derive: its family never sees the commit's publish (#4189).
    if !(el._config.get() & CONFIG_HELD != 0
        || (inPass && el._flags.get() & REACTIVE_STAGED_READ != 0 && globalQueue()._running.get() && el._fam.with(|f| f.is_none())))
        || passLane.get().is_some()
    {
        return Ok(false);
    }
    // An error ends the wait (D-41); a shown error stays until the commit.
    clearPendingSources(el);
    if let Some(x) = el._x.get() { x._blocked.set(Some(false)) }
    el._statusFlags.set(el._statusFlags.get() & (STATUS_ERROR | STATUS_UNINITIALIZED));
    if el._statusFlags.get() & STATUS_ERROR == 0 { setPendingError(el, None, None) }
    let staged = if error.is::<StatusError>() { error.clone() } else { Thrown::traced(StatusError::new(el.clone(), error.clone())) };
    el._pendingValue.set(Some(Value::new(staged)));
    el._config.set(el._config.get() | CONFIG_STAGED | CONFIG_STAGED_ERROR);
    // Readers derive from the staging; verdict readers the walk wakes need a flush (#4106).
    settlePendingSource(el, None)?;
    schedule();
    Ok(true)
}

pub fn settleErroredDependents(el: &N, error: &Thrown) {
    let mut scheduled = false;
    // (The visit cannot throw.)
    let _ = walkDependents(el, &mut |node, seen| {
        if !seen && node._x.get().and_then(|x| x._error.get()).is_some_and(|e| e.same(error)) {
            enqueueSub(node);
            scheduled = true;
        }
        Ok(true)
    });
    if scheduled { schedule() }
}

/// Retire `source` (default `el`) from pending along the dependents of `el`. With a distinct `source`, `el`
/// recovered without it, so dependents with another path to it stay pending.
pub fn settlePendingSource(el: &N, source: Option<&N>) -> R<()> {
    let source = source.cloned().unwrap_or_else(|| el.clone());
    // Dev invariant: a settle needs an answer; an uninitialized root with no staged value and no error announces a
    // settle that never happened (#3648). Reported, not thrown: promise machinery has no caller to surface it.
    if cfg!(feature = "dev") {
        let sources = el._x.get().and_then(|x| x._pendingSources.get());
        if el._statusFlags.get() & STATUS_UNINITIALIZED != 0
            && el._pendingValue.with(|p| p.is_none())
            && !el._x.get().is_some_and(|x| x._error.with(|e| e.is_some()))
            && !sources.is_some_and(|s| s.size() != 0 && (s.size() > 1 || !s.has(el)))
        {
            super::dev::reportDiagnostic("SETTLE_WALK_UNINITIALIZED_SOURCE", "lifecycle", "error", concat!(
                "[SETTLE_WALK_UNINITIALIZED_SOURCE] settlePendingSource was called on a source that ",
                "never produced a value. Settling parked readers requires truth to reveal — an ",
                "uninitialized source waking its dependents serves them its initial face instead of ",
                "settled data."));
        }
    }
    // A superseded re-park may keep an abandoned self entry; retire it with its copies.
    removePendingSource(el, &source);
    let mut scheduled = false;
    let released: Array<N> = Array::new();
    walkDependents(el, &mut |node, seen| {
        if seen
            // Another dependency may still carry the source. Not marked visited: it may be a later branch.
            || (!source.same(el) && retryReaches(node, &source))
            || !removePendingSource(node, &source)
        {
            // A verdict reader holds no pending of its own: the source settling is its verdict changing, so it
            // re-runs (F-9). A derivation of a staged error carries it (D-41).
            if holdWorkHook.get().is_some() {
                if node._config.get() & CONFIG_VERDICT != 0 { enqueueSub(node) } else { (stageMarkHook.get().unwrap())(node, el) }
            }
            return Ok(false);
        }
        node._time.set(clock.get());
        let remaining = node._x.get().and_then(|x| x._pendingSources.get()).and_then(|s| firstOf(&s));
        // An errored loading-window park keeps its error through the settle (#2989).
        let errored = node._statusFlags.get() & STATUS_ERROR != 0;
        if let Some(remaining) = remaining {
            if !errored { setPendingError(node, Some(&remaining), None) }
        } else {
            node._statusFlags.set(node._statusFlags.get() & !STATUS_PENDING);
            if !errored { setPendingError(node, None, None) }
            // A held reader's re-pass over the landing is its hold's work (D-1); never a lane's (#4440). A source
            // still in flight has not landed: a reader that stopped carrying it joins nothing (F-2).
            if node._config.get() & CONFIG_HELD != 0 && source._statusFlags.get() & STATUS_PENDING == 0 {
                joinFuture(Some(&txOf(node)));
            }
            if node._x.get().is_some_and(|x| x._blocked.get() == Some(true)) {
                enqueueSub(node);
                scheduled = true;
            }
            // A derived store's readers wait on the derive itself, so they settle with it (F-9).
            else if storeParkHook.get().is_some() {
                // `node._fam?.st()`: no status (the settle walk)
                if let Some(f) = node._fam.get() { if let Some(st) = f.st.get() { st(&f, 0, None)? } }
            }
            if let Some(x) = node._x.get() { x._blocked.set(Some(false)) }
            // Settled with no subscribers: released after the walk (#2934).
            if node._subs.with(|s| s.is_none()) && node._config.get() & CONFIG_AUTO_DISPOSE != 0 { released.push(node.clone()) }
            // A chain's single arrival marks what a diamond's second does: graph shape is not observable (D-41, #4562).
            if let Some(h) = stageMarkHook.get() { h(node, el) }
        }
        Ok(true)
    })?;
    // Queued nodes release at their pass's tail (#4474).
    released.for_each(|node| releaseIfSettledUnobserved(&node));
    if scheduled { schedule() }
    Ok(())
}

/// `value` is a `PromiseLike` (`Flight::Promise` in the `Value`)
pub fn isThenable(value: &Value) -> bool { value.is::<Flight>() && matches!(value.get::<Flight>(), Flight::Promise(_)) }

/// Runs and clears the flight's teardown (`_flightTeardown`).
pub fn releaseFlightTeardown(el: &N) -> R<()> {
    let teardown = el._x.get().and_then(|x| x._flightTeardown.get());
    if let Some(teardown) = teardown {
        el._x.get().unwrap()._flightTeardown.set(None);
        teardown()?;
    }
    Ok(())
}

/// Internal: run `fn` when the current pass's flight is superseded, with the iterator close, rather than when the
/// replacing pass commits. A no-op outside a computed's own pass.
pub fn onSupersede(f: Disposable) {
    let Some(el) = context.get() else { return };
    if !el.is_computed() || el._flags.get() & REACTIVE_RECOMPUTING_DEPS == 0 { return }
    // (TS: allocating `_x` mid-run turns `_inFlight` from undefined to null, which `recompute` would read as a flight
    // this body registered, so a fresh `_x` gets `undefined`. Here both are `None`: nothing to do.)
    let x = ext(&el);
    let prev = x._flightTeardown.get();
    x._flightTeardown.set(Some(match prev {
        None => f,
        // try { prev() } finally { fn() }
        Some(prev) => disposable(move || { let r = prev(); f()?; r }),
    }));
}

/// A flight's landing through a setter (bound by store/projection.ts). A throw from `commit` is the flight's error
/// (`fail`, false returned).
pub fn landBySetter(el: &N, value: Value, commit: &CommitFn, wasUninitialized: u32, fail: &FailFn) -> R<bool> {
    // OBSERVE: `before`/`beforeTime`, what a setter landing moves on the node.
    if let Err(error) = commit(value) {
        fail(error)?;
        return Ok(false);
    }
    // Unheld, a store derive's landing clears the shown error and published-inputs mark now (#4269); held, at the
    // commit.
    if el._config.get() & CONFIG_HELD == 0 {
        el._x.get().unwrap()._shownError.set(None);
        el._config.set(el._config.get() & !CONFIG_INPUTS_PUBLISHED);
    }
    if wasUninitialized != 0 { landStatus(el, true)? }
    // OBSERVE: `attrHooks.asyncLanded(el, value, changed)`: a setter landing bypasses `setSignal` (#3947).
    Ok(true)
}

/// The shared state of one `handleAsync` call: what its closures (`handleError`, `asyncWrite`, ..) share in the TS
struct Flying {
    el: N,
    result: Flight,
    setter: Option<SetterFn>,
    onError: Option<OnErrorFn>,
    /// `let syncValue: T` (never assigned reads `undefined`)
    syncValue: Slot<Value>,
    /// Whether a live drain landed synchronously; null when none ran.
    liveLanded: Cell<Option<bool>>,
}

/// `handleError` of `handleAsync`
fn handleError(f: &Rc<Flying>, error: Thrown) -> R<()> {
    let el = &f.el;
    if !inFlightIs(el, &f.result) { return Ok(()) }
    // Dev: a rejection continues the read's throw; it is not a catch (D-42).
    if cfg!(feature = "dev") { super::dev::caughtReadFlightSettled(el, &f.result, false) }
    let mut error = error;
    let mut stillPending = error.is::<NotReadyError>();
    // Dev: no edge means a first read after `await`, which can never settle and would wedge the boundary (#2987).
    // Checked before the loading-window park.
    if cfg!(feature = "dev") && stillPending && !notReadySource(&error).is_some_and(|s| retryReaches(el, &s)) {
        stillPending = false;
        error = Thrown::new(JsError(concat!(
            "Read of an unresolved async source after an `await`. Reads inside async ",
            "computations only register as dependencies before the first `await`; a source ",
            "first read after it cannot retry when it settles. Read it before the first ",
            "`await` (or restructure so the value is an input).").into()));
    }
    if stillPending && el._loading.get() {
        // Loading window: keep serving commit #0; release the flight so the error retry can ask again.
        clearInFlight(el);
        parkLoadingWindow(el, &error);
        el._time.set(clock.get());
        return Ok(());
    }
    // A held node's error is staged (D-41), a derived store's derive's too (#4489).
    if stillPending || !stageError(el, &error, false)? {
        notifyStatus(el, if stillPending { STATUS_PENDING } else { STATUS_ERROR }, Some(error.clone()))?;
        // Published now, the error replaces the shown frame as a value's commit would.
        if !stillPending { disposeChildren(el, false, true) }
    }
    // A NotReady rejection lands into another pending source: hand over the self entry.
    if stillPending { settlePendingSource(el, None)? }
    el._time.set(clock.get());
    // Release lazy dependents the error settled (#2934).
    if !stillPending { releaseSettledDependents(el) }
    if let Some(onError) = &f.onError { onError(error, stillPending)? }
    Ok(())
}

/// `asyncWrite` of `handleAsync`
fn asyncWrite(f: &Rc<Flying>, value: Value, then: Option<&dyn Fn() -> R<()>>) -> R<()> {
    let el = &f.el;
    if !inFlightIs(el, &f.result) { return Ok(()) }
    // Dev: a value after a throw into this pass means the body caught it (D-42).
    if cfg!(feature = "dev") { super::dev::caughtReadFlightSettled(el, &f.result, true) }
    let holdWork = holdWorkHook.get().is_some();
    // A newer write re-runs the node. A first answer is still a produced value: it lands before the re-ask (D-22,
    // F-9). Only the verdict engine can tell.
    if el._flags.get() & REACTIVE_DIRTY != 0 && !(holdWork && el._statusFlags.get() & STATUS_UNINITIALIZED != 0) {
        return Ok(());
    }
    // A write's flush is queued: it carries this landing (#4495).
    let carried = holdWork && pendingNodes.with(|p| (0..p.len()).any(|i| p.get(i).is_some_and(|n| n._pendingValue.with(|v| v.is_some()))));
    let wasUninitialized = el._statusFlags.get() & STATUS_UNINITIALIZED;
    landStatus(el, false)?;
    // OBSERVE: an observed landing goes through `landThroughSetSignal` and reports `asyncLanded`.
    if let Some(setter) = &f.setter {
        let g = f.clone();
        let fail: FailFn = Func::from_rc(Rc::new(move |e| handleError(&g, e)));
        // False: the derive's commit threw, taken as the flight's error.
        if !setter(value, wasUninitialized, fail)? { return Ok(()) }
    } else {
        // A held node stages the answer into its hold (`setSignal`). (TS `() => value`, so a function value is not
        // taken for an updater; `WriteArg::Value` says the same.)
        setSignal(el, WriteArg::Value(value))?;
    }
    // The loading window closes when the answer is observable: at the commit if staged, so no one-frame pulse leaks
    // (#2990).
    if el._pendingValue.with(|p| p.is_none()) {
        el._loading.set(false);
        // Trim the old dependency tail once published; a staging trims at its commit (#3410).
        trimStaleDeps(el);
    }
    settlePendingSource(el, None)?;
    schedule();
    // A write's flush already queued carries this landing with the others ahead of it (F-10, D-22). Flushing now
    // would re-ask before their reactions ran (#4495).
    if then.is_some() || !carried { flush()? }
    if let Some(then) = then { then()? }
    Ok(())
}

/// `settleAutodispose` of `handleAsync`: a pending node's flight counts as an observer, so settling runs the
/// last-one-out check. Returns whether it released, so a stream stops (#2935).
fn settleAutodispose(f: &Rc<Flying>) -> bool {
    let el = &f.el;
    if el._config.get() & CONFIG_AUTO_DISPOSE != 0 && el._subs.with(|s| s.is_none()) && el._statusFlags.get() & STATUS_PENDING == 0 {
        unobserved(el);
        return true;
    }
    false
}

/// The state of one `consumeIterator`
struct Iterating {
    it: AsyncIterator,
    hadValue: Cell<bool>,
    completed: Cell<bool>,
    initialRead: Cell<bool>,
}

/// `consumeIterator` of `handleAsync`: consume an AsyncIterable as this flight's values. Live (no `owner`, called
/// inside the read): a sync first yield is stashed for the caller. Deferred (a thenable resolved to an iterable later):
/// every step writes through `asyncWrite` and close registers on `owner`. Returns whether a sync answer landed.
fn consumeIterator(f: &Rc<Flying>, source: &AsyncIterable, owner: Option<N>) -> R<bool> {
    let it = source()?;
    let st = Rc::new(Iterating { it, hadValue: Cell::new(false), completed: Cell::new(false), initialRead: Cell::new(owner.is_none()) });
    let s = st.clone();
    let close = disposable(move || {
        if s.completed.get() { return Ok(()) }
        s.completed.set(true);
        // try { it.return?.(), its rejection swallowed } catch {}
        if let Some(ret) = &s.it.r#return {
            if let Ok(Some(returned)) = ret() {
                returned.then(|_| Ok(Next::Value(())), |_| Ok(Next::Value(())));
            }
        }
        Ok(())
    });
    // (`cleanup(close, owner)`: an absent owner is `context`, the default.)
    cleanup(close.clone(), owner.or_else(|| context.get()));
    // Supersede stops the stream at once (#3122). Assigned, not chained: it replaces an earlier `onSupersede`
    // teardown, which falls back to owner cleanup.
    ext(&f.el)._flightTeardown.set(Some(close));
    let immediatelyDone = iterate(f, &st)?;
    // Later calls run from `asyncWrite`, where a rethrow would be unhandled.
    st.initialRead.set(false);
    Ok(st.hadValue.get() || immediatelyDone)
}

/// `iterateOrRelease`: release before each pull, or an unobserved stream pumps forever (#2935). A protocol throw
/// settles as this flight's error, not a rejection (#4112).
fn iterateOrRelease(f: &Rc<Flying>, st: &Rc<Iterating>) -> R<()> {
    let r = (|| { if !settleAutodispose(f) { iterate(f, st)?; } Ok(()) })();
    match r { Err(e) => handleError(f, e), Ok(()) => Ok(()) }
}

/// `iterate`: one pull; a synchronous step of the initial drain is stashed (and the drain goes on), true when it
/// ended the stream.
fn iterate(f: &Rc<Flying>, st: &Rc<Iterating>) -> R<bool> {
    let syncResult: Rc<Slot<Option<IterResult>>> = Rc::new(Slot::new(None));
    let syncError: Rc<Slot<Option<Thrown>>> = Rc::new(Slot::new(None));
    let resolved = Rc::new(Cell::new(false));
    let rejected = Rc::new(Cell::new(false));
    let isSync = Rc::new(Cell::new(true));
    // Like `for await`, accept a bare IteratorResult as a settled step.
    let step = (st.it.next)()?;
    let onOk = {
        let (f, st, syncResult, resolved, isSync) = (f.clone(), st.clone(), syncResult.clone(), resolved.clone(), isSync.clone());
        move |r: IterResult| -> R<()> {
            // Only the initial drain has a caller for the stash; later sync steps write through, or the value is
            // dropped.
            if isSync.get() && st.initialRead.get() {
                if r.done { st.completed.set(true) }
                syncResult.set(Some(r));
                resolved.set(true);
            } else if !inFlightIs(&f.el, &f.result) {
                return Ok(());
            } else if !r.done {
                st.hadValue.set(true);
                let (g, s) = (f.clone(), st.clone());
                asyncWrite(&f, r.value, Some(&move || iterateOrRelease(&g, &s)))?;
            } else {
                st.completed.set(true);
                if st.hadValue.get() {
                    schedule();
                    flush()?;
                } else {
                    asyncWrite(&f, Value::undefined(), None)?;
                }
                settleAutodispose(&f);
            }
            Ok(())
        }
    };
    let onErr = {
        let (f, st, syncError, rejected, isSync) = (f.clone(), st.clone(), syncError.clone(), rejected.clone(), isSync.clone());
        move |e: Thrown| -> R<()> {
            if isSync.get() && st.initialRead.get() {
                syncError.set(Some(e));
                rejected.set(true);
            } else if inFlightIs(&f.el, &f.result) {
                st.completed.set(true);
                handleError(&f, e)?;
                settleAutodispose(&f);
            }
            Ok(())
        }
    };
    match step {
        // `{ then: onSettle => void onSettle(step) }`: settles at once, a throw unwinding through `then`
        IterStep::Ready(r) => onOk(r)?,
        IterStep::Later(p) => { p.then(move |r| onOk(r).map(Next::Value), move |e| onErr(e).map(Next::Value)); }
    }
    isSync.set(false);
    if rejected.get() {
        st.completed.set(true);
        let e = syncError.take().unwrap();
        handleError(f, e.clone())?;
        if st.initialRead.get() { return Err(e) }
        return Ok(true);
    }
    if resolved.get() {
        let r = syncResult.get().unwrap();
        if !r.done {
            f.syncValue.set(r.value);
            st.hadValue.set(true);
            return iterate(f, st);
        }
        return Ok(true);
    }
    Ok(false)
}

/// `flattenIfIterable` of `handleAsync`: a thenable that resolves to an AsyncIterable is consumed as the stream.
/// One level: A+ `then` already collapses nested thenables.
fn flattenIfIterable(f: &Rc<Flying>, value: &Value, owner: Option<N>) -> R<bool> {
    // (The TS reads `Symbol.asyncIterator` under `untrack`: a getter may read signals. A type test runs no user code.)
    let innerIterator = if value.is::<Flight>() { match value.get::<Flight>() { Flight::Iterable(i) => Some(i), _ => None } } else { None };
    let Some(innerIterator) = innerIterator else { return Ok(false) };
    f.syncValue.set(Value::undefined());
    let live = owner.is_none();
    let landed = consumeIterator(f, &innerIterator, owner)?;
    if live { f.liveLanded.set(Some(landed)) }
    Ok(true)
}

/// Takes a computation's result: a plain value is returned as is; a flight is registered as `_inFlight` and its
/// landing, error or stream wired up; a synchronous answer is returned, else the loading value or a `NotReadyError`.
/// `setter`: a store derive's landing (`landBySetter`); `onError`: a projection telling its leaves' readers.
pub fn handleAsync(el: &N, result: Value, setter: Option<SetterFn>, onError: Option<OnErrorFn>) -> R<Value> {
    // (The TS looks up `Symbol.asyncIterator` and `then` under `untrack`, since a getter may read signals; a type test
    // runs no user code.)
    let flight = if result.is::<Flight>() { Some(result.get::<Flight>()) } else { None };
    let Some(flight) = flight else {
        if let Some(x) = el._x.get() {
            x._inFlight.set(None);
            if holdWorkHook.get().is_some() { el._config.set(el._config.get() & !CONFIG_ASYNC) }
        }
        el._loading.set(false);
        return Ok(result);
    };
    let thenable = matches!(flight, Flight::Promise(_));

    // Dev: a `sync: true` node that returns async is diagnosed; prod skips this call.
    if cfg!(feature = "dev") && el._config.get() & CONFIG_SYNC != 0 {
        let message = format!(
            "[SYNC_NODE_RECEIVED_ASYNC] A computed/effect created with `sync: true` returned {}. The value would be stored as-is and never awaited in production; remove `sync: true` to use async-aware behavior, or unwrap the value before returning.",
            if thenable { "a Promise" } else { "an AsyncIterable" });
        super::dev::emitDiagnostic("SYNC_NODE_RECEIVED_ASYNC", "lifecycle", "error", &message);
        return Err(Thrown::new(JsError(message)));
    }

    // Iterator teardown already ran in `recompute`'s supersede release (#3122). A registration path outside
    // `recompute` must release it here.
    ext(el)._inFlight.set(Some(flight.clone()));
    // Upkept only with the verdict engine (`holdWorkHook`); see `holdWork` (D-25).
    if holdWorkHook.get().is_some() { el._config.set(el._config.get() | CONFIG_ASYNC) }
    let x = el._x.get().unwrap();
    // Provenance (D-34): the question this flight answers.
    x._q.set(if question.get() != 0 { question.get() } else { MAINLINE_QUESTION });
    // The asking pass read every input, so earlier propagated pending does not describe this answer; left, it would
    // hold the node past it (#3373).
    x._pendingSources.set(None);
    // OBSERVE: `attrHooks.flightStart(el, result)`, once per flight shape.
    let f = Rc::new(Flying {
        el: el.clone(), result: flight.clone(), setter, onError, syncValue: Slot::new(Value::undefined()), liveLanded: Cell::new(None),
    });

    if let Flight::Promise(p) = &flight {
        let resolved = Rc::new(Cell::new(false));
        let rejected = Rc::new(Cell::new(false));
        let syncError: Rc<Slot<Option<Thrown>>> = Rc::new(Slot::new(None));
        let isSync = Rc::new(Cell::new(true));
        let p = if cfg!(feature = "dev") { super::dev::watchAsyncTail(el, p) } else { p.clone() };
        let onOk = {
            let (f, resolved, isSync) = (f.clone(), resolved.clone(), isSync.clone());
            move |v: Value| -> R<()> {
                if isSync.get() {
                    f.syncValue.set(v);
                    resolved.set(true);
                } else {
                    // The first yield clears pending as a resolution would. A disposed node never starts a pump. The
                    // ambient owner is gone, so close registers on `el`; a protocol throw settles as this flight's
                    // error (#4112).
                    let el = &f.el;
                    let r = (|| -> R<bool> {
                        if inFlightIs(el, &f.result) && el._flags.get() & REACTIVE_DISPOSED == 0 && flattenIfIterable(&f, &v, Some(el.clone()))? {
                            return Ok(true);
                        }
                        asyncWrite(&f, v.clone(), None)?;
                        Ok(false)
                    })();
                    match r {
                        Ok(true) => return Ok(()),
                        Ok(false) => {}
                        Err(e) => handleError(&f, e)?,
                    }
                    settleAutodispose(&f);
                }
                Ok(())
            }
        };
        let onErr = {
            let (f, rejected, syncError, isSync) = (f.clone(), rejected.clone(), syncError.clone(), isSync.clone());
            move |e: Thrown| -> R<()> {
                if isSync.get() {
                    syncError.set(Some(e));
                    rejected.set(true);
                } else {
                    handleError(&f, e)?;
                    settleAutodispose(&f);
                }
                Ok(())
            }
        };
        p.then(move |v| onOk(v).map(Next::Value), move |e| onErr(e).map(Next::Value));
        isSync.set(false);
        if rejected.get() {
            // Settle as a rejection does, then unwind so the read is not `undefined`.
            let e = syncError.take().unwrap();
            handleError(&f, e.clone())?;
            return Err(e);
        } else if !resolved.get() {
            // Not landed: the tail suspends, or a loading window serves commit #0.
            f.liveLanded.set(Some(false));
        } else if !flattenIfIterable(&f, &f.syncValue.get(), None)? {
            el._loading.set(false);
        }
    }

    if let Flight::Iterable(_) = &flight { flattenIfIterable(&f, &result, None)?; }

    if let Some(liveLanded) = f.liveLanded.get() {
        if !liveLanded {
            if el._loading.get() { return Ok(el._value.get()) }
            return Err(Thrown::traced(NotReadyError::new(context.get())));
        }
        el._loading.set(false);
    }

    // Dev: a sync answer landed a value (D-42).
    if cfg!(feature = "dev") { super::dev::caughtReadFlightSettled(el, &flight, true) }
    Ok(f.syncValue.get())
}

pub fn clearStatus(el: &N, clearUninitialized: bool) -> R<()> {
    if el._x.get().is_some_and(|x| x._pendingSources.with(|p| p.is_some())) { clearPendingSources(el) }
    if let Some(x) = el._x.get() { if x._blocked.get() == Some(true) { x._blocked.set(Some(false)) } }
    el._statusFlags.set(if clearUninitialized { 0 } else { el._statusFlags.get() & STATUS_UNINITIALIZED });
    if el._x.get().is_some_and(|x| x._error.with(|e| e.is_some())) { setPendingError(el, None, None) }
    if let Some(notify) = statusNotifierOf(el) { notify(el)? }
    Ok(())
}

/// A landing answers the node's own question: it retires the self entry, not pending its sources propagated. With
/// another source still pending the node stays pending on it (#3373, #3376); `_blocked` clears, so an input settling
/// unchanged does not ask again; `_error` moves off self.
fn landStatus(el: &N, clearUninitialized: bool) -> R<()> {
    let sources = el._x.get().and_then(|x| x._pendingSources.get());
    // `sources && (sources.delete(el), sources.size)`
    match sources.filter(|s| { s.delete(el); s.size() != 0 }) {
        Some(sources) => {
            el._x.get().unwrap()._blocked.set(Some(false));
            if clearUninitialized { el._statusFlags.set(STATUS_PENDING) }
            setPendingError(el, firstOf(&sources).as_ref(), None);
        }
        None => clearStatus(el, clearUninitialized)?,
    }
    Ok(())
}

/// Sets the node's status (an error wrapped in a `StatusError`) and tells its notifier or its dependents.
pub fn notifyStatus(el: &N, status: u32, error: Option<Thrown>) -> R<()> {
    let mut error = error;
    if status == STATUS_ERROR && !error.as_ref().is_some_and(|e| e.is::<StatusError>() || e.is::<NotReadyError>()) {
        error = Some(Thrown::traced(StatusError::new(el.clone(), error.unwrap_or_else(thrownUndefined))));
    }

    let pendingSource = if status == STATUS_PENDING { error.as_ref().and_then(notReadySource) } else { None };

    if let Some(ps) = &pendingSource {
        // A re-ask of a shown error keeps it on display (D-41).
        if el._statusFlags.get() & STATUS_ERROR != 0 { let x = el._x.get().unwrap(); x._shownError.set(x._error.get()) }
        addPendingSource(el, ps);
    } else {
        clearPendingSources(el);
    }
    // An error answering a node with no value keeps it uninitialized; a re-ask is uninitialized again; a write gives
    // it a value.
    let sf = el._statusFlags.get();
    el._statusFlags.set(status | if status == STATUS_ERROR {
        if sf & (STATUS_UNINITIALIZED | STATUS_NO_VALUE) != 0 { STATUS_NO_VALUE } else { 0 }
    } else if status == STATUS_PENDING && sf & STATUS_NO_VALUE != 0 {
        STATUS_UNINITIALIZED
    } else {
        sf & STATUS_UNINITIALIZED
    });
    // Readers park on the propagated source.
    if let Some(ps) = &pendingSource { setPendingError(el, Some(ps), error.as_ref()) } else { ext(el)._error.set(error.clone()) }

    // A guess is verdict-inert: its own flight is the hold's to wait on, not its readers' (F-9, F-11). An input
    // changed outside the guess's hold asks a new question, held with that hold (D-34, #4336); a `refresh()` does not.
    if guessing.get() && status == STATUS_PENDING && el._config.get() & CONFIG_GUESS != 0 {
        if passLane.get().is_none() {
            let t = if el._flags.get() & REACTIVE_REASK != 0 { None } else { txOf(el)._parent.get() };
            joinFuture(t.as_ref());
        }
        return Ok(());
    }

    if let Some(elNotify) = statusNotifierOf(el) {
        elNotify(el)?;
        return Ok(());
    }
    propagateStatus(el, status, error)
}

/// The dependents' half of `notifyStatus`. Also used alone for a store family's leaves, which are not the derive's
/// dependents.
pub fn propagateStatus(el: &N, status: u32, error: Option<Thrown>) -> R<()> {
    let pendingSource = if status == STATUS_PENDING { error.as_ref().and_then(notReadySource) } else { None };
    forEachDependent(el, &mut |sub, link| {
        sub._time.set(clock.get());
        // Re-derive instead of marking when a pending mark arrives on a kept-tail link (a question for the next pass,
        // #3494); the subscriber is a verdict reader or a boundary's output (D-23, D-25); it carries a staged error
        // (#4109). Not an async memo D-25 makes the hold's work: it waits and asks once, at the landing (F-9, #4397).
        let holdWork = holdWorkHook.get();
        if sub._config.get() & CONFIG_REDERIVE != 0
            || (holdWork.is_some()
                && (sub._config.get() & CONFIG_VERDICT != 0 || (pendingSource.is_some() && sub._config.get() & CONFIG_STAGED_ERROR != 0))
                && !(pendingSource.is_some() && (holdWork.as_ref().unwrap())(sub, el)))
            || (status == STATUS_PENDING && link._gen.get() != sub._depGen.get())
        {
            // A re-derived subscriber no longer waits on a settled source: retire the entry there and on its
            // dependents, or it stays pending on a source that never settles again.
            if status != STATUS_PENDING && removePendingSource(sub, el) { settlePendingSource(sub, Some(el))? }
            enqueueSub(sub);
            schedule();
            return Ok(());
        }
        // Already pending on this source: nothing re-notifies, but the re-asking write is held with the flight the
        // observer waits on (D-9).
        if let Some(ps) = &pendingSource {
            if pendingHas(sub, ps) {
                if passLane.get().is_none()
                    && sub._config.get() & (CONFIG_HELD | CONFIG_OVERRIDE) == CONFIG_HELD
                    && globalQueue()._running.get()
                    && !freshHook.get().is_some_and(|h| h(sub, Some(&Value::with_eq(ps._time.get() == clock.get()))) != 0)
                {
                    joinFuture(Some(&txOf(sub)));
                }
                return Ok(());
            }
        }
        if pendingSource.is_some()
            || (status != STATUS_PENDING
                && (!sameError(&sub._x.get().and_then(|x| x._error.get()), &error)
                    || sub._x.get().is_some_and(|x| x._pendingSources.with(|p| p.is_some()))))
        {
            // Queued for the commit sweep, with the lane when the pass is lane work.
            match (laneStageHook.get(), passLane.get()) {
                (Some(stage), Some(lane)) => { stage(sub, &lane, true, &LaneErrored::Node(el.clone())); }
                _ => {
                    queuePendingNode(sub);
                    // Pending enters a held memo's hold without re-running it, so the write that started the flight
                    // is held with it (D-9). A render effect's membership is its pass's.
                    if status == STATUS_PENDING && sub._config.get() & (CONFIG_HELD | CONFIG_OVERRIDE) == CONFIG_HELD && sub._type.get() == 0 {
                        // A hold waiting only on re-asks holds nothing new (D-34, F-9): the memo leaves it and
                        // publishes with the write's frame. Only guesses can keep such a hold open (#4828).
                        if guessing.get() && sub._statusFlags.get() & STATUS_PENDING != 0 && reasks(sub, None) { unhold(sub) }
                        else { joinFuture(Some(&txOf(sub))) }
                    }
                }
            }
            notifyStatus(sub, status, error.clone())?;
            // A derived store's derive is marked, not re-run: its family walks the leaves.
            if let Some(f) = sub._fam.get() { if let Some(st) = f.st.get() { st(&f, status, error.clone())? } }
        }
        Ok(())
    })
}
