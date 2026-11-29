//! Port of `src/core/core.ts`: the owner/tracking context, reads, writes, computations.
#![allow(dead_code)]
use super::constants::*;
use super::copies::{checkForeignRead, enterCopy, exitCopy};
use super::dev;
use super::error::{JsError, NotReadyError};
use super::graph::{clearDeps, deferReleases, deferredReleases, dormantNodes, link, trimStaleDeps};
use super::heap::{deleteFromHeap, enqueueSub, insertIntoHeap, insertIntoHeapHeight, liftOwned, markHeap, markNode};
use super::owner::{disposeChildren, inheritId, linkChild, markDisposal};
use super::r#async::{
    clearInFlight, clearStatus, handleAsync, notifyStatus, parkLoadingWindow, releaseFlightTeardown,
    releaseIfSettledUnobserved, retryReaches, settleErroredDependents, settlePendingSource, stageError, Flight,
};
use super::scheduler::*;
use super::types::{ComputeFn, Disposable, Disposal, EqualsFn, Node, NodeExtension, NodeOptions, WriteArg, L, N};
use super::{Global, R};
use port::{Array, Func, Obj, Set, Slot, Thrown, Value};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

// ---- representations of TypeScript unions used by this file

/// `string | false`: `None` is `false`
pub type StrictRead = Option<String>;
/// `effectFn: (val: T, prev: T | undefined) => void | (() => void)`
pub type EffectFn = Func<dyn Fn(Value, Value) -> R<Option<Disposable>>>;
/// `errorFn: (err: unknown, cleanup: () => void) => void | (() => void)`
pub type ErrorFn = Func<dyn Fn(Thrown, Disposable) -> R<Option<Disposable>>>;
/// `(this: any) => void`, called as `notify.call(el)`
pub type StatusNotify = Func<dyn Fn(&N) -> R<()>>;
/// `(el, c: Computed | null) => unknown`: the verdict windows' read
pub type VerdictFn = Func<dyn Fn(&N, Option<&N>) -> R<Value>>;
/// `node?: object` of `writeHook`: a signal or computation (`setSignal`), or a store proxy (store.rs `storeSetter`)
#[derive(Clone, Copy)]
pub enum WriteSubject<'a> { Node(&'a N), Store(&'a port::Object) }
/// `(node?: object) => void`
pub type WriteHook = Func<dyn Fn(Option<WriteSubject<'_>>) -> R<()>>;

/// constants.ts `EVENT_HANDLER_READ` (ported where it is used)
pub const EVENT_HANDLER_READ: &str = "an event handler expression";
/// constants.ts `NO_SNAPSHOT`: a snapshot of `undefined` (`_snapshotValue: None` is no snapshot)
#[derive(Clone, Copy, Debug)]
pub struct NoSnapshot;
#[cfg(not(limonite))]
impl port::Trace for NoSnapshot { fn is_type_tracked() -> bool { false } }

// ---- small helpers for the bit tests (`a & b` is truthy)
#[inline] fn hasC(n: &N, b: u32) -> bool { (n._config.get() & b) != 0 }
#[inline] fn hasF(n: &N, b: u32) -> bool { (n._flags.get() & b) != 0 }
#[inline] fn hasS(n: &N, b: u32) -> bool { (n._statusFlags.get() & b) != 0 }
#[inline] fn orC(n: &N, b: u32) { n._config.set(n._config.get() | b) }
#[inline] fn orF(n: &N, b: u32) { n._flags.set(n._flags.get() | b) }
#[inline] fn offC(n: &N, b: u32) { n._config.set(n._config.get() & !b) }
/// `throw el._x?._error` (a missing error throws `undefined`)
fn errorOf(el: &N) -> Thrown {
    el._x.get().and_then(|x| x._error.get()).unwrap_or_else(|| Thrown::new(Value::undefined()))
}
/// A staged error lives in `_pendingValue` (CONFIG_STAGED_ERROR) as `Value::new(thrown)`
pub fn thrownOf(v: Value) -> Thrown { if v.is::<Thrown>() { v.get::<Thrown>() } else { Thrown::traced(v) } }
fn sameFlight(a: &Option<Flight>, b: &Option<Flight>) -> bool {
    match (a, b) { (None, None) => true, (Some(a), Some(b)) => a.same(b), _ => false }
}
/// `===` on the dev tier's events (`None` is `null`)
fn sameEvent(a: &Option<Value>, b: &Option<Value>) -> bool {
    match (a, b) { (None, None) => true, (Some(x), Some(y)) => x.strict_eq(y), _ => false }
}
/// `e === ANY_EVENT`
fn isAnyEvent(e: &Option<Value>) -> bool { e.as_ref().is_some_and(|v| v.same(&ANY_EVENT())) }
fn truthyLabel(s: &StrictRead) -> bool { s.as_ref().is_some_and(|s| !s.is_empty()) }
/// a `held?: unknown` argument for `freshHook`: `None` when falsy
fn heldArg(n: u32) -> Option<Value> { (n != 0).then(|| Value::with_eq(n)) }

// ---- module load: `init`

port::thread_local! { static INITIALIZED: Cell<bool> = const { Cell::new(false) }; }
/// `import "./lanes.js"` for its install: natively a call. In the JS output the call is kept only when the program
/// uses something else of that module, as a bundler keeps a module (limonite `js:weak`).
macro_rules! imported {
    ($f:path) => {{
        #[cfg(limonite)]
        unsafe { weak($f) }
        #[cfg(not(limonite))]
        $f()
    }};
}
#[cfg(limonite)]
#[allow(improper_ctypes)]
unsafe extern "C" {
    #[link_name = "js:weak"]
    fn weak(f: fn());
}
/// The TypeScript's module-evaluation code, run once: each core module's `install()` (effect, lanes, guesses,
/// verdict).
pub fn init() {
    if INITIALIZED.get() { return }
    INITIALIZED.set(true);
    // `GlobalQueue._update = ..` and `GlobalQueue._dispose = disposeChildren`: the scheduler calls
    // `GlobalQueue_update` and owner.rs `disposeChildren` directly.
    super::effect::install();
    // lanes, guesses and verdict are optional in Solid's own bundles: `sideEffects: false`, so a bundler keeps
    // lanes.js only when something imports from it (`createOptimistic`, verdict.ts), verdict.js only for
    // `isPending`/`latest`; a program with no optimism carries none of it. The JS output does the same (`imported!`).
    imported!(super::lanes::install);
    imported!(super::guesses::install);
    imported!(super::verdict::install);
    // (The store modules install themselves when first used, as importing them does in JS: `createStore`,
    // `createProjection`, `createOptimisticStore`. Installing them here would put all of stores in every app's bundle.)
}

// ---- module-level statements

/// `GlobalQueue._update` (runHeap's visit): a tracked effect's heap visit is its empty compute phase, then the
/// user queue, so the run is ordered after the commit (#3291).
pub fn GlobalQueue_update(el: &N) -> R<()> {
    if el._type.get() == EFFECT_TRACKED {
        deleteFromHeap(el, &dirtyQueue());
        el._modified.set(true);
        let run = el._run.get();
        globalQueue().enqueue(EFFECT_USER, Func::from_rc(Rc::new(move |_: u32| match &run { Some(r) => r(), None => Ok(()) })), None);
    }
    // A zombie's fate is the seam's; it runs now only for its lane's re-staging (#3463).
    else if hasF(el, REACTIVE_ZOMBIE) && !hasF(el, REACTIVE_LANE_DIRTY) { deferZombie(el) }
    // A lane frame member follows mainline writes only (#3698, #4137).
    else if laneStageHook.get().is_some() && hasF(el, REACTIVE_ZOMBIE) && laneFrameMember(el) {
        deleteFromHeap(el, &dirtyQueue());
        el._flags.set(el._flags.get() & !(REACTIVE_DIRTY | REACTIVE_CHECK | REACTIVE_LANE_DIRTY));
    }
    // A reader whose frame flight the seam parked adopts it at its turn (verdict.ts `adoptParked`, D-25, F-9).
    else if !(laneAdoptHook.get().is_some_and(|h| el._x.get().is_some_and(|x| x._parked.with(|p| p.is_some())) && h(el, Some(1)))) {
        recompute(el, false)?
    }
    Ok(())
}
/// The nearest non-zombie owner carries a lane's value or, an effect, is listed in a lane.
fn laneFrameMember(el: &N) -> bool {
    let mut o = el._parent.get().expect("laneFrameMember: a zombie has an owner");
    while hasF(&o, REACTIVE_ZOMBIE) { o = o._parent.get().expect("laneFrameMember: a zombie has an owner") }
    (o._config.get() & (CONFIG_OVERRIDE | CONFIG_GUESS)) == CONFIG_OVERRIDE
        || (o._type.get() != 0 && o._x.get().and_then(|x| x._transaction.get()).is_some_and(|t| t._lane.get()))
}
// `GlobalQueue._dispose = disposeChildren`: the scheduler calls owner.rs `disposeChildren` directly.

pub const PRIMITIVE_IN_FORBIDDEN_SCOPE_MESSAGE: &str =
    "[PRIMITIVE_IN_FORBIDDEN_SCOPE] Cannot create reactive primitives inside createTrackedEffect or owner-backed onSettled";
pub const PRIMITIVE_IN_EFFECT_CALLBACK_MESSAGE: &str = concat!(
    "[PRIMITIVE_IN_EFFECT_CALLBACK] Cannot create a memo, effect or root with no owner inside an effect callback. The effect ",
    "phase runs with no ambient owner, so a computation created here belongs to nobody: it is never disposed and never held. ",
    "Create it in the compute (a flow component owns its children), or parent it explicitly with runWithOwner."
);
pub const PRIMITIVE_IN_REF_CALLBACK_MESSAGE: &str = concat!(
    "[PRIMITIVE_IN_EFFECT_CALLBACK] Cannot create a memo, effect or root inside a ref callback. A ref callback runs like ",
    "a render effect's callback; create it in the factory that returns the ref (the component body)."
);
/// Dev: a computed or root created ownerless in an effect callback is outside every owner and hold; throws.
pub fn assertNotInEffectCallback() -> R<()> {
    if inEffectCallback.get()
        && context.get() == effectCallbackOwner.get()
        && (isAnyEvent(&effectCallbackEvent.get()) || sameEvent(&dispatchingEvent(), &effectCallbackEvent.get()))
    {
        let message = if context.get().is_some() { PRIMITIVE_IN_REF_CALLBACK_MESSAGE } else { PRIMITIVE_IN_EFFECT_CALLBACK_MESSAGE };
        dev::emitDiagnostic("PRIMITIVE_IN_EFFECT_CALLBACK", "lifecycle", "error", message);
        return Err(Thrown::new(JsError(message.into())));
    }
    Ok(())
}
pub const REACTIVE_WRITE_IN_OWNED_SCOPE_SIGNAL_MESSAGE: &str = concat!(
    "[REACTIVE_WRITE_IN_OWNED_SCOPE] Writing to reactive state inside an owned scope (component, computation) is not allowed. ",
    "Move the write outside or set the `ownedWrite` option if this is intentional."
);
pub const REACTIVE_WRITE_IN_OWNED_SCOPE_REFRESH_MESSAGE: &str = concat!(
    "[REACTIVE_WRITE_IN_OWNED_SCOPE] Calling refresh() inside an owned scope (component, computation) is not allowed. ",
    "Move the invalidation outside pure computation."
);

port::thread_local! {
    pub static tracking: Cell<bool> = const { Cell::new(false) };
    pub static stale: Cell<bool> = const { Cell::new(false) };
    pub static context: Slot<Option<N>> = const { Slot::new(None) };
    pub static snapshotCaptureActive: Cell<bool> = const { Cell::new(false) };
    /// The lane at the root of the running chain of first passes, inherited by every first pass under it (#4166).
    /// `Transaction | null | false | undefined`: only its truthiness and identity are read, so every falsy is `None`.
    pub static laneRoot: Slot<Option<Tx>> = const { Slot::new(None) };
    pub static snapshotSources: Slot<Option<Set<N>>> = const { Slot::new(None) };
}
/// @internal verdict-module glue
pub fn setContextInternal(v: Option<N>) { context.set(v) }

fn ownerInSnapshotScope(owner: Option<N>) -> bool {
    let mut owner = owner;
    while let Some(o) = owner {
        if o._snapshotScope.get() { return true }
        owner = o._parent.get();
    }
    false
}

pub fn setSnapshotCapture(active: bool) {
    snapshotCaptureActive.set(active);
    if active && snapshotSources.get().is_none() { snapshotSources.set(Some(Set::new())) }
}

/// Mark `owner` a snapshot scope (readers under it serve each source's value from when hydration began). With
/// `served` (`Some`: the argument was given), `owner` is a hydrated computed and `served` becomes its snapshot if none.
pub fn markSnapshotScope(owner: &N, served: Option<Value>) {
    match served {
        None => owner._snapshotScope.set(true),
        Some(served) => {
            if snapshotCaptureActive.get() && owner._x.get().map_or(true, |x| x._snapshotValue.with(|s| s.is_none())) {
                takeSnapshot(owner, served)
            }
        }
    }
}

pub fn releaseSnapshotScope(owner: &N) {
    owner._snapshotScope.set(false);
    releaseSubtree(owner);
    schedule();
}

fn releaseSubtree(owner: &N) {
    let mut child = owner._firstChild.get();
    while let Some(ch) = child {
        if ch._snapshotScope.get() {
            child = ch._nextSibling.get();
            continue;
        }
        if ch.is_computed() {
            let comp = &ch;
            offC(comp, CONFIG_IN_SNAPSHOT_SCOPE);
            if hasF(comp, REACTIVE_SNAPSHOT_STALE) {
                comp._flags.set(comp._flags.get() & !REACTIVE_SNAPSHOT_STALE);
                orF(comp, REACTIVE_DIRTY);
                let dq = dirtyQueue();
                if dq._min.get() > comp._height.get() { dq._min.set(comp._height.get()) }
                insertIntoHeap(comp, &dq);
            }
        }
        releaseSubtree(&ch);
        child = ch._nextSibling.get();
    }
}

pub fn clearSnapshots() {
    if let Some(sources) = snapshotSources.get() {
        sources.for_each(|source| {
            // Assign, never `delete`.
            if let Some(x) = source._x.get() { x._snapshotValue.set(None) }
        });
        snapshotSources.set(None);
    }
    snapshotCaptureActive.set(false);
}

/// Runs a computation's pass (`create`: its first). Calls `_fn` (user code).
pub fn recompute(el: &N, create: bool) -> R<()> {
    // Any recompute can clean a marked subscriber: invalidate the skip (§12d).
    bumpNotifyEpoch();
    let isEffect = el._type.get();
    let mut released: Option<Array<N>> = None;
    // NOT_PENDING: `None`
    let mut superseded: Option<Value> = None;
    // Lanes: a pass is seated by its node; a first pass takes its creator's lane, except under a verdict lane
    // (D-25, #3851). Restored at the end.
    let prevLane = passLane.get();
    // The mount a first pass belongs to, inherited from its creator (#4166).
    let prevMount = laneRoot.get();
    let mount = laneStageHook.get().is_some() && {
        let r = if create { prevLane.clone().or_else(|| prevMount.clone()) } else { None };
        laneRoot.set(r.clone());
        r.is_some()
    };
    // The seam's re-derive runs with its parked flight current; a later pass asks its own question (D-25).
    if let Some(adopt) = laneAdoptHook.get() { if !create { if let Some(x) = el._x.get() {
        let ask = match x._parked.get() {
            Some(p) => {
                let isCurrent = matches!(x._inFlight.get(), Some(Flight::Promise(q)) if q.same(&p));
                !isCurrent && { x._parked.set(None); true }
            }
            None => hasC(el, CONFIG_OVERRIDE) && !hasF(el, REACTIVE_LANE_DIRTY),
        };
        if ask { adopt(el, Some(2)); }
    } } }
    // TEST: shadowOwnLane (the shadow seat's own lane).
    if laneStageHook.get().is_some() {
        let cp = if create { creatorPass(context.get().as_ref()) } else { None };
        let cf = cp.as_ref().map_or(0, |c| c._flags.get());
        // A first pass under a pass that probed is the mount the probe gates (D-25, S-46, S-58, #4806).
        if (cf & REACTIVE_PROBED) != 0
            || cp.as_ref().is_some_and(|cp| {
                (hasC(cp, CONFIG_MOUNT_AHEAD) && hasS(cp, STATUS_UNINITIALIZED))
                    || (cp._type.get() == EFFECT_RENDER
                        && cp._depsTail.with(|t| t.is_some())
                        && hasDep(cp, &|d| hasC(d, CONFIG_VERDICT), cp._depsTail.get().as_ref()))
            })
        {
            orC(el, CONFIG_MOUNT_AHEAD)
        }
        let own = el._x.get().and_then(|x| x._transaction.get()).filter(|t| t._lane.get());
        setPassLane(
            if (hasF(el, REACTIVE_LANE_DIRTY) || (el._config.get() & (CONFIG_OVERRIDE | CONFIG_GUESS)) == CONFIG_OVERRIDE) && own.is_some() {
                own
            }
            // Loose `!=`: false with no creator lane.
            else if prevLane.as_ref().is_some_and(|l| l._parent.get().and_then(|p| p._verdict.get()).as_ref() != Some(l))
                && (cf & REACTIVE_RECOMPUTING_DEPS) != 0
            {
                prevLane.clone()
            } else {
                None
            },
        );
    }
    // OBSERVE: `_devWindows` reset and `attrHooks.recomputeStart`.
    // An error a pass staged, which this pass replaces.
    let replaced = el._config.get() & CONFIG_STAGED_ERROR;
    let mut linked = false;
    if !create {
        deleteFromHeap(el, &dirtyQueue());
        // A pending flight is the hold's own work (#3884), and so is a held async memo's re-run with no window of
        // its own (D-25, `holdWork`): clear the verdict posture before the flight is superseded.
        if laneStageHook.get().is_some()
            && isEffect == 0
            && (hasS(el, STATUS_PENDING)
                || (el._config.get() & (CONFIG_ASYNC | CONFIG_OWN_PROBE | CONFIG_HELD)) == (CONFIG_ASYNC | CONFIG_HELD))
        {
            offC(el, CONFIG_VERDICT)
        }
        if let Some(x) = el._x.get() {
            x._inFlight.set(None);
            // Supersede kills an iterator flight (#3122).
            releaseFlightTeardown(el)?;
        }
        // A pass over a held derivation joins its hold (D-1). Not a render effect or boundary structure (#4283). A
        // frame born into the hold keeps staging (#4010).
        if hasC(el, CONFIG_HELD) {
            let tx = txOf(el);
            // Under a blocked lane the frame joins nothing (#3460); a lagging re-pass joins nothing (D-40). A verdict
            // reader born into the hold is its own work (D-25, D-12, #4467). `EFFECT_RENDER << 23` is CONFIG_FRAME.
            if tx._lane.get() || hasC(el, CONFIG_LAGS) {
            } else if !hasC(el, CONFIG_VERDICT | (EFFECT_RENDER << 23))
                || (observeFlightHook.get().is_some() && !hasC(el, EFFECT_RENDER << 23) && bornInto(el, &tx))
            {
                let held = heldArg(el._statusFlags.get() & STATUS_UNINITIALIZED);
                joinPassTx(&tx, freshHook.get().is_some_and(|h| h(el, held.as_ref()) != 0));
            } else if Some(&tx) != flushTransaction.get().as_ref()
                && !(hasS(el, STATUS_UNINITIALIZED) || hasC(el, CONFIG_HELD_FRAME))
            {
                // Published mainline, the frame is replaced on the spot (#3404); readers of the superseded staging
                // re-derive even if the value is unchanged (#4378).
                superseded = el._pendingValue.get();
                if superseded.is_some() { insertSubs(el) }
                el._pendingValue.set(None);
                offC(el, CONFIG_HELD);
            }
        }
        // Children of a pass still awaiting its commit were never shown and die now; otherwise they are the frame
        // and park until this pass commits.
        if isEffect == EFFECT_TRACKED || hasC(el, CONFIG_STAGED) {
            // Lazy nodes only those children read release at this pass's end unless re-read (#4142).
            let prev = deferredReleases.get();
            let r = Array::new();
            released = Some(r.clone());
            deferReleases(Some(r));
            disposeChildren(el, false, false);
            deferReleases(prev);
        } else if el._firstChild.with(|c| c.is_some()) || el._disposal.with(|d| !matches!(d, Disposal::None)) {
            parkChildren(el)
        }
        // This pass replaces a staged error (D-41, #4109, #4145). `linked`: the pass had sources.
        if let Some(ph) = passHook.get() {
            linked = el._deps.with(|d| d.is_some());
            if let Some(x) = el._x.get() {
                if hasC(el, CONFIG_STAGED_ERROR) || x._aheadError.with(|e| e.is_some()) { ph(el, false); }
            }
        }
        if hasC(el, CONFIG_STAGED_ERROR) {
            el._pendingValue.set(None);
            el._config.set(el._config.get() ^ CONFIG_STAGED_ERROR);
        }
        if cfg!(feature = "dev") { dev::clearSignals(el) }
    }

    let wasUninitialized = el._statusFlags.get() & STATUS_UNINITIALIZED;
    // Capture error and pending before the compute clears them.
    let outgoingError: Option<Thrown> = if hasS(el, STATUS_ERROR) { el._x.get().and_then(|x| x._error.get()) } else { None };
    let wasPending = hasS(el, STATUS_PENDING);
    let outgoingPendingSources: Option<Set<N>> = if wasPending { el._x.get().and_then(|x| x._pendingSources.get()) } else { None };
    // A node whose own flight parked dependents, superseded and settled synchronously here, settles them (#3181).
    let wasPendingSource = el._x.get().and_then(|x| x._pendingSources.get()).is_some_and(|s| s.has(el));
    // This pass's error is staged, not published (D-41).
    let mut stagedErr = false;
    // A `refresh()` is quiet unless the question in flight is new (F-9), or a guess's new question is still held
    // (#4336). A held user write is not an answer (D-34, #4887, #4888).
    let mut reask = hasF(el, REACTIVE_REASK)
        && !el._x.get().is_some_and(|x| {
            !x._reask.get()
                && (hasS(el, STATUS_PENDING)
                    || (el._pendingValue.with(|p| p.is_some()) && !x._revert.get() && !hasF(el, REACTIVE_MANUAL_WRITE)))
        });

    // TEST: shadowSeatOpen.
    let oldcontext = context.get();
    context.set(Some(el.clone()));
    el._depsTail.set(None);
    el._depGen.set(el._depGen.get() + 1);
    // REACTIVE_ZOMBIE is position, so every per-pass wipe keeps it (#3543). A release found while queued is this
    // pass's tail's (#4474).
    let releaseAfter = el._flags.get() & REACTIVE_RELEASE_AFTER;
    el._flags.set(REACTIVE_RECOMPUTING_DEPS | (el._flags.get() & (REACTIVE_ZOMBIE | REACTIVE_REASK)));
    el._time.set(clock.get());
    // The previous value: the staging, else the committed value.
    let mut value = el._pendingValue.get().unwrap_or_else(|| el._value.get());
    let oldHeight = el._height.get();
    let missedWake;
    // Whether this pass read the future, or for a lane's mount, this flush's staging (#3851, #4166).
    let joined;
    let prevTracking = tracking.get();
    let mut prevStrictRead: StrictRead = None;
    let mut prevStrictPending: StrictRead = None;
    if cfg!(feature = "dev") {
        prevStrictRead = strictRead.get();
        prevStrictPending = strictPending.get();
        strictRead.set(None);
        strictPending.set(None);
    }
    let prevCopy = if cfg!(feature = "dev") { enterCopy() } else { None };
    tracking.set(true);
    let isStaleEffect = isEffect != 0 && isEffect != EFFECT_USER;
    let prevStale = stale.get();
    if isStaleEffect { stale.set(true) }
    // Dev: only this pass's body is judged (D-42).
    if cfg!(feature = "dev") { dev::clearThrownRead(el) }
    let tried: R<()> = (|| {
        let f = el._fn.get().expect("recompute: a computation has `_fn`");
        // The sync fast arm is prod-only, so dev checks sync nodes too (D-42).
        if !cfg!(feature = "dev") && hasC(el, CONFIG_SYNC) {
            value = f(Some(value.clone()))?;
            if let Some(x) = el._x.get() { x._inFlight.set(None) }
            el._loading.set(false);
        } else {
            // A projection self-registers its flight; its undefined return is not an answer.
            let prevInFlight = el._x.get().and_then(|x| x._inFlight.get());
            let fnResult = f(Some(value.clone()))?;
            let isAsyncResult = fnResult.is::<Flight>();
            let nowInFlight = el._x.get().and_then(|x| x._inFlight.get());
            let selfRegistered = !sameFlight(&nowInFlight, &prevInFlight);
            // Dev: a body that returned after a read threw into it caught the throw, unless it returned the flight
            // the throw became (D-42).
            if cfg!(feature = "dev") {
                let result = if selfRegistered { nowInFlight.map_or_else(Value::undefined, Value::new) } else { fnResult.clone() };
                dev::checkCaughtRead(el, &result);
            }
            value = if selfRegistered || !isAsyncResult { fnResult } else { handleAsync(el, fnResult, None, None)? };
            if !selfRegistered && !isAsyncResult {
                if let Some(x) = el._x.get() {
                    x._inFlight.set(None);
                    if holdWorkHook.get().is_some() { offC(el, CONFIG_ASYNC) }
                }
                // A sync return is the first real answer.
                el._loading.set(false);
            }
        }
        // No `_x` means no status to clear. Lane work served the committed value of a flight in the air keeps its
        // pending (F-4, #4862).
        if (el._statusFlags.get() != 0 || el._x.with(|x| x.is_some()))
            && !(hasS(el, STATUS_PENDING) && match laneServedHook.get() { Some(h) => h(el, None, true)?, None => false })
        {
            clearStatus(el, create)?;
        }
        Ok(())
    })();
    let caught: R<()> = match tried {
        Ok(()) => Ok(()),
        Err(e) => (|| {
            let notReady = e.is::<NotReadyError>();
            // An error or a loading window's unready read answers: no flight is its own (D-25, `holdWork`).
            if holdWorkHook.get().is_some() && (!notReady || el._loading.get()) { offC(el, CONFIG_ASYNC) }
            if notReady && el._loading.get() {
                // Loading window: register for the source's settle with no visible pending.
                parkLoadingWindow(el, &e);
            } else {
                // A held pass, or one that read this flush's staging, stages its error (D-41).
                if notReady || { stagedErr = stageError(el, &e, true)?; !stagedErr } {
                    if notReady { ext(el)._blocked.set(Some(true)) }
                    notifyStatus(el, if notReady { STATUS_PENDING } else { STATUS_ERROR }, Some(e.clone()))?;
                    // If no new flight re-owned self, retire the superseded flight's copies.
                    if notReady && wasPendingSource && el._x.get().map_or(true, |x| x._inFlight.with(|f| f.is_none())) {
                        settlePendingSource(el, None)?;
                    }
                }
                // A re-park drops sources this pass no longer reaches, from dependents that reached them only
                // through here (#3456, #4541).
                if notReady || stagedErr { if let Some(ops) = &outgoingPendingSources {
                    let mut res: R<()> = Ok(());
                    ops.for_each(|source| {
                        if res.is_err() { return }
                        if !source.same(el)
                            && !(el._x.get().and_then(|x| x._pendingSources.get()).is_some_and(|s| s.has(&source))
                                && (hasS(&source, STATUS_PENDING) || retryReaches(el, &source)))
                        {
                            res = settlePendingSource(el, Some(&source));
                        }
                    });
                    res?;
                } }
            }
            Ok(())
        })(),
    };
    // finally
    tracking.set(prevTracking);
    if laneStageHook.get().is_some() { laneRoot.set(prevMount) }
    if cfg!(feature = "dev") {
        strictRead.set(prevStrictRead);
        strictPending.set(prevStrictPending);
        exitCopy(prevCopy);
    }
    if isStaleEffect { stale.set(prevStale) }
    // Consume the missed-wake latch (#3037).
    missedWake = hasF(el, REACTIVE_MISSED_WAKE);
    // A mount's staged read joins it, except a nested derivation left pending (F-3, #4203, #4340).
    joined = hasF(
        el,
        if mount {
            if prevLane.is_some() || isEffect != 0 || !hasS(el, STATUS_PENDING) { REACTIVE_JOINED | REACTIVE_STAGED_READ } else { 0 }
        } else {
            REACTIVE_JOINED
        },
    );
    // TEST: shadowSeatClose.
    // A verdict reader is one only while it probes or reads a memo that does (D-25).
    if observeFlightHook.get().is_some() {
        let f = el._flags.get();
        el._config.set(
            (el._config.get() & !(CONFIG_VERDICT | CONFIG_OWN_PROBE | CONFIG_AHEAD))
                | (f & REACTIVE_PROBED)
                | ((f & REACTIVE_WINDOW) << 9)
                | ((f & REACTIVE_AHEAD) << 11),
        );
    }
    // REACTIVE_DISPOSED survives: the pass may have disposed its own owner (#3621).
    el._flags.set(
        (el._flags.get()
            & (REACTIVE_ZOMBIE
                | REACTIVE_DISPOSED
                | REACTIVE_FRAME_READ
                | REACTIVE_STAGED_READ
                | REACTIVE_LANE_READ
                | REACTIVE_SCREEN_READ
                | REACTIVE_PROBE_UNANSWERED))
            | (if create { el._flags.get() & REACTIVE_SNAPSHOT_STALE } else { 0 }),
    );
    context.set(oldcontext.clone());
    if let Some(r) = &released { r.for_each(|node| releaseIfSettledUnobserved(&node)) }
    // A pending pass on a `refresh()`, or one that read only committed values, is a quiet re-ask (F-9).
    if linked && !reask && hasS(el, STATUS_PENDING) { reask = passHook.get().is_some_and(|h| h(el, true)) }
    if let Some(x) = el._x.get() { x._reask.set(reask && hasS(el, STATUS_PENDING)) }
    caught?;

    // A node that died during its own pass is void (#3024, #3621).
    if hasF(el, REACTIVE_DISPOSED) {
        clearDeps(el);
        clearInFlight(el);
        if laneStageHook.get().is_some() { setPassLane(prevLane) }
        return Ok(());
    }
    // The lane this pass is work of; a pass that read none of the lane's world has left it.
    let mut lane: Option<Tx> = if laneStageHook.get().is_none() { None } else { passLane.get() };
    let errored = el._x.get().is_some_and(|x| x._error.with(|e| e.is_some())) || stagedErr;
    if let Some(stage) = laneStageHook.get() { if let Some(l) = lane.clone() {
        if stage(el, &l, create, &(if errored { LaneErrored::True } else { LaneErrored::False })) { setPassLane(Some(l)) } else { lane = None }
    } }

    if !errored {
        // OBSERVE: HUGE_FAN_IN counts the validated prefix of `_deps` (noteFanIn).
        // INV-11 (#3330): compare against the slot this run publishes to.
        let unstaged = el._pendingValue.with(|p| p.is_none());
        let compareValue = el._pendingValue.get().unwrap_or_else(|| el._value.get());
        // A throwing comparator is contained in `isSame` (#2837, #4111). Replacing a staged error is a new answer
        // (D-41, #4403).
        let tx = flushTransaction.get().or_else(|| passTx.get());
        let valueChanged = (unstaged && wasUninitialized != 0 && isEffect == 0)
            || el._x.get().is_some_and(|x| x._shownError.with(|e| e.is_some()))
            // In a flush that joined a hold, a recovery to the last good value is a change of answer (D-41, S-53).
            || (outgoingError.is_some() && tx.is_some())
            || replaced != 0
            // Lane work on a node a held pass created has no screen (F-11, #3835).
            || (lane.is_some() && el._parent.get().is_some_and(|p| hasC(&p, CONFIG_HELD)))
            || !isSame(el, &compareValue, &value)?;

        // OBSERVE: a committed derived change becomes a cause for this node's subscribers.

        // Effects use `_equals: false`; flag and enqueue here. `!create`: `effect()` runs the first pass itself.
        if isEffect != 0
            && valueChanged
            // A stale lane reader that computed what it last applied owes no run.
            && !(hasF(el, REACTIVE_SCREEN_READ) && !el._modified.get() && el._prevValue.get().object_is(&value))
            // A re-staging pass owes no run: the commit replays the effect (#3802).
            && unstaged
        {
            el._modified.set(el._x.get().map_or(true, |x| x._error.with(|e| e.is_none())));
            // One bound runner per effect (#4557).
            if !create {
                let run = match el._boundRunEffect.get() {
                    Some(r) => r,
                    None => {
                        // `GlobalQueue._runEffect.bind(null, el)`: effect.rs `runEffect` (traced: it holds the effect)
                        let r: Func<dyn Fn(u32) -> R<()>> = Func::traced(el.clone(), super::effect::runEffect);
                        el._boundRunEffect.set(Some(r.clone()));
                        r
                    }
                };
                globalQueue().enqueue(isEffect, run, Some(lane.clone()));
            }
        }

        // A guess's own pass from the frame is its truth (F-11, D-34). Hook first.
        let outcome = match laneOutcomeHook.get() {
            Some(h) if !create && lane.is_none() && hasC(el, CONFIG_GUESS) => h(el, &value, errored)?,
            _ => false,
        };
        if outcome {
        } else if errored {
            // Comparator threw: the error's propagation owns notification.
        } else if valueChanged {
            // A first pass is born held when the flush has joined a hold and the pass read a held node, or a verdict
            // lane's mount read this flush's staging (#3851), or a held pass created it (D-1).
            if let Some(l) = &lane {
                // Lane work stages for the lane's next seam. An effect born held re-stages.
                if isEffect != 0 && el._pendingValue.with(|p| p.is_none()) { el._value.set(value.clone()) }
                else { el._pendingValue.set(Some(value.clone())) }
                // A derivation born in the lane has no committed value until the lane lands; not an effect (#4871).
                if create && isEffect == 0 { el._statusFlags.set(el._statusFlags.get() | STATUS_UNINITIALIZED) }
                let _ = l;
            } else if if create {
                !(tx.is_some() && (joined || (creatorPass(oldcontext.as_ref()).map_or(0, |c| c._flags.get()) & REACTIVE_JOINED) != 0))
            } else {
                isEffect != 0 && el._pendingValue.with(|p| p.is_none())
            } {
                // A first pass or an effect publishes directly. A memo stages even in a quiet world (#3009).
                el._value.set(value.clone());
            } else {
                el._pendingValue.set(Some(value.clone()));
                // A staged recovery keeps the error on display until it commits (D-41).
                if let Some(oe) = &outgoingError { ext(el)._shownError.set(Some(oe.clone())) }
                // Born held: a read of it this tick is a read of the hold's world.
                if create {
                    holdNode(el, tx.as_ref().expect("born held: a transaction"));
                    // No committed value until the landing (F-9).
                    el._statusFlags.set(el._statusFlags.get() | STATUS_UNINITIALIZED);
                    // A boundary that has not shown content catches it (#3540), unless the mount is part of the
                    // hold itself (D-12).
                    if let Some(h) = freshHook.get() {
                        let held = if !mount { flushTransaction.get().map(Value::with_eq) } else { None };
                        h(el, held.as_ref());
                    }
                }
                // TEST: devTrackHeldPending.
            }
            // Lane work notifies its members as lane work (`laneDirty`).
            if el._subs.with(|s| s.is_some()) {
                match &lane { Some(l) => laneDirty(el, l), None => insertSubs(el) }
            }
        } else if el._height.get() != oldHeight {
            let dq = dirtyQueue();
            let mut s = el._subs.get();
            while let Some(l) = s { insertIntoHeapHeight(&l._sub, &dq); s = l._nextSub.get() }
        }

        // Silent recovery to an unchanged value: re-run dependents still holding the propagated error (#2949).
        if !valueChanged && el._x.get().map_or(true, |x| x._error.with(|e| e.is_none())) {
            if let Some(oe) = &outgoingError { settleErroredDependents(el, oe) }
            // Self-registration is the #3181 sweep's below.
            if let Some(ops) = &outgoingPendingSources {
                let mut res: R<()> = Ok(());
                ops.for_each(|source| { if res.is_ok() && !source.same(el) { res = settlePendingSource(el, Some(&source)) } });
                res?;
            }
        }

        // A synchronous settle supersedes the old landing callback, so this pass sweeps (#3181).
        if wasPendingSource && !hasS(el, STATUS_PENDING | STATUS_UNINITIALIZED) { settlePendingSource(el, None)? }
    }
    // A first pass gone pending where it would have been born held is held (D-1, F-4, #3540, D-12, #4542).
    if create && lane.is_none() && joined && hasS(el, STATUS_PENDING) {
        if let Some(t) = flushTransaction.get().or_else(|| passTx.get()) {
            if !t._lane.get() {
                // `isEffect && freshHook?.(el) === CAUGHT_REARMED`
                let rearmed = isEffect != 0 && freshHook.get().is_some_and(|h| h(el, None) == CAUGHT_REARMED);
                if !rearmed { holdNode(el, &t) }
            }
        }
    }
    // Dependencies are the committed frame's until it is replaced (D-10, #3410, #3438, #3469).
    if el._x.get().map_or(true, |x| x._error.with(|e| e.is_none()))
        && (lane.is_some() || el._pendingValue.with(|p| p.is_none()))
        && !(isEffect != 0 && el._modified.get())
    {
        if create || isEffect == EFFECT_TRACKED { trimStaleDeps(el) } else { heldTrim(el) }
    }
    // OBSERVE: `attrHooks.recomputeEnd` with the posture the run executed under.
    // Queue for this flush's commit: a staged value, a parked frame, or status to settle.
    if el._pendingValue.with(|p| p.is_some())
        || el._x.get().is_some_and(|x| x._pendingFirstChild.with(|c| c.is_some()) || x._pendingDisposal.with(|d| !matches!(d, Disposal::None)))
        || (hasS(el, STATUS_PENDING | STATUS_UNINITIALIZED) && (!create || hasS(el, STATUS_PENDING)))
    {
        orC(el, CONFIG_STAGED);
        // Lane work is the lane's to reveal.
        if lane.is_none() { queuePendingNode(el) }
    }
    if laneStageHook.get().is_some() { setPassLane(prevLane) }
    // Missed wake: values read before the nested commit are stale, so run again.
    if missedWake {
        enqueueSub(el);
        schedule();
    }
    // Re-derived to the staging it superseded: held readers keep their pass (#4417).
    if let Some(h) = keepReadersHook.get() { if superseded.as_ref().is_some_and(|s| value.object_is(s)) { h(el) } }
    // A release a settle deferred past this pass (#2934, #4474).
    if releaseAfter != 0 { releaseIfSettledUnobserved(el) }
    Ok(())
}

/// Never re-enters a computing node (#3037) nor recomputes a disposed one (#2983); recomputes if dirty.
fn updateIfNecessary(el: &N) -> R<()> {
    if hasF(el, REACTIVE_RECOMPUTING_DEPS | REACTIVE_DISPOSED) { return Ok(()) }
    if hasF(el, REACTIVE_CHECK) {
        let mut d = el._deps.get();
        while let Some(l) = d {
            let dep = l._dep.clone();
            if dep.is_computed() { updateIfNecessary(&dep)? }
            if hasF(el, REACTIVE_DIRTY) { break }
            d = l._nextDep.get();
        }
    }

    if hasF(el, REACTIVE_DIRTY)
        || el._x.get().is_some_and(|x| x._error.with(|e| e.is_some()) && el._time.get() < clock.get() && x._inFlight.with(|f| f.is_none()))
    {
        recompute(el, false)?;
    }

    // The pass may have disposed the node (#3621): carry the flag. The manual write mark is state (D-8, #3612).
    el._flags.set(
        el._flags.get()
            & (REACTIVE_SNAPSHOT_STALE
                | REACTIVE_IN_HEAP
                | REACTIVE_IN_HEAP_HEIGHT
                | REACTIVE_ZOMBIE
                | REACTIVE_DISPOSED
                | REACTIVE_MANUAL_WRITE
                | REACTIVE_FRAME_READ
                | REACTIVE_STAGED_READ
                | REACTIVE_LANE_READ
                | REACTIVE_SCREEN_READ
                | REACTIVE_PROBE_UNANSWERED),
    );
    Ok(())
}

/// `options?.equals ?? isEqual` (`false`: `None`)
fn equalsOf(options: Option<&NodeOptions>) -> Option<EqualsFn> {
    match options.and_then(|o| o.equals.clone()) { None => Some(isEqualFn()), Some(e) => e }
}

/// Creates a computation (`fn` returns a value, a promise or an async iterable); runs its first pass unless lazy.
pub fn computed(f: ComputeFn, options: Option<&NodeOptions>) -> R<N> {
    init();
    let transparent = options.is_some_and(|o| o.transparent);
    // `in`: an explicit `loadingValue: undefined` is a real commit #0.
    let loading = options.is_some_and(|o| o.loadingValue.is_some());
    let ctx = context.get();
    // OBSERVE: `_devWindows` (names and locations are set below, with `dev`)
    let o = |p: fn(&NodeOptions) -> bool| options.is_some_and(p);
    let selfN = Obj::new(Node {
        id: Slot::new(port::MaybeStr::from_option(inheritId(options.and_then(|o| o.id.clone()), transparent, ctx.as_ref())?)),
        _config: Cell::new(
            (if transparent { CONFIG_TRANSPARENT } else { 0 })
                | (if o(|o| o.ownedWrite) { CONFIG_OWNED_WRITE } else { 0 })
                | (if ctx.is_none() || o(|o| o.lazy) { CONFIG_AUTO_DISPOSE } else { 0 })
                | (if o(|o| o.sync) { CONFIG_SYNC } else { 0 })
                | (if o(|o| o._noSnapshot) { CONFIG_NO_SNAPSHOT } else { 0 })
                | options.map_or(0, |o| o._extraConfig)
                | (if snapshotCaptureActive.get() && ownerInSnapshotScope(ctx.clone()) { CONFIG_IN_SNAPSHOT_SCOPE } else { 0 }),
        ),
        _equals: Slot::new(equalsOf(options)),
        _context: Slot::new(ctx.as_ref().and_then(|c| c._context.get())),
        _fn: Slot::new(Some(f)),
        _value: Slot::new(if loading { options.unwrap().loadingValue.clone().unwrap() } else { Value::undefined() }),
        _parent: Slot::new(ctx.clone()),
        _flags: Cell::new(if o(|o| o.lazy) { REACTIVE_LAZY } else { REACTIVE_NONE }),
        _statusFlags: Cell::new(if loading { 0 } else { STATUS_UNINITIALIZED }),
        _time: Cell::new(clock.get()),
        _pendingValue: Slot::new(None),
        _notifiedAt: Cell::new(-1),
        _loading: Cell::new(loading),
        ..Node::default()
    });
    // (observe tier, on with `dev`: the name and location devtools and diagnostics show)
    if cfg!(feature = "dev") {
        selfN._name.set(port::MaybeStr::from_option(if options.is_some_and(|o| o._plumbing) { None } else { Some(options.and_then(|o| o.name.clone()).unwrap_or_else(|| "computed".into())) }));
        selfN._loc.set(port::MaybeStr::from_option(options.and_then(|o| o.loc.clone())));
    }
    if let Some(u) = options.and_then(|o| o.unobserved.clone()) { ext(&selfN)._unobserved.set(Some(u)) }
    if cfg!(feature = "dev") && o(|o| o._supersedes) { orC(&selfN, CONFIG_SUPERSEDES) }
    setupComputedNode(&selfN, options)?;
    Ok(selfN)
}

/// `el._x ??= { .. }`: lazily allocate the cold extension. Hot paths read `el._x?._field` behind `_config` bits.
pub fn ext(el: &N) -> Obj<NodeExtension> {
    if let Some(x) = el._x.get() { return x }
    // `_flushedAt: -1`: never the clock
    let x = Obj::new(NodeExtension { _flushedAt: Cell::new(u32::MAX), ..NodeExtension::default() });
    el._x.set(Some(x.clone()));
    x
}

port::thread_local! {
    /// The pass whose plain read made this flush adopt a hold: a window it then opens can give the hold back (#4777).
    pub static adopter: Slot<Option<N>> = const { Slot::new(None) };
}
pub fn setAdopter(c: Option<N>) { adopter.set(c) }
/// A tracked read of a held node joins the flush to its hold (D-1), unless the reader is a render effect (D-25).
pub fn joinPass(c: &N, el: &N) -> R<()> {
    if observeFlightHook.get().is_some() && flushTransaction.get().is_none() {
        adopter.set(Some(c.clone()));
        adopted.with(|a| a.set_length(0));
    }
    orF(c, REACTIVE_JOINED);
    // TEST: shadowExternalRaise(c, RAISE_H).
    // A new memo's first pass is the hold's work but not the tick's: the render effect reading it decides (F-3, #3540).
    if hasS(el, STATUS_UNINITIALIZED) || c._type.get() != EFFECT_RENDER {
        joinPassTx(&txOf(el), (c._type.get() == 0 && hasS(c, STATUS_UNINITIALIZED)) || freshHook.get().is_some_and(|h| h(c, None) != 0));
    }
    Ok(())
}

/// `joinPass` into hold `t` (a folded guess, D-34); never a render effect.
pub fn joinPassAt(c: &N, t: &Tx) -> R<()> {
    orF(c, REACTIVE_JOINED);
    // TEST: shadowExternalRaise(c, RAISE_H).
    joinPassTx(t, (c._type.get() == 0 && hasS(c, STATUS_UNINITIALIZED)) || freshHook.get().is_some_and(|h| h(c, None) != 0));
    Ok(())
}

/// A frame reader of a node another hold holds is served the committed value and re-derives at that landing (D-25).
/// Not one born into that hold (#4010), nor a flight whose inputs already show (F-1, #3305).
fn frameRead(c: &N, el: &N) -> R<bool> {
    // Frame readers: render effects, verdict readers and lane work (D-25); a boundary's tree and output (#4283).
    let isVerdict = observeFlightHook.get().is_some() && hasC(c, CONFIG_VERDICT);
    let lane = laneStageHook.get().is_some() && passLane.get().is_some();
    // A render effect a probing pass is mounting is born held (D-25, S-46, S-58).
    if laneStageHook.get().is_some()
        && hasC(c, CONFIG_MOUNT_AHEAD)
        && hasS(c, STATUS_UNINITIALIZED)
        && (!lane || hasS(el, STATUS_PENDING))
    {
        joinPass(c, el)?;
        return Ok(false);
    }
    if !(isVerdict && holdStagingHook.get().is_some_and(|h| h(c, Some(el))))
        && !((!lane || (hasS(c, STATUS_UNINITIALIZED) && hasS(el, STATUS_PENDING)))
            && !isVerdict
            && (!hasC(c, EFFECT_RENDER << 23) || hasC(el, CONFIG_INPUTS_PUBLISHED)))
    {
        let t = txOf(el);
        // Lane work and verdict readers are never the hold's pass, except a lane re-based over this hold's answer
        // (F-1, F-7, D-34; #4536, #4576, #4643).
        if lane && passLane.get().and_then(|l| l.over.get()).is_some_and(|o| resolveTx(&o) == t) && !isVerdict {
            return Ok(false);
        }
        if !((!lane && Some(&t) == flushTransaction.get().as_ref() && !isVerdict) || bornInto(c, &t)) {
            staleReader(c, &t);
            // They no longer wait on `el`'s flight.
            if lane || isVerdict { if let Some(h) = laneServedHook.get() { h(c, Some(el), false)?; } }
            return Ok(true);
        }
    }
    joinPass(c, el)?;
    Ok(false)
}

/// Born into `t`: held and never committed, or a member of a frame its held pass built (#4010).
pub fn bornInto(c: &N, t: &Tx) -> bool {
    (hasS(c, STATUS_UNINITIALIZED) || hasC(c, CONFIG_HELD_FRAME)) && hasC(c, CONFIG_HELD) && txOf(c) == *t
}

/// With `tail`, this pass's reads only.
fn hasDep(c: &N, f: &dyn Fn(&N) -> bool, tail: Option<&L>) -> bool {
    let mut d = c._deps.get();
    while let Some(l) = d {
        if f(&l._dep) { return true }
        d = if tail.is_some_and(|t| t.same(&l)) { None } else { l._nextDep.get() };
    }
    false
}

port::thread_local! {
    /// A staging a verdict pass reads for the first time is content it opens (D-25, S-46, #4806). Read as truthy.
    static fresh: Cell<bool> = const { Cell::new(false) };
}
fn readsFresh(c: &N, el: &N) -> bool {
    el._pendingValue.with(|p| p.is_some()) && hasC(c, CONFIG_VERDICT) && !hasDep(c, &|d| d.same(el), None)
}

/// The computed a creation under `owner` belongs to, or null.
pub fn creatorPass(owner: Option<&N>) -> Option<N> {
    match owner { Some(o) if o._root.get() => o._parentComputed.get(), o => o.cloned() }
}

/// Whether the passes running around `p` read the future or a staging: a pass they created has no screen (#4341).
pub fn creatorReads(p: &N, born: u32) -> u32 {
    match creatorPass(p._parent.get().as_ref()) {
        Some(q) if hasF(&q, REACTIVE_RECOMPUTING_DEPS) => { let f = q._flags.get(); creatorReads(&q, born | f) }
        _ => born & (REACTIVE_JOINED | REACTIVE_STAGED_READ),
    }
}

/// Park the previous pass's children and disposal list until this node's commit replaces them.
fn parkChildren(el: &N) {
    markDisposal(el);
    let x = ext(el);
    x._pendingDisposal.set(el._disposal.get());
    x._pendingFirstChild.set(el._firstChild.get());
    el._disposal.set(Disposal::None);
    el._firstChild.set(None);
    el._childCount.set(0);
}

/// One literal with every effect field. `type_` is EFFECT_RENDER/USER/TRACKED.
pub fn createEffectNode(f: ComputeFn, effectFn: EffectFn, errorFn: Option<ErrorFn>, type_: u32, options: Option<&NodeOptions>) -> R<N> {
    init();
    let transparent = options.is_some_and(|o| o.transparent);
    let ctx = context.get();
    // OBSERVE: `_devWindows` (names and locations are set below, with `dev`)
    let selfN = Obj::new(Node {
        id: Slot::new(port::MaybeStr::from_option(inheritId(options.and_then(|o| o.id.clone()), transparent, ctx.as_ref())?)),
        _config: Cell::new(
            // CONFIG_FRAME for a render effect.
            (type_ << 23)
                | (if transparent { CONFIG_TRANSPARENT } else { 0 })
                | (if options.is_some_and(|o| o.ownedWrite) { CONFIG_OWNED_WRITE } else { 0 })
                | (if options.is_some_and(|o| o.sync) { CONFIG_SYNC } else { 0 })
                | options.map_or(0, |o| o._extraConfig)
                | (if snapshotCaptureActive.get() && ownerInSnapshotScope(ctx.clone()) { CONFIG_IN_SNAPSHOT_SCOPE } else { 0 }),
        ),
        _equals: Slot::new(None),
        _context: Slot::new(ctx.as_ref().and_then(|c| c._context.get())),
        _fn: Slot::new(Some(f)),
        _parent: Slot::new(ctx.clone()),
        _flags: Cell::new(REACTIVE_LAZY),
        _statusFlags: Cell::new(STATUS_UNINITIALIZED),
        _time: Cell::new(clock.get()),
        _pendingValue: Slot::new(None),
        _notifiedAt: Cell::new(-1),
        _effectFn: Slot::new(Some(effectFn)),
        _errorFn: Slot::new(errorFn),
        _type: Cell::new(type_),
        ..Node::default()
    });
    // (observe tier, on with `dev`: the name and location devtools and diagnostics show)
    if cfg!(feature = "dev") {
        selfN._name.set(port::MaybeStr::from_option(Some(options.and_then(|o| o.name.clone()).unwrap_or_else(|| "effect".into()))));
        selfN._loc.set(port::MaybeStr::from_option(options.and_then(|o| o.loc.clone())));
    }
    // Effects share one status notifier (`statusNotifierOf`).
    if let Some(u) = options.and_then(|o| o.unobserved.clone()) { ext(&selfN)._unobserved.set(Some(u)) }
    // Dev only: observe mangles `_` option names (CONFIG_WIDE).
    if cfg!(feature = "dev") && options.is_some_and(|o| o._wide) { orC(&selfN, CONFIG_WIDE) }
    setupComputedNode(&selfN, Some(&lazyOptions()))?;
    Ok(selfN)
}

port::thread_local! {
    /// The shared effect status notifier, installed by effect.ts.
    pub static effectStatusNotify: Slot<Option<StatusNotify>> = const { Slot::new(None) };
}
pub fn setEffectStatusNotify(f: StatusNotify) { effectStatusNotify.set(Some(f)) }

/// Effect nodes get the shared notifier; presence also marks a display consumer.
pub fn statusNotifierOf(el: &N) -> Option<StatusNotify> { if el._type.get() != 0 { effectStatusNotify.get() } else { None } }

/// `const lazyOptions = { lazy: true }`
fn lazyOptions() -> NodeOptions { NodeOptions { lazy: true, ..Default::default() } }

/// Links a new computation into its owner, sets its height and runs its first pass unless lazy.
fn setupComputedNode(selfN: &N, options: Option<&NodeOptions>) -> R<()> {
    selfN._prevHeap.set(Some(selfN.clone()));
    let ctx = context.get();
    let parent = creatorPass(ctx.as_ref());
    if cfg!(feature = "dev") { if let Some(c) = &ctx { if hasC(c, CONFIG_CHILDREN_FORBIDDEN) {
        dev::emitDiagnostic("PRIMITIVE_IN_FORBIDDEN_SCOPE", "lifecycle", "error", PRIMITIVE_IN_FORBIDDEN_SCOPE_MESSAGE);
        return Err(Thrown::new(JsError(PRIMITIVE_IN_FORBIDDEN_SCOPE_MESSAGE.into())));
    } } }
    if cfg!(feature = "dev") { assertNotInEffectCallback()? }
    if let Some(c) = &ctx { linkChild(c, selfN) }
    if cfg!(feature = "dev") { dev::onOwner(selfN)? }
    if let Some(p) = &parent { selfN._height.set(p._height.get() + 1) }
    if let Some(h) = wireExternalSourceHook.get() { h(selfN)? }
    let lazy = options.is_some_and(|o| o.lazy);
    if !lazy { recompute(selfN, true)? }
    if snapshotCaptureActive.get() && !lazy {
        if !hasS(selfN, STATUS_PENDING) && !hasC(selfN, CONFIG_NO_SNAPSHOT) { takeSnapshot(selfN, selfN._value.get()) }
    }
    Ok(())
}

/// A plain signal holding `v`.
pub fn signal(v: Value, options: Option<&NodeOptions>) -> N {
    init();
    // OBSERVE: the `_owner` slot (names and locations are set below, with `dev`)
    let s = Obj::new(Node {
        _equals: Slot::new(equalsOf(options)),
        _config: Cell::new(
            (if options.is_some_and(|o| o.ownedWrite) { CONFIG_OWNED_WRITE } else { 0 })
                | (if options.is_some_and(|o| o._noSnapshot) { CONFIG_NO_SNAPSHOT } else { 0 }),
        ),
        _value: Slot::new(v.clone()),
        _time: Cell::new(clock.get()),
        _pendingValue: Slot::new(None),
        _notifiedAt: Cell::new(-1),
        ..Node::default()
    });
    // (observe tier, on with `dev`: the name and location devtools and diagnostics show)
    if cfg!(feature = "dev") {
        s._name.set(port::MaybeStr::from_option(Some(options.and_then(|o| o.name.clone()).unwrap_or_else(|| "signal".into()))));
        s._loc.set(port::MaybeStr::from_option(options.and_then(|o| o.loc.clone())));
    }
    // dev: `_internal = false` (no field: never set to true in this layer)
    if let Some(u) = options.and_then(|o| o.unobserved.clone()) { ext(&s)._unobserved.set(Some(u)) }
    if snapshotCaptureActive.get() && !hasC(&s, CONFIG_NO_SNAPSHOT) { takeSnapshot(&s, v) }
    s
}

/// The default comparator: `a === b`.
pub fn isEqual(a: &Value, b: &Value) -> bool { a.strict_eq(b) }
port::thread_local! {
    static IS_EQUAL: EqualsFn = Func::from_rc(Rc::new(|a: &Value, b: &Value| Ok(isEqual(a, b))) as Rc<dyn Fn(&Value, &Value) -> R<bool>>);
}
/// `isEqual` as the function value nodes hold (`el._equals === isEqual`)
pub fn isEqualFn() -> EqualsFn { IS_EQUAL.with(|f| f.clone()) }

/// A store slot node in one literal: target and key as back-refs, the wrap cache (`px`/`pxv`) and accessor verdict.
pub fn slotSignal(v: Value, equals: EqualsFn, host: Value, key: Value, acc: bool) -> N {
    // OBSERVE: the `_owner` slot (names and locations are set below, with `dev`)
    let s = Obj::new(Node {
        _equals: Slot::new(Some(equals)),
        _config: Cell::new(CONFIG_OWNED_WRITE | CONFIG_SLOT_NODE),
        _value: Slot::new(v),
        _time: Cell::new(clock.get()),
        _pendingValue: Slot::new(None),
        _notifiedAt: Cell::new(-1),
        _host: Slot::new(Some(host)),
        _key: Slot::new(Some(key)),
        acc: Cell::new(acc),
        ..Node::default()
    });
    if cfg!(feature = "dev") { s._name.set(port::MaybeStr::of("signal")) }
    // dev: `_internal = false` (no field)
    s
}

port::thread_local! {
    /// The verdict windows' read, set while a window is open.
    pub static verdict: Slot<Option<VerdictFn>> = const { Slot::new(None) };
}
pub fn setVerdict(f: Option<VerdictFn>) { verdict.set(f) }

port::thread_local! {
    /// Dev: when set to a component name, a reactive read outside a nested tracking scope warns.
    pub static strictRead: Slot<StrictRead> = const { Slot::new(None) };
    /// Dev: the label a plain `untrack` keeps from its strict scope (D-23).
    static strictPending: Slot<StrictRead> = const { Slot::new(None) };
    pub static untrackDepth: Cell<i32> = const { Cell::new(0) };
    /// Dev: > 0 while user code that is imperative by construction runs (effect callback, action slice).
    pub static callbackDepth: Cell<i32> = const { Cell::new(0) };
}
pub fn enterCallback() { callbackDepth.set(callbackDepth.get() + 1) }
pub fn exitCallback() { callbackDepth.set(callbackDepth.get() - 1) }
port::thread_local! {
    /// Dev: > 0 while teardown runs cleanups: the owned-scope guard stands down (#4165). dev.ts resets it.
    pub static disposalDepth: Cell<i32> = const { Cell::new(0) };
}
pub fn enterDisposal() { disposalDepth.set(disposalDepth.get() + 1) }
pub fn exitDisposal() { disposalDepth.set(disposalDepth.get() - 1) }
pub fn resetDisposalDepth() { disposalDepth.set(0) }
port::thread_local! {
    /// Dev: the event current when the strict-read window opened, or `ANY_EVENT` (#4235). `None` is `null`; initially
    /// `undefined` in TS (only read while `strictRead` is set, which sets it).
    pub static strictReadEvent: Slot<Option<Value>> = const { Slot::new(None) };
}
/// `(globalThis as any).event ?? null`. GLOBAL: no `globalThis.event` yet, so always `null`.
pub fn dispatchingEvent() -> Option<Value> { None }
/// Sets the strict-read label and its event, returning the previous label. `event` defaults to `ANY_EVENT` in TS.
pub fn setStrictRead(v: StrictRead, event: Option<Value>) -> StrictRead {
    let prev = strictRead.get();
    strictRead.set(v);
    strictReadEvent.set(event);
    prev
}
/// Dev-only: runs `fn` inside the strict-read window labelled `label` (default EVENT_HANDLER_READ, #1742).
pub fn strictReadTracked<T>(f: impl FnOnce() -> R<T>, label: Option<&str>) -> R<T> {
    if !cfg!(feature = "dev") { return f() }
    let prevStrictRead = strictRead.get();
    let prevStrictReadEvent = strictReadEvent.get();
    strictRead.set(Some(label.unwrap_or(EVENT_HANDLER_READ).to_string()));
    strictReadEvent.set(Some(ANY_EVENT()));
    let r = f();
    strictRead.set(prevStrictRead);
    strictReadEvent.set(prevStrictReadEvent);
    r
}
pub fn strictReadActive() -> bool {
    truthyLabel(&strictRead.get())
        && (isAnyEvent(&strictReadEvent.get()) || sameEvent(&dispatchingEvent(), &strictReadEvent.get()))
}

/// Runs `fn` outside of any reactive tracking. `strictReadLabel`: `None` is omitted, `Some(None)` is `false`,
/// `Some(Some(label))` enables the dev strict-read warning naming the label.
pub fn untrack<T>(f: impl FnOnce() -> R<T>, strictReadLabel: Option<StrictRead>) -> R<T> {
    let prevTracking = tracking.get();
    let prevStrictRead = strictRead.get();
    let prevStrictReadEvent = strictReadEvent.get();
    let prevStrictPending = strictPending.get();
    tracking.set(false);
    if cfg!(feature = "dev") {
        match &strictReadLabel {
            None => { if strictReadActive() { strictPending.set(strictRead.get()) } }
            Some(_) => strictPending.set(None),
        }
        strictRead.set(strictReadLabel.flatten().filter(|s| !s.is_empty()));
        strictReadEvent.set(Some(ANY_EVENT()));
        untrackDepth.set(untrackDepth.get() + 1);
    }
    let r = match externalUntrackHook.get() {
        // The hook runs `fn` (a `() => T`) through itself; `T` comes back through `out`.
        Some(h) => {
            let f = RefCell::new(Some(f));
            let out: RefCell<Option<R<T>>> = RefCell::new(None);
            let run = || -> R<Value> {
                if let Some(f) = f.borrow_mut().take() {
                    let r = f();
                    let failed = r.as_ref().err().cloned();
                    *out.borrow_mut() = Some(r);
                    if let Some(e) = failed { return Err(e) }
                }
                Ok(Value::undefined())
            };
            match h(&run) {
                Err(e) => Err(e),
                Ok(_) => out.borrow_mut().take().unwrap_or_else(|| Err(Thrown::new(JsError("externalUntrackHook did not run fn".into())))),
            }
        }
        None => f(),
    };
    tracking.set(prevTracking);
    if cfg!(feature = "dev") {
        strictRead.set(prevStrictRead);
        strictReadEvent.set(prevStrictReadEvent);
        strictPending.set(prevStrictPending);
        untrackDepth.set(untrackDepth.get() - 1);
    }
    r
}

port::thread_local! {
    /// > 0 while `runRefCallback` runs: a ref born into a held node's hold may read its staging (#4767, F-7).
    static refCallbackDepth: Cell<i32> = const { Cell::new(0) };
}

/// A write, refresh, action call or `onFlush` here is an effect callback's imperative work, not a computation's.
pub fn inRefCallback() -> bool {
    refCallbackDepth.get() > 0
        || (inEffectCallback.get() && context.get().is_some() && context.get() == effectCallbackOwner.get())
}

/// Runs a compiled `ref()` callback untracked in the creating pass's context (#4761). @internal
pub fn runRefCallback(f: impl FnOnce() -> R<()>) -> R<()> {
    refCallbackDepth.set(refCallbackDepth.get() + 1);
    let r = if cfg!(feature = "dev") {
        let prev = inEffectCallback.get();
        let prevEvent = effectCallbackEvent.get();
        let prevOwner = effectCallbackOwner.get();
        setEffectCallback(true, Some(ANY_EVENT()), context.get());
        // No strict-read window: a ref's reads are imperative (#5098).
        let r = untrack(f, Some(None));
        setEffectCallback(prev, prevEvent, prevOwner);
        r
    } else {
        untrack(f, None)
    };
    refCallbackDepth.set(refCallbackDepth.get() - 1);
    r
}

port::thread_local! {
    /// A bookkeeping read on behalf of no node: no re-run link (#3528), no transaction entry (#3540).
    pub static spectating: Cell<bool> = const { Cell::new(false) };
}

/// Evaluates `fn` untracked as a bookkeeping read (`spectating`).
pub fn spectate<T>(f: impl FnOnce() -> R<T>) -> R<T> {
    let prev = spectating.get();
    spectating.set(true);
    let r = untrack(f, None);
    spectating.set(prev);
    r
}

/// Wakes a lazy or dormant computation (#3024), or brings a live one up to date when `refresh`.
pub fn prepareComputed(comp: &N, refresh: bool) -> R<()> {
    if hasF(comp, REACTIVE_LAZY) {
        comp._flags.set(comp._flags.get() & !REACTIVE_LAZY);
        recompute(comp, true)?;
    } else if hasF(comp, REACTIVE_DISPOSED) {
        // A dormant auto-dispose node wakes on read; an owner-disposed one is dead and serves its last value (#3024).
        if hasC(comp, CONFIG_AUTO_DISPOSE) {
            if let Some(parent) = comp._parent.get() {
                // A dormant node was off the chain when its owner died (#3024).
                if hasF(&parent, REACTIVE_DISPOSED) {
                    offC(comp, CONFIG_AUTO_DISPOSE);
                    return Ok(());
                }
                // A zombie never left its chain.
                if !hasF(comp, REACTIVE_ZOMBIE) { linkChild(&parent, comp) }
            }
            recompute(comp, true)?;
        }
    } else if refresh {
        updateIfNecessary(comp)?;
    }
    Ok(())
}

/// Does reader `c` see a staged node's committed value? (An untracked or frame-only reader does, D-29.)
pub fn readerSeesCommitted(el: &N, c: Option<&N>) -> bool {
    match c { None => true, Some(c) => el._pendingValue.with(|p| p.is_none()) || hasC(c, CONFIG_CHILDREN_FORBIDDEN) }
}

port::thread_local! {
    /// Set when a node is staged outside a flush, cleared when a flush begins (F-10).
    pub static unflushedStaged: Cell<bool> = const { Cell::new(false) };
}
pub fn markUnflushedStaged() { unflushedStaged.set(true) }

/// Outside a flush a staged node serves its committed value (F-10); `None` (NOT_PENDING) when that does not apply.
pub fn unflushedValue(el: &N) -> Option<Value> {
    if globalQueue()._running.get() || el._pendingValue.with(|p| p.is_none()) || hasC(el, CONFIG_PROMOTED) { return None }
    // A held node was flushed and parked: not unflushed unless rewritten since.
    if hasC(el, CONFIG_HELD) {
        let x = el._x.get().expect("a held node has `_x`");
        return if x._flushedAt.get() == clock.get() { x._flushed.get() } else { None };
    }
    Some(el._value.get())
}
/// The value a signal had when this tick began writing it (F-10).
pub fn tickBase(el: &N) -> Value {
    match el._x.get() {
        Some(x) if hasC(el, CONFIG_HELD) && x._flushedAt.get() == clock.get() => x._flushed.get().unwrap_or_else(Value::undefined),
        _ => el._value.get(),
    }
}
/// A held node rewritten outside a flush keeps the last flushed staging until the flush that carries the rewrite.
pub fn stashFlushed(el: &N) {
    let x = el._x.get().expect("a held node has `_x`");
    if x._flushedAt.get() != clock.get() {
        // D-8: the flush checks whether the rewrite nets (verdict.ts `revert`).
        if revertHook.get().is_some() { heldRewrites.with(|h| h.push(el.clone())) }
        x._flushed.set(el._pendingValue.get());
        x._flushedAt.set(clock.get());
        unflushedStaged.set(true);
    }
}
port::thread_local! {
    static promotedWrites: Array<N> = Array::new();
}
/// A derivation served the committed value because of an unflushed write runs again in the flush that carries it
/// (F-10, #3337). Returns `true`.
pub fn markLateLinker(c: &N) -> bool {
    // A direct enqueue here would be wiped by the pass's flag reset.
    orF(c, REACTIVE_MISSED_WAKE);
    true
}

pub fn resyncUnflushedCompanions() {
    unflushedStaged.set(false);
    let pw = promotedWrites.with(|p| p.clone());
    if pw.len() != 0 {
        pw.for_each(|el| offC(&el, CONFIG_PROMOTED));
        pw.set_length(0);
    }
}

/// Brings `owner` (a computed `c` reads) up to date and keeps `c` above it in the heap.
pub fn pullComputed(owner: &N, c: &N) -> R<()> {
    let dq = dirtyQueue();
    if owner._height.get() >= dq._min.get() || hasF(owner, REACTIVE_CHECK) {
        markNode(c, REACTIVE_DIRTY);
        markHeap(&dq);
        updateIfNecessary(owner)?;
    }
    // A fresh-pull waiter (awaitable refresh) recomputes a dirty source inline.
    else if hasC(c, CONFIG_FRESH_READ) {
        updateIfNecessary(owner)?;
    }
    let height = owner._height.get();
    // parent check is shallow, might need to be recursive
    if owner._parent.get().is_some_and(|p| p.same(c)) { orF(owner, REACTIVE_OWNER_READS) }
    else if height >= c._height.get() {
        c._height.set(height + 1);
        liftOwned(c, height + 1);
    }
    Ok(())
}

/// Dev: every read's diagnostics (`DEV.hooks.onRead`, foreign-copy and post-await checks).
pub fn devRead(el: &N) -> R<()> {
    dev::onRead(el)?;
    if !tracking.get() { checkForeignRead() }
    if dev::asyncTailFlights.get() != 0 && !tracking.get() && untrackDepth.get() == 0 {
        dev::checkPostAwaitRead(
            Some(el),
            dev::PostAwaitHolder::Node(el),
            None,
            el._name.get().to_option(),
            (el._statusFlags.get() & (STATUS_PENDING | STATUS_UNINITIALIZED)) == (STATUS_PENDING | STATUS_UNINITIALIZED),
        );
    }
    Ok(())
}

/// A first answer staged this flush and re-asked in it (D-22, F-9): a memo with no value derives from it once.
fn servesStaged(c: &N, el: &N, owner: &N) -> bool {
    passLane.get().is_none()
        && (c._statusFlags.get() & owner._statusFlags.get() & STATUS_UNINITIALIZED) != 0
        && el._pendingValue.with(|p| p.is_some())
        && !hasC(el, CONFIG_HELD | CONFIG_STAGED_ERROR)
        && c._type.get() == 0
        && (hasF(c, REACTIVE_MISSED_WAKE)
            || (c._pendingValue.with(|p| p.is_none())
                && c._x.get().and_then(|x| x._served.get()) != Some(clock.get())
                && (!hasS(c, STATUS_PENDING) || {
                    let source = owner._x.get().and_then(|x| x._error.get()).and_then(|e| e.downcast_ref::<NotReadyError>().and_then(|n| n.source.clone()));
                    match (c._x.get().and_then(|x| x._pendingSources.get()), source) { (Some(s), Some(src)) => s.delete(&src), _ => false }
                })
                && {
                    ext(c)._served.set(Some(clock.get()));
                    orF(c, REACTIVE_MISSED_WAKE);
                    true
                }))
}

/// @internal Compiler output: truthy while the running pass is a stale reader of an open hold (D-9, #4872).
pub fn heldRead() -> u32 { context.get().map_or(0, |c| c._flags.get() & REACTIVE_FRAME_READ) }

/// A tracked (or untracked) read of a signal or computation; throws its error or `NotReadyError` while pending.
pub fn read(el: &N) -> R<Value> {
    // TEST: shadowRead (seat.ts) when the shadow is not bypassed.
    if cfg!(feature = "dev") { devRead(el)? }

    let mut c = context.get();
    if c.as_ref().is_some_and(|c| c._root.get()) { c = c.unwrap()._parentComputed.get() }

    // The verdict windows' read (verdict.ts), off this path. It wakes a lazy or dormant memo outside the window (#4366).
    if let Some(v) = verdict.get() {
        // Dev: the window's throws are this read's throws (D-42).
        if cfg!(feature = "dev") {
            return match v(el, c.as_ref()) {
                Err(e) => { dev::noteThrownRead(el, Some(e.clone())); Err(e) }
                ok => ok,
            };
        }
        return v(el, c.as_ref());
    }

    if el.is_computed() { prepareComputed(el, false)? }

    if !el.is_computed()
        && el._x.get().map_or(true, |x| x._snapshotValue.with(|s| s.is_none()))
        && !snapshotCaptureActive.get()
        && (!unflushedStaged.get() || el._pendingValue.with(|p| p.is_none())) // F-10, see readNodeFast
        && !hasC(el, CONFIG_OVERRIDE) // lanes: the slow path's one arm
        && (!cfg!(feature = "dev") || !truthyLabel(&strictRead.get()))
    {
        // TEST: shadowExpect.
        if let Some(c) = &c {
            if laneStageHook.get().is_some() { fresh.set(tracking.get() && readsFresh(c, el)) }
            if tracking.get() { link(el, c); }
            // A pass that reads a held value joins its hold, tracked or not (D-1); frame-only readers (D-29) and frame
            // readers (`frameRead`, D-25) see the committed value instead.
            if hasC(el, CONFIG_HELD) && !hasC(c, CONFIG_CHILDREN_FORBIDDEN) {
                if frameRead(c, el)? { return Ok(el._value.get()) }
            }
        }
        let Some(cc) = c.as_ref().filter(|c| el._pendingValue.with(|p| p.is_some()) && !hasC(c, CONFIG_CHILDREN_FORBIDDEN)) else {
            return Ok(el._value.get());
        };
        // Writes that netted are no proposal (D-8, #4485). `Object.is` too, for signed zeros; `===` keeps an accepted
        // NaN rewrite a proposal.
        let pv = el._pendingValue.get().unwrap();
        let netted = { let v = el._value.get(); pv.strict_eq(&v) && pv.object_is(&v) };
        // Lane work over a folded lane, once the frame has a transaction, reads the screen (D-34).
        if netted
            || (((observeFlightHook.get().is_some() && hasC(cc, CONFIG_VERDICT))
                || (laneStageHook.get().is_some() && passLane.get().is_some_and(|l| l.folded.with(|f| f.is_some()))))
                && stagedScreen(cc, Some(el))?)
        {
            return Ok(el._value.get());
        }
        stagedRead(cc, None)?;
        return Ok(pv);
    }

    if cfg!(feature = "dev")
        && hasS(el, STATUS_PENDING)
        && ((strictReadActive() && truthyLabel(&strictRead.get()))
            || (truthyLabel(&strictPending.get()) && el._parent.get() == context.get()))
    {
        let label = if strictReadActive() && truthyLabel(&strictRead.get()) { strictRead.get() } else { strictPending.get() };
        return Err(dev::throwPendingUntrackedRead(
            &label.unwrap_or_default(),
            c.as_ref().and_then(|c| c.id.get().to_option()),
            c.as_ref().and_then(|c| c._name.get().to_option()),
            el._name.get().to_option(),
        ));
    }

    // Decided after the pull below: a pull can join (D-25).
    let mut committed = false;
    // Only a re-read retries an errored source (F-9).
    let mut reread = false;
    if let Some(c) = &c {
        if laneStageHook.get().is_some() { fresh.set(tracking.get() && readsFresh(c, el)) }
        if tracking.get() {
            reread = link(el, c).is_some();
            if el.is_computed() {
                pullComputed(el, c)?;
                // A memo over a verdict reader's value reads ahead as if it probed inline (F-6, #4050); not the
                // hold's own work (D-25, #4504, #3884). Lasts until a pass reads no verdict reader (D-25, #4408).
                if observeFlightHook.get().is_some()
                    && (if hasS(c, STATUS_UNINITIALIZED) { hasC(c, CONFIG_HELD) || flushTransaction.get().is_some() } else { hasC(c, CONFIG_HELD_FRAME) })
                {
                    if c._type.get() == EFFECT_RENDER && hasC(el, CONFIG_VERDICT) && !hasS(el, STATUS_PENDING | STATUS_UNINITIALIZED) {
                        orF(c, REACTIVE_AHEAD)
                    }
                    // A sync verdict memo is display while only the display reads it (D-25, #4776); an async
                    // derivation's read seats nothing (S-51, #4965).
                    if (el._config.get() & (CONFIG_VERDICT | CONFIG_FRAME | CONFIG_ASYNC | CONFIG_OWN_PROBE)) == CONFIG_VERDICT
                        && !hasC(c, CONFIG_ASYNC)
                    {
                        let t = resolveTx(&if hasC(c, CONFIG_HELD) { txOf(c) } else { flushTransaction.get().expect("a flush transaction") });
                        let x = ext(el);
                        if x._readIn.get().as_ref() != Some(&t) {
                            x._readIn.set(Some(t));
                            recompute(el, false)?;
                        }
                    }
                }
                if observeFlightHook.get().is_some() && c._type.get() == 0 {
                    let mask = if hasS(el, STATUS_PENDING) && (hasC(c, CONFIG_STAGED) || hasS(c, STATUS_UNINITIALIZED)) { c._config.get() } else { !0 };
                    orF(c, el._config.get() & CONFIG_VERDICT & mask);
                }
            }
        }
        // TEST: shadowExpect.
        // A node born into the future has no committed value: every reader derives from the future (D-1, F-7).
        if hasC(el, CONFIG_HELD) && !hasC(el, CONFIG_OVERRIDE) && !hasC(c, CONFIG_CHILDREN_FORBIDDEN) {
            if hasS(el, STATUS_UNINITIALIZED) { joinPass(c, el)? } else { committed = frameRead(c, el)? }
        }
    }
    // After the pull, so the node is current. A pending member throws as any.
    if let Some(h) = laneReadHook.get() { if hasC(el, CONFIG_OVERRIDE) {
        if let Some(v) = h(c.as_ref(), el)? { return Ok(v) }
    } }

    // Ahead of the snapshot serve (#3675).
    if cfg!(feature = "dev") && truthyLabel(&strictRead.get()) && strictReadActive() {
        dev::warnStrictReadUntracked(
            &strictRead.get().unwrap_or_default(),
            c.as_ref().and_then(|c| c.id.get().to_option()),
            c.as_ref().and_then(|c| c._name.get().to_option()),
            el._name.get().to_option(),
        );
    }

    // A hydration claim is served the value the server rendered with, and replays at the scope's release.
    if snapshotCaptureActive.get() { if let Some(c) = c.as_ref().filter(|c| hasC(c, CONFIG_IN_SNAPSHOT_SCOPE)) {
        if let Some(sv) = el._x.get().and_then(|x| x._snapshotValue.get()) { if !hasS(el, STATUS_ERROR) {
            let snapshot = if sv.is::<NoSnapshot>() { Value::undefined() } else { sv };
            let current = el._pendingValue.get().unwrap_or_else(|| el._value.get());
            if !current.strict_eq(&snapshot) { orF(c, REACTIVE_SNAPSHOT_STALE) }
            return Ok(snapshot);
        } }
    } }

    // A stale reader of a held flight is served the committed value and does not go pending (D-9, D-25); so is lane
    // work reading a flight not its own, and a verdict reader (D-23). Not F-1, nor #4010.
    if laneStageHook.get().is_some()
        && hasS(el, STATUS_PENDING)
        && !committed
        && !hasC(el, CONFIG_OVERRIDE)
        && !hasS(el, STATUS_UNINITIALIZED)
    {
        // A verdict reader first, routed or not (D-25, #4661); a mount a probing pass opened is born held (S-46, S-58).
        if let Some(cc) = c.as_ref().filter(|c| hasC(c, CONFIG_VERDICT) && !(hasC(c, CONFIG_MOUNT_AHEAD) && hasS(c, STATUS_UNINITIALIZED))) {
            committed = observeFlightHook.get().is_some_and(|h| h(cc, el));
        } else if passLane.get().is_some()
            && (!c.as_ref().is_some_and(|c| hasS(c, STATUS_UNINITIALIZED)) || c.as_ref().is_some_and(bornOfLaneRerun))
        {
            // Lane work is served the committed value unless it read this flush's staging (F-2, S-57).
            committed = match (laneServedHook.get(), &c) { (Some(h), Some(cc)) => h(cc, Some(el), true)?, _ => false };
        }
    }
    if hasS(el, STATUS_PENDING) && !committed {
        // Untracked, an uninitialized node has nothing to serve and throws. A frame-only reader sees the frame
        // (D-29), and so does a ref callback's own read (F-1, #5098).
        if let Some(cc) = &c {
            if cfg!(feature = "dev") && hasC(cc, CONFIG_CHILDREN_FORBIDDEN) {
                dev::reportDiagnostic("PENDING_ASYNC_FORBIDDEN_SCOPE", "async", "warn", concat!(
                    "[PENDING_ASYNC_FORBIDDEN_SCOPE] Reading a pending async value inside createTrackedEffect or onSettled serves the committed value (and throws while uninitialized). ",
                    "Use createEffect instead which supports async-aware reactivity."));
            }
            if !(hasC(cc, CONFIG_CHILDREN_FORBIDDEN) || (refCallbackDepth.get() != 0 && !tracking.get())) || hasS(el, STATUS_UNINITIALIZED) {
                // Out of line, so `read` gains a call only where a pending read throws (D-22, F-9).
                if observeFlightHook.get().is_some() && servesStaged(cc, el, el) {
                    return Ok(el._pendingValue.get().unwrap());
                }
                // An untracked read of a pending node still re-runs its reader when it settles, unless nobody reads
                // (`spectating`, #3528) or it reads itself.
                if !tracking.get() && !spectating.get() && !el.same(cc) { link(el, cc); }
                if cfg!(feature = "dev") { dev::noteThrownRead(el, el._x.get().and_then(|x| x._error.get())) }
                return Err(errorOf(el));
            }
        } else if hasS(el, STATUS_UNINITIALIZED) {
            return Err(errorOf(el));
        }
    }
    // An errored derive throws for every reader, memo parity (D-41, #2897).
    if el.is_computed() && hasS(el, STATUS_ERROR) {
        // Only a re-read retries an errored source (F-9): tracked, by a pass whose last pass read it (#5002), on a
        // later cycle, and not by a zombie (S-58, #4405).
        if reread && el._time.get() < clock.get() && !hasF(el, REACTIVE_ZOMBIE) {
            recompute(el, false)?;
            return read(el);
        }
        // A staged error is this flush's answer (D-41, #4404).
        if !committed && hasC(el, CONFIG_STAGED_ERROR) { serve(el, c.as_ref())?; }
        if cfg!(feature = "dev") { dev::noteThrownRead(el, el._x.get().and_then(|x| x._error.get())) }
        return Err(errorOf(el));
    }

    // A reader served the screen throws the shown error (D-41).
    if committed || c.is_none() { throwShown(el)? }
    let value = serve(el, if committed { None } else { c.as_ref() })?;
    if c.is_none() && el.is_computed() && hasC(el, CONFIG_AUTO_DISPOSE) && !hasS(el, STATUS_PENDING) && el._subs.with(|s| s.is_none()) {
        // Deferred: an inline unobserved() made consecutive untracked reads answer differently (#3078).
        dormantNodes.with(|d| d.add(el.clone()));
        schedule();
    }
    Ok(value)
}

/// A first pass a guess lane's re-run creates stands where the memo it replaces stood (#4824). A boundary's
/// structure (F-7, #3835) and a mount a display-ahead read opens (S-58, D-25) still see the flight.
fn bornOfLaneRerun(c: &N) -> bool {
    let pl = passLane.get();
    let p = c._parent.get();
    pl.as_ref().and_then(|l| l._parent.get()).and_then(|q| q._verdict.get()) != pl
        && p.as_ref().is_some_and(|p| p.is_computed())
        && !p.as_ref().is_some_and(|p| ((p._statusFlags.get() & STATUS_UNINITIALIZED) | (p._config.get() & CONFIG_FRAME)) != 0)
}

/// A reader served the screen reads a shown error until its replacement commits (D-41): throws it.
fn throwShown(el: &N) -> R<()> {
    if let Some(e) = el._x.get().and_then(|x| x._shownError.get()) {
        if cfg!(feature = "dev") { dev::noteThrownRead(el, Some(e.clone())) }
        return Err(e);
    }
    Ok(())
}

/// The value reader `c` (`None`: untracked) is served from `el`.
pub fn serve(el: &N, c: Option<&N>) -> R<Value> {
    // A node born staged has no committed value: an untracked, bookkeeping or frame-only reader has nothing to serve
    // (F-9, D-29). A ref born into this node's hold reads it as the hold's own work (D-25, #4767).
    if el._pendingValue.with(|p| p.is_some())
        && hasS(el, STATUS_UNINITIALIZED)
        && c.map_or(true, |c| spectating.get() || hasC(c, CONFIG_CHILDREN_FORBIDDEN))
    {
        if refCallbackDepth.get() > 0 {
            if let Some(pass) = creatorPass(context.get().as_ref()) {
                if hasC(el, CONFIG_HELD) && bornInto(&pass, &txOf(el)) { return Ok(el._pendingValue.get().unwrap()) }
            }
        }
        let e = Thrown::traced(NotReadyError::new(None));
        if cfg!(feature = "dev") { dev::noteThrownRead(el, Some(e.clone())) }
        return Err(e);
    }
    let u = if c.is_some() && unflushedStaged.get() { unflushedValue(el) } else { None };
    if let Some(u) = u {
        markLateLinker(c.unwrap());
        return Ok(u);
    }
    if readerSeesCommitted(el, c)
        || (observeFlightHook.get().is_some()
            && hasC(c.unwrap(), CONFIG_VERDICT)
            && !hasS(el, STATUS_UNINITIALIZED)
            && stagedScreen(c.unwrap(), Some(el))?
            && { throwShown(el)?; true })
    {
        return Ok(el._value.get());
    }
    let pv = el._pendingValue.get().unwrap();
    // Writes that netted are no proposal (D-8, #4452), as in read's fast block.
    if !(cfg!(feature = "dev") && truthyLabel(&strictRead.get())) || el.is_computed() || { let v = el._value.get(); !pv.strict_eq(&v) || !pv.object_is(&v) } {
        stagedRead(c.unwrap(), Some(el))?;
    }
    if hasC(el, CONFIG_STAGED_ERROR) {
        let e = thrownOf(pv);
        if cfg!(feature = "dev") { dev::noteThrownRead(el, Some(e.clone())) }
        return Err(e);
    }
    Ok(pv)
}

// TEST: shadowRead ran `read` once under the shadow seat (seat.ts) and compared the served slot with the prediction.

/// A pass read a staging of this flush: the seam decides (D-25). Not a node born staged (#3969).
pub fn stagedRead(c: &N, el: Option<&N>) -> R<()> {
    if !el.is_some_and(|el| hasS(el, STATUS_UNINITIALIZED)) {
        // Lane work that was served a flight's committed value now reads a staging: it throws (#4859).
        if let Some(h) = laneServedHook.get() { if passLane.get().is_some() { h(c, None, false)?; } }
        orF(c, REACTIVE_STAGED_READ);
        // TEST: shadowExternalRaise(c, RAISE_FL).
        // A verdict effect's staging read is the frame's, re-derived once if the flush parks (D-22, D-25).
        if laneSeamsHook.get().is_some() && (passLane.get().is_some() || (c._type.get() != 0 && hasC(c, CONFIG_VERDICT))) {
            stagedReaders.with(|s| s.push(c.clone()));
        }
    }
    Ok(())
}

/// A verdict reader's plain read of a staged node sees the screen once the frame has a transaction (D-25, #3322).
pub fn stagedScreen(c: &N, el: Option<&N>) -> R<bool> {
    let Some(ft) = flushTransaction.get() else { return Ok(false) };
    if bornInto(c, &ft)
        || el.map_or(0, |e| e._config.get() & (CONFIG_HELD | CONFIG_OVERRIDE)) == CONFIG_HELD
        // This flush's own write read by a pass with an inherited posture is the frame's derivation (D-25, #4544).
        || (observeFlightHook.get().is_some() && holdStagingHook.get().is_some_and(|h| h(c, el)))
    {
        return Ok(false);
    }
    // Content a display-ahead gate opens is a mount (#4806), but not under the pass's own `isPending` window
    // (F-6, D-23, #4966).
    if laneStageHook.get().is_some() && el.is_some() && fresh.get() && (c._flags.get() >> WINDOW_KINDS) != 1 {
        if let Some(l) = passLane.get() { l._opened.set(Some(1)) }
    }
    staleReader(c, &ft);
    Ok(true)
}

pub fn ownedScopeWriteMessage(owner: &N) -> String {
    match owner._name.get().to_option() {
        Some(name) if !name.is_empty() => format!("{REACTIVE_WRITE_IN_OWNED_SCOPE_SIGNAL_MESSAGE} (in {name})"),
        _ => REACTIVE_WRITE_IN_OWNED_SCOPE_SIGNAL_MESSAGE.to_string(),
    }
}

/// A write inside a recompute outside a flush is promoted at that pass's end.
pub fn notePromotedWrite(el: &N) {
    if globalQueue()._running.get() || hasC(el, CONFIG_PROMOTED) { return }
    orC(el, CONFIG_PROMOTED);
    promotedWrites.with(|p| p.push(el.clone()));
}

/// The first write during snapshot capture to a plain user signal records the pre-write value.
pub fn captureWriteSnapshot(el: &N, current: Value) {
    if hasC(el, CONFIG_NO_SNAPSHOT) || el.is_computed() || el._x.get().is_some_and(|x| x._snapshotValue.with(|s| s.is_some())) {
        return;
    }
    takeSnapshot(el, current);
}

fn takeSnapshot(el: &N, value: Value) {
    ext(el)._snapshotValue.set(Some(if value.is_undefined() { Value::new(NoSnapshot) } else { value }));
    orC(el, CONFIG_HAS_SNAPSHOT);
    snapshotSources.get().expect("snapshot capture is active").add(el.clone());
}

port::thread_local! {
    /// Called before every signal or store write while set (the server-components client).
    pub static writeHook: Slot<Option<WriteHook>> = const { Slot::new(None) };
}
/// @internal
pub fn setWriteHook(hook: Option<WriteHook>) { writeHook.set(hook) }

/// The one guarded comparator call: a comparator that read unresolved async reports a change (#4111); any other
/// throw is `el`'s error, answered "same" (D-38, #2837). @internal
pub fn isSame(el: &N, a: &Value, b: &Value) -> R<bool> {
    let eq = el._equals.get();
    if eq.as_ref().is_some_and(|f| f.same(&isEqualFn())) { return Ok(a.strict_eq(b)) }
    match eq {
        None => Ok(false),
        Some(f) => match f(a, b) {
            Ok(v) => Ok(v),
            Err(e) => {
                // A comparator's throw is `el`'s, not a catch in the running pass (D-42).
                if cfg!(feature = "dev") { dev::forgetThrownRead() }
                if !e.is::<NotReadyError>() {
                    notifyStatus(el, STATUS_ERROR, Some(e))?;
                    return Ok(true);
                }
                Ok(false)
            }
        },
    }
}

// OBSERVE: `landing`/`landed` and `landThroughSetSignal(el, value)` let an async landing through `setSignal` report
// itself as `asyncLanded`, not `write`.

/// Writes a signal or computation: stages the value, walks the subscribers and schedules a flush.
pub fn setSignal(el: &N, v: WriteArg) -> R<Value> {
    if let Some(h) = writeHook.get() { h(Some(WriteSubject::Node(el)))? }
    if cfg!(feature = "dev") { if let Some(ctx) = context.get() {
        if !hasC(el, CONFIG_OWNED_WRITE) && !hasC(&ctx, CONFIG_CHILDREN_FORBIDDEN) && disposalDepth.get() == 0 && !inRefCallback() {
            dev::emitDiagnostic("REACTIVE_WRITE_IN_OWNED_SCOPE", "write", "error", REACTIVE_WRITE_IN_OWNED_SCOPE_SIGNAL_MESSAGE);
            return Err(Thrown::new(JsError(ownedScopeWriteMessage(&ctx))));
        }
    } }

    let currentValue = el._pendingValue.get().unwrap_or_else(|| el._value.get());

    let v = match v { WriteArg::Value(v) => v, WriteArg::Update(f) => f(currentValue.clone())? };

    // A write landing on a guess is its truth (F-11); one on a lane's derivation is the lane's staging.
    if let Some(h) = laneWriteHook.get() { if hasC(el, CONFIG_OVERRIDE) { return h(el, v) } }
    // A write to a held slot is a second proposal: the writer's tick joins the hold, before the equality gate (D-8).
    if hasC(el, CONFIG_HELD) { joinFuture(Some(&txOf(el))) }
    // The first commit has no previous value. A write over a shown error is a change (D-41). `custom` is taken once
    // for the gate and the netting; without the engine it is `null`.
    let custom: Option<bool> = if observeFlightHook.get().is_some() { Some(!el._equals.get().is_some_and(|f| f.same(&isEqualFn()))) } else { None };
    let valueChanged = hasS(el, STATUS_UNINITIALIZED)
        || el._x.get().is_some_and(|x| x._shownError.with(|e| e.is_some()))
        || (if custom == Some(false) { !currentValue.strict_eq(&v) } else { !isSame(el, &currentValue, &v)? });
    if !valueChanged { return Ok(v) }

    // OBSERVE: a committed write begins a re-run chain; a landing reports itself.

    // A write during snapshot capture to a source created before capture captures the pre-write value now.
    if snapshotCaptureActive.get() { captureWriteSnapshot(el, currentValue.clone()) }

    let wasStaged = el._pendingValue.with(|p| p.is_some());
    if !wasStaged { queuePendingNode(el) }
    // F-10: a held node rewritten outside a flush keeps its flushed staging.
    else if hasC(el, CONFIG_HELD) && !globalQueue()._running.get() { stashFlushed(el) }
    // A staged rewrite equal to the committed value nets to it (D-8, #4483).
    let nets = custom == Some(true)
        && wasStaged
        && !(hasS(el, STATUS_UNINITIALIZED) || el._x.get().is_some_and(|x| x._shownError.with(|e| e.is_some())))
        && isSame(el, &el._value.get(), &v)?;
    el._pendingValue.set(Some(if nets { el._value.get() } else { v.clone() }));
    // TEST: devTrackHeldPending.
    if context.get().is_some() { notePromotedWrite(el) }

    // `_time` is computed-only.
    if el.is_computed() { el._time.set(clock.get()) }
    // A re-write whose subscribers were walked with nothing recomputed or linked since re-stages and stops.
    if wasStaged && el._notifiedAt.get() == notifyEpoch.get() as i32 { return Ok(v) }
    insertSubs(el);
    schedule();
    Ok(v)
}

/// User-facing setter for the memo form of `createSignal(fn)`: stages like any write (D-8, CS-R31).
pub fn setMemo(el: &N, v: WriteArg) -> R<Value> {
    // Is `el`'s staging a derivation another transaction holds? Then a setter composes on the committed frame (D-8, #3612).
    let held = hasC(el, CONFIG_HELD) && !hasF(el, REACTIVE_MANUAL_WRITE) && Some(txOf(el)) != flushTransaction.get();
    let mut v = v;
    if held { if let WriteArg::Update(f) = &v {
        let value = f(el._value.get())?;
        v = WriteArg::Value(value);
    } }
    // A write replaces a failed derivation's outcome without re-running `_fn`: clear STATUS_ERROR (#4110). The error
    // shows until the write commits (D-41).
    if hasS(el, STATUS_ERROR) {
        let x = el._x.get().expect("an errored node has `_x`");
        x._shownError.set(x._error.get());
        notifyStatus(el, STATUS_NONE, None)?;
    }
    let v = setSignal(el, v)?;
    // A write replaces a staged error (D-41).
    offC(el, CONFIG_STAGED_ERROR);
    if held {
        // The staging it replaced came from inputs the writer never saw: the hold re-derives over the write (D-8).
        el._flags.set((el._flags.get() & !REACTIVE_CHECK) | REACTIVE_DIRTY);
        insertIntoHeap(el, &dirtyQueue());
        schedule();
    } else if el._pendingValue.with(|p| p.is_some()) {
        orF(el, REACTIVE_MANUAL_WRITE)
    }
    Ok(v)
}

pub fn runWithOwner<T>(owner: Option<N>, f: impl FnOnce() -> R<T>) -> R<T> {
    if cfg!(feature = "dev") { if let Some(o) = &owner { if o._flags.get() & REACTIVE_DISPOSED != 0 {
        dev::reportDiagnostic("RUN_WITH_DISPOSED_OWNER", "owner", "warn",
            "[RUN_WITH_DISPOSED_OWNER] runWithOwner called with a disposed owner. Children created inside will never be disposed.");
    } } }
    let oldContext = context.get();
    let prevTracking = tracking.get();
    context.set(owner);
    tracking.set(false);
    let r = f();
    context.set(oldContext);
    tracking.set(prevTracking);
    r
}

/// Runs `fn` with `stale` set to `set` (default `true`).
pub fn staleValues<T>(f: impl FnOnce() -> R<T>, set: bool) -> R<T> {
    let prevStale = stale.get();
    stale.set(set);
    let r = f();
    stale.set(prevStale);
    r
}

/// Core half of `refresh()`: marks the next recompute a quiet re-ask and schedules it. `check`: the owned-scope
/// check alone (#5094). Throws REACTIVE_WRITE_IN_OWNED_SCOPE in dev.
pub fn markRefresh(node: &N, check: bool) -> R<()> {
    if cfg!(feature = "dev") { if let Some(ctx) = context.get() {
        if !hasC(node, CONFIG_OWNED_WRITE) && !hasC(&ctx, CONFIG_CHILDREN_FORBIDDEN) && disposalDepth.get() == 0 && !inRefCallback() {
            dev::emitDiagnostic("REACTIVE_WRITE_IN_OWNED_SCOPE", "write", "error", REACTIVE_WRITE_IN_OWNED_SCOPE_REFRESH_MESSAGE);
            return Err(Thrown::new(JsError(REACTIVE_WRITE_IN_OWNED_SCOPE_REFRESH_MESSAGE.into())));
        }
    } }
    if !check && node.is_computed() && !hasF(node, REACTIVE_DISPOSED) {
        // A refresh in a manual write's frame re-asks with the write as `prev` (D-8, #3026); the next pass's flight
        // is a quiet re-ask (F-9), unless an input changed this tick.
        let f = node._flags.get();
        node._flags.set(
            (f & !REACTIVE_CHECK) | REACTIVE_DIRTY | (if (f & (REACTIVE_DIRTY | REACTIVE_CHECK | REACTIVE_IN_HEAP)) != 0 { 0 } else { REACTIVE_REASK }),
        );
        // OBSERVE: a refresh is a root cause (`attrHooks.refreshed`).
        insertIntoHeap(node, &dirtyQueue());
        schedule();
    }
    Ok(())
}
