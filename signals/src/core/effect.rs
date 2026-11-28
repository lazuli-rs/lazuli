//! Port of `src/core/effect.ts`: effects (render, user) and tracked effects, the leaves of the graph, and their runs.
//! The `Effect` / `TrackedEffect` fields (`_effectFn`, `_errorFn`, `_modified`, `_prevValue`, `_type`,
//! `_boundRunEffect`, `_run`) are on `types::Node`.
#![allow(non_snake_case, dead_code, unused_variables)]
use super::constants::*;
use super::core::{computed, createEffectNode, enterCallback, exitCallback, ext, recompute, setEffectStatusNotify,
    setStrictRead, staleValues, strictReadEvent, EffectFn, ErrorFn};
use super::error::{unwrapStatusError, StatusError};
use super::graph::trimStaleDeps;
use super::heap::enqueueSub;
use super::scheduler::{_hitUnhandledAsync, applyStaged, attachHook, consoleError, errorSource, globalQueue,
    haltReactivity, haltReactivityAt, heldRunHook, notifyEpoch, queueAt, queueEffectRun, queueEvent,
    resetUnhandledAsync, schedule, setEffectCallback, setTrackedQueueCallback, txOf, QueueCallback, ANY_EVENT};
use super::types::{disposable, ComputeFn, Disposable, NodeOptions, N};
use super::{Global, R};
use port::{Func, Slot, Thrown, Value};
use std::cell::Cell;
use std::rc::Rc;

/// `() => void | (() => void)`: a tracked effect's body
pub type TrackedFn = Func<dyn Fn() -> R<Option<Disposable>>>;

/// `options?: NodeOptions<any> & { user?: boolean; defer?: boolean; schedule?: boolean }`
#[derive(Clone, Default)]
pub struct EffectOptions {
    pub node: NodeOptions,
    pub user: bool,
    pub defer: bool,
    pub schedule: bool,
}

const NO_OWNER_EFFECT_MESSAGE: &str = "[NO_OWNER_EFFECT] Effects created outside a reactive context will never be disposed";

/// Effects are the leaf nodes of the graph: when their sources change they are queued to re-run.
pub fn effect(compute: ComputeFn, effect: EffectFn, error: Option<ErrorFn>, options: Option<EffectOptions>) -> R<()> {
    let isUser = options.as_ref().is_some_and(|o| o.user);
    let node = createEffectNode(compute, effect, error, if isUser { EFFECT_USER } else { EFFECT_RENDER }, options.as_ref().map(|o| &o.node))?;
    recompute(&node, true)?;
    // A first pass that read a staged value was staged itself; the commit replays this effect (F-7). A lane's
    // node's run is the lane's: queued into its own pass's lane (F-6/F-7). `defer` skips the first run; a node born
    // staged applies its staged first value now (#4543, #4556; D-12). A lane's node queues none (#4557).
    if options.as_ref().is_some_and(|o| o.defer) {
        applyStaged(&node);
    } else if node._pendingValue.with(|p| p.is_none()) {
        if node._x.get().and_then(|x| x._transaction.get()).is_some_and(|t| t._lane.get())
            || node._type.get() == EFFECT_USER
            || options.as_ref().is_some_and(|o| o.schedule)
        {
            let n = node.clone();
            // `node._x?._transaction`: no `_x` is `undefined` (the default lane), else the transaction or null
            globalQueue().enqueue(node._type.get(), Func::from_rc(Rc::new(move |ty: u32| runEffect(&n, ty))),
                node._x.get().map(|x| x._transaction.get()));
        } else {
            // Type 0: the synchronous first render, not a queued run (D-19).
            runEffect(&node, 0)?;
        }
    }
    if cfg!(feature = "dev") && node._parent.with(|p| p.is_none()) {
        // (`data: { effectType: "effect" }`)
        super::dev::reportDiagnosticAt("NO_OWNER_EFFECT", "lifecycle", "warn", NO_OWNER_EFFECT_MESSAGE, &node);
    }
    Ok(())
}

/// `undefined` thrown (an error slot read empty)
fn undefinedThrown() -> Thrown { Thrown::new(port::Undefined) }

/// The shared effect status notifier (`this`: the effect).
fn notifyEffectStatus(this: &N) -> R<()> {
    let actualStatus = this._statusFlags.get();
    let actualError = this._x.get().and_then(|x| x._error.get());
    if actualStatus & STATUS_ERROR != 0 {
        globalQueue().notify(this, STATUS_PENDING, 0, None)?;
        if this._type.get() == EFFECT_USER {
            // The error handler is the error arm of the effect phase (#2840): queued like the effect function.
            // (Re-read: the boundary notify above can run a redraw.)
            if this._statusFlags.get() & STATUS_ERROR != 0 { queueEffectRun(this) }
            return Ok(());
        }
        // Dev locates the halt at the node that threw (the StatusError's source); the rethrow is the user's error.
        let e = actualError.unwrap_or_else(undefinedThrown);
        let subject = if cfg!(feature = "dev") { e.downcast_ref::<StatusError>().map(|s| s.source.clone()) } else { None };
        escalate(this, unwrapStatusError(e), subject)
    } else if this._type.get() == EFFECT_USER {
        // A run owed for a pass a new question has since made pending is void (F-1, F-2); a quiet re-ask keeps it (F-9).
        if actualStatus & STATUS_PENDING != 0
            && this._modified.get()
            && !actualError.as_ref().and_then(errorSource).and_then(|s| s._x.get()).is_some_and(|x| x._reask.get())
        {
            this._modified.set(false);
            ext(this)._blocked.set(Some(true));
        }
        Ok(())
    } else if this._type.get() == EFFECT_RENDER {
        globalQueue().notify(this, STATUS_PENDING | STATUS_ERROR, actualStatus, actualError)?;
        if cfg!(feature = "dev") && _hitUnhandledAsync.get() && resetUnhandledAsync() {
            // A consistent FYI, once per mount (#2822).
            super::dev::reportDiagnosticAt("ASYNC_OUTSIDE_LOADING_BOUNDARY", "async", "warn",
                "[ASYNC_OUTSIDE_LOADING_BOUNDARY] An async value was read outside a Loading boundary. The root mount will be deferred until all pending async settles.",
                this);
        }
        Ok(())
    } else {
        Ok(())
    }
}

/// An effect's error no boundary takes halts the system (boundary-or-halt): halted with `cause` and rethrown; dev
/// locates it at `subject` (default: the effect).
fn escalate(node: &N, cause: Thrown, subject: Option<N>) -> R<()> {
    if !globalQueue().notify(node, STATUS_ERROR, STATUS_ERROR, None)? {
        if cfg!(feature = "dev") { haltReactivityAt(Some(cause.clone()), Some(subject.unwrap_or_else(|| node.clone()))) }
        else { haltReactivity(Some(cause.clone())) }
        return Err(cause);
    }
    Ok(())
}

/// One run of an effect. `type` 0 is the synchronous first render on creation (D-19). `GlobalQueue._runEffect`.
pub fn runEffect(node: &N, r#type: u32) -> R<()> {
    if !node._modified.get() || node._flags.get() & REACTIVE_DISPOSED != 0 { return Ok(()) }
    // A queued run behind a fallback waits for the reveal (#4343); `_modified` stays set.
    if r#type != 0 && heldRunHook.get().is_some_and(|h| h(node)) { return Ok(()) }
    // An attach whose subtree holds a hole born into an open hold waits for that hold (#4574).
    if r#type != 0 && attachHook.get().is_some_and(|h| h(node)) { return Ok(()) }
    // Error arm (#2840), user effects only: the handler runs in this imperative scope; no handler: log. A handler
    // throw escalates like any effect-phase throw.
    if node._statusFlags.get() & STATUS_ERROR != 0 && node._type.get() == EFFECT_USER {
        let err = unwrapStatusError(node._x.get().and_then(|x| x._error.get()).unwrap_or_else(undefinedThrown));
        node._prevValue.set(node._value.get());
        node._modified.set(false);
        let r = match node._errorFn.get() {
            Some(f) => {
                let n = node.clone();
                f(err, disposable(move || {
                    let prevCleanup = n._cleanup.get();
                    n._cleanup.set(None);
                    if let Some(c) = prevCleanup { c()? }
                    Ok(())
                })).map(|_| ())
            }
            None => { consoleError("", Some(&err)); Ok(()) }
        };
        if let Err(error) = r {
            // (D-42, dev: escalated, not caught.)
            if cfg!(feature = "dev") { super::dev::forgetThrownRead() }
            escalate(node, error, None)?;
        }
        return Ok(());
    }
    // Captured before the callback: its own throw errors the node, but the compute pass was clean.
    let cleanPass = !node._x.get().is_some_and(|x| x._error.with(|e| e.is_some()));
    let mut prevStrictRead = None;
    let mut prevStrictReadEvent = None;
    if cfg!(feature = "dev") {
        prevStrictReadEvent = strictReadEvent.get();
        prevStrictRead = setStrictRead(Some("an effect callback".into()), queueEvent.get());
        setEffectCallback(true, queueEvent.get(), None);
        enterCallback();
    }
    // OBSERVE: attrHooks.effectRunStart(node)
    let prevCleanup = node._cleanup.get();
    node._cleanup.set(None);
    let r = (|| -> R<()> {
        if let Some(c) = prevCleanup { c()? }
        let nextCleanup = node._effectFn.get().unwrap()(node._value.get(), node._prevValue.get())?;
        // (The dev "invalid cleanup value" throw cannot happen: the type is a function or none.)
        // The final cleanup is invoked by disposeChildren at true disposal.
        node._cleanup.set(nextCleanup);
        Ok(())
    })();
    let r = match r {
        Err(error) => {
            // (D-42, dev: as above — a boundary takes it or the system halts.)
            if cfg!(feature = "dev") { super::dev::forgetThrownRead() }
            ext(node)._error.set(Some(Thrown::traced(StatusError::new(node.clone(), error.clone()))));
            node._statusFlags.set(node._statusFlags.get() | STATUS_ERROR);
            escalate(node, error, None)
        }
        ok => ok,
    };
    // finally
    if cfg!(feature = "dev") {
        setStrictRead(prevStrictRead, prevStrictReadEvent);
        setEffectCallback(false, Some(ANY_EVENT()), None);
        exitCallback();
    }
    node._prevValue.set(node._value.get());
    node._modified.set(false);
    // The run applied: the compute pass's stale dependency tail goes (D-10, #3438).
    if cleanPass { trimStaleDeps(node) }
    // OBSERVE: attrHooks.effectRunEnd(node)
    r
}

/// Internal tracked effect - bypasses heap, goes directly to effect queue. Runs as a leaf owner: child primitives
/// and onCleanup are forbidden (dev throws). Uses stale reads.
pub fn trackedEffect(f: TrackedFn, options: Option<NodeOptions>) -> R<()> {
    // A run owed at a hold's landing (#4607): `land`, made on first need, is queued with the hold's stashed runs;
    // `owed` dedups it.
    let owed = Rc::new(Cell::new(false));
    let land: Rc<Slot<Option<QueueCallback>>> = Rc::new(Slot::new(None));
    let nodeCell: Rc<Slot<Option<N>>> = Rc::new(Slot::new(None));
    let runCell: Rc<Slot<Option<Disposable>>> = Rc::new(Slot::new(None));
    let run: Disposable = {
        let (owed, land, nodeCell, runCell) = (owed.clone(), land.clone(), nodeCell.clone(), runCell.clone());
        disposable(move || {
            let node = nodeCell.get().unwrap();
            // `_modified` collapses the several passes of one flush into one run.
            if !node._modified.get() || node._flags.get() & REACTIVE_DISPOSED != 0 { return Ok(()) }
            if heldRunHook.get().is_some_and(|h| h(&node)) { return Ok(()) }
            if cfg!(feature = "dev") { setTrackedQueueCallback(true) }
            let epoch = notifyEpoch.get();
            owed.set(false);
            let r = (|| { node._modified.set(false); recompute(&node, false) })();
            if cfg!(feature = "dev") { setTrackedQueueCallback(false) }
            r?;
            // A dep this run was served the committed value of (D-29) while a different value is staged commits
            // without a notify to it: re-run where that value commits (F-1).
            let mut d = node._deps.get();
            while let Some(l) = d {
                let dep = &l._dep;
                if let Some(pv) = dep._pendingValue.get() {
                    if dep._config.get() & CONFIG_OVERRIDE == 0 && { let v = dep._value.get(); !pv.strict_eq(&v) || !pv.object_is(&v) } {
                        // Held: re-run at its hold's landing (#4607, D-9, D-29).
                        if dep._config.get() & CONFIG_HELD != 0 {
                            if !owed.get() {
                                owed.set(true);
                                let lf = match land.get() {
                                    Some(lf) => lf,
                                    None => {
                                        let (owed, nodeCell, runCell) = (owed.clone(), nodeCell.clone(), runCell.clone());
                                        let lf: QueueCallback = Func::from_rc(Rc::new(move |_: u32| {
                                            if owed.get() {
                                                nodeCell.get().unwrap()._modified.set(true);
                                                runCell.get().unwrap()()?;
                                            }
                                            Ok(())
                                        }));
                                        land.set(Some(lf.clone()));
                                        lf
                                    }
                                };
                                queueAt(&txOf(dep)._queues.get(), (EFFECT_USER - 1) as usize).push(lf);
                            }
                        }
                        // Staged this flush: the next round commits it (#4606, #3006).
                        else if dep._notifiedAt.get() <= epoch as i32 || dep.is_computed() {
                            enqueueSub(&node);
                            schedule();
                            // The re-run re-checks every dep, held ones included.
                            break;
                        }
                    }
                }
                d = l._nextDep.get();
            }
            Ok(())
        })
    };
    runCell.set(Some(run.clone()));

    let mut opts = options.clone().unwrap_or_default();
    opts.lazy = true;
    let nc = nodeCell.clone();
    let node = computed(Func::from_rc(Rc::new(move |_prev: Option<Value>| {
        let node = nc.get().unwrap();
        let prevCleanup = node._cleanup.get();
        node._cleanup.set(None);
        if let Some(c) = prevCleanup { c()? }
        let cleanup = staleValues(|| f(), true)?;
        node._cleanup.set(cleanup);
        Ok(Value::undefined())
    })), Some(&opts))?;
    nodeCell.set(Some(node.clone()));

    node._cleanup.set(None);
    node._config.set((node._config.get() & !CONFIG_AUTO_DISPOSE) | CONFIG_CHILDREN_FORBIDDEN);
    node._modified.set(true);
    node._type.set(EFFECT_TRACKED);
    // relabel `_name` "trackedEffect" when no name was given (observe tier, on with `dev`)
    if cfg!(feature = "dev") && options.as_ref().map_or(true, |o| o.name.is_none()) { node._name.set(port::MaybeStr::of("trackedEffect")) }
    // Status dispatch rides the shared notifier (statusNotifierOf keys off _type).
    node._run.set(Some(run));
    // The first run rides the heap like every wake (GlobalQueue._update).
    enqueueSub(&node);
    schedule();

    if cfg!(feature = "dev") && node._parent.with(|p| p.is_none()) {
        // (`data: { effectType: "trackedEffect" }`)
        super::dev::reportDiagnosticAt("NO_OWNER_EFFECT", "lifecycle", "warn", NO_OWNER_EFFECT_MESSAGE, &node);
    }
    Ok(())
}

/// effect.ts's module evaluation: `setEffectStatusNotify(notifyEffectStatus)`. (`GlobalQueue._runEffect =
/// runEffect`: the scheduler calls `runEffect` directly.) Called by core.rs `init()`.
pub fn install() { setEffectStatusNotify(Func::from_rc(Rc::new(notifyEffectStatus))) }
