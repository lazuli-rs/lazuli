//! Port of `src/signals.ts`: the public primitives (`createSignal`, `createMemo`, `createEffect`, ...) over the core.
//!
//! The API is JS-shaped, typed at the `Value` level for Rust callers (a typed `Signal<T>` layer and the JS bindings
//! wrap it later):
//! * an accessor is a [`SourceAccessor`] (the node, which is the TypeScript's `[$REFRESH]`, and `get()`, which is
//!   calling it: `read(node)`); a plain `() => T` is an [`Accessor`];
//! * a setter is a [`Setter`]: it takes a [`WriteArg`] (a value, or an updater `(prev) => next`); JS's `set()` with no
//!   argument is `WriteArg::Value(Value::undefined())`;
//! * the "a function or a value" overloads are separate functions: `createSignal(value)` / [`createWritableMemo`]
//!   (`createSignal(fn)`), [`createOptimistic`] / [`createOptimisticMemo`], `createEffect(compute, fn)` /
//!   [`createEffectBundle`] (`createEffect(compute, { effect, error })`), [`createReaction`] /
//!   [`createReactionBundle`];
//! * `Refreshable` targets (`refresh`, `affects`) are a [`Refreshable`]: an accessor, a store, or anything else.
use crate::core::constants::*;
use crate::core::core::{computed, inRefCallback, markRefresh, read, runWithOwner, setMemo, setSignal, signal, untrack,
    EffectFn, ErrorFn};
use crate::core::dev;
use crate::core::effect::{effect, trackedEffect, TrackedFn};
use crate::core::error::{unwrapStatusError, JsError, NotReadyError, TimeoutError};
use crate::core::guesses::optimisticWrite;
use crate::core::identities::signalHook;
use crate::core::owner::{cleanup, createRoot, dispose, getObserver, getOwner};
use crate::core::r#async::Flight;
use crate::core::scheduler::{dirtyQueue, flush, flushTransaction, globalQueue, joinFuture, passTx, resolveTx, schedule,
    staleReader, Tx, GlobalQueue__confirmed, GlobalQueue__lagging, GlobalQueue__truth, QueueCallback};
use crate::core::truth::{truthConfirmed, truthRead};
use crate::core::types::{disposable, ComputeFn, Disposable, NodeOptions, WriteArg, N};
use crate::core::{Global, R};
use port::{clear_timeout, queue_microtask, set_timeout, Func, Next, Out, Promise, Slot, Thrown, Timeout, Value};
use std::rc::Rc;

// ---- helpers (no TypeScript counterpart)

/// A throw out of a microtask has no caller: JS reports it as uncaught (Node exits). Same here (as scheduler.rs).
fn reportUncaught(e: Thrown) -> ! { panic!("uncaught (in microtask): {e:?}") }
/// `queueMicrotask(fn)` for a `fn` that can throw
fn queueMicrotaskR(f: impl FnOnce() -> R<()> + 'static) { queue_microtask(move || if let Err(e) = f() { reportUncaught(e) }) }
/// `throw new Error(message)`
fn jsError(message: &str) -> Thrown { Thrown::new(JsError(message.into())) }
/// JS truthiness of a value: `false`, `0`, `NaN`, `""` and `undefined` are falsy; any other value is truthy.
/// (`null` and `0n` have no `Value` representation yet.)
fn truthy(v: &Value) -> bool { v.truthy() }
/// `a === b` on two optional flights
fn sameFlight(a: &Option<Flight>, b: &Option<Flight>) -> bool {
    match (a, b) { (None, None) => true, (Some(a), Some(b)) => a.same(b), _ => false }
}
/// `throw el._x?._error` (a missing error throws `undefined`)
fn errorOf(el: &N) -> Thrown { el._x.get().and_then(|x| x._error.get()).unwrap_or_else(|| Thrown::new(Value::undefined())) }
fn func0(f: impl Fn() -> R<Value> + 'static) -> Accessor { Func::from_rc(Rc::new(f)) }

/// Low-level reactive-cleanup primitive: registers `fn` to run when the surrounding owner is disposed. Rare in 2.0
/// user code (use `onSettled` and return a cleanup); for library / custom-primitive internals. Outside an owner it is
/// a no-op (dev warns). Not allowed inside `createTrackedEffect` or `onSettled` (return a cleanup instead). Cleanups
/// run in unwind order: an owner's children are disposed before its own cleanups, later registrations first.
pub fn onCleanup(f: Disposable) -> R<Disposable> {
    if cfg!(feature = "dev") {
        let owner = getOwner();
        match &owner {
            None => {
                let message = "[NO_OWNER_CLEANUP] onCleanup called outside a reactive context will never be run";
                dev::reportDiagnostic("NO_OWNER_CLEANUP", "lifecycle", "warn", message);
            }
            Some(owner) if owner._config.get() & CONFIG_CHILDREN_FORBIDDEN != 0 || inRefCallback() => {
                let message = if inRefCallback() {
                    "[CLEANUP_IN_FORBIDDEN_SCOPE] Cannot use onCleanup inside a ref callback; register it in the factory that returns the ref (the component body)"
                } else {
                    "[CLEANUP_IN_FORBIDDEN_SCOPE] Cannot use onCleanup inside createTrackedEffect or onSettled; return a cleanup function instead"
                };
                // (`ownerId: owner.id, ownerName: owner._name`)
                dev::emitDiagnosticAt("CLEANUP_IN_FORBIDDEN_SCOPE", "lifecycle", "error", message, owner);
                return Err(jsError(message));
            }
            Some(_) => {}
        }
    }
    Ok(cleanup(f, getOwner()))
}

/// `Accessor<T> = () => T`: a zero-arg getter. Called in a tracking scope it subscribes the scope.
pub type Accessor = Func<dyn Fn() -> R<Value>>;

/// `SourceAccessor<T> = Refreshable<Accessor<T>>`: the accessor of a Solid node (`createSignal`, `createMemo`, ...).
/// `node` is the TypeScript's `fn[$REFRESH]`; `get()` is calling the accessor.
#[derive(Clone)]
pub struct SourceAccessor {
    /// `[$REFRESH]`: the node read
    pub node: N,
}
impl SourceAccessor {
    /// `accessor()`: `read(node)`
    pub fn get(&self) -> R<Value> { read(&self.node) }
    /// The accessor as a plain `Accessor` (a function; it loses `[$REFRESH]`)
    pub fn to_fn(&self) -> Accessor { let node = self.node.clone(); func0(move || read(&node)) }
}
#[cfg(not(limonite))]
impl port::Trace for SourceAccessor {
    fn trace(&self, t: &mut gcmodule::Tracer) { self.node.trace(t) }
    fn is_type_tracked() -> bool { true }
}

/// `accessor(node)`: `read.bind(null, node)` with `[$REFRESH] = node`
pub fn accessor(node: N) -> SourceAccessor { SourceAccessor { node } }

/// What `refresh()` and `affects()` take (`Refreshable<T>`, `Store<T>`, or what a caller passed instead): JS tells
/// them apart by `[$REFRESH]` / `[$TARGET]` on the value.
#[derive(Clone)]
pub enum Refreshable {
    /// A Solid source accessor (`typeof target === "function"`, carrying `[$REFRESH]`)
    Accessor(SourceAccessor),
    /// A store proxy (store/: not ported): `[$TARGET]`, and `[$REFRESH]` on a projected store
    Store(Value),
    /// Anything else: a wrapper function, an already-read value (no `[$REFRESH]`)
    Other(Value),
}
impl Refreshable {
    /// `target?.[$REFRESH]`
    fn refreshNode(&self) -> R<Option<N>> {
        match self {
            Refreshable::Accessor(a) => Ok(Some(a.node.clone())),
            Refreshable::Store(s) => storeRefreshNode(s),
            Refreshable::Other(_) => Ok(None),
        }
    }
}
/// `store[$REFRESH]`: a projected store's proxy answers with its family's node (store.ts's get trap); a plain store
/// with `undefined`
fn storeRefreshNode(store: &Value) -> R<Option<N>> {
    let Some(o) = port::Object::from_value(store) else { return Ok(None) };
    let v = o.get(&REFRESH_KEY())?;
    Ok(if v.is::<N>() { Some(v.get::<N>()) } else { None })
}

/// `Setter<T>`: takes a new value or an updater `(prev) => next` and returns the value written. To store a function
/// as the value itself, write it with an updater.
pub type Setter = Func<dyn Fn(WriteArg) -> R<Value>>;

/// `Signal<T> = [get: SourceAccessor<T>, set: Setter<T>]` (from `createSignal` / `createOptimistic`)
pub type Signal = (SourceAccessor, Setter);

/// `ComputeFunction<Prev, Next> = (v: Prev) => PromiseLike<Next> | AsyncIterable<Next> | Next`: returns a value, or a
/// flight (`Value::new(Flight::Promise(..))` / `Value::new(Flight::Iterable(..))`)
pub type ComputeFunction = ComputeFn;
/// `EffectFunction<Prev, Next> = (v: Next, p?: Prev) => (() => void) | void` (`p` absent is `undefined`)
pub type EffectFunction = EffectFn;

/// `EffectBundle<Prev, Next>`: `{ effect, error }`
#[derive(Clone)]
pub struct EffectBundle {
    pub effect: EffectFunction,
    /// Intercepts compute-phase errors (thrown by the compute function or arriving from upstream sources); not
    /// effect-phase throws. The error arm of the effect phase: same queue, same writable scope as `effect`, settled
    /// outcomes only.
    pub error: ErrorFn,
}

/// `BaseEffectOptions`: options shared by every effect primitive
#[derive(Clone, Default)]
pub struct BaseEffectOptions {
    /// Debug name (dev mode only)
    pub name: Option<String>,
    /// Source location (`file:line:col`), written by the compiler; dev and observe builds only
    pub loc: Option<String>,
}

/// `EffectOptions` (`createEffect`, `createRenderEffect`, `createReaction`): `BaseEffectOptions` and
#[derive(Clone, Default)]
pub struct EffectOptions {
    pub name: Option<String>,
    pub loc: Option<String>,
    /// Defers the initial effect execution until the next change
    pub defer: bool,
    /// Enqueues the initial effect callback through the effect queue instead of running it at creation, so the
    /// initial run takes part in transitions
    pub schedule: bool,
    /// Advanced: the compute returns synchronous values only (skips the async-shape probe)
    pub sync: bool,
    /// Advanced (integration tier): invisible to the hydration id scheme; for client-only effects created while
    /// hydrating
    pub transparent: bool,
}
impl EffectOptions {
    /// `{ ...options, user }` as effect.ts's options (`NodeOptions & { user, defer, schedule }`)
    fn core(options: Option<&EffectOptions>, user: bool, defer: Option<bool>) -> crate::core::effect::EffectOptions {
        let o = options.cloned().unwrap_or_default();
        crate::core::effect::EffectOptions {
            node: NodeOptions { name: o.name, loc: o.loc, sync: o.sync, transparent: o.transparent, ..NodeOptions::default() },
            user,
            defer: defer.unwrap_or(o.defer),
            schedule: o.schedule,
        }
    }
}

/// `SignalOptions<T>` (`createSignal(value)`, `createOptimistic(value)`): the fields of `NodeOptions` that apply are
/// `name`, `loc`, `equals` (`Some(None)` is `equals: false`: always notify), `ownedWrite` and `unobserved`. Solid
/// passes the options object to the core as it is; so does this port.
pub type SignalOptions = NodeOptions;

/// `MemoOptions<T>` (`createMemo`; with `SignalOptions`, the writable memos): the fields of `NodeOptions` that apply
/// are `id`, `name`, `loc`, `transparent`, `_plumbing`, `equals`, `unobserved`, `lazy` (defer the first computation
/// until read, and autodispose when unobserved), `sync`, and `loadingValue` (commit #0: a committed value the memo is
/// born with, shown until the compute's first answer lands, also its first `prev`).
pub type MemoOptions = NodeOptions;

// `NoInfer<T>`: a TypeScript inference device; nothing to port.

/// `createSignal(value, options?)` (and `createSignal()`: `value` is `Value::undefined()`): a plain signal.
///
/// ```text
/// const [count, setCount] = createSignal(0);
/// count(); setCount(1); setCount(c => c + 1);
/// ```
pub fn createSignal(value: Value, options: Option<&SignalOptions>) -> Signal {
    let node = signal(value, options);
    if cfg!(feature = "dev") { dev::registerGraph(&Value::keyed(node.clone()), getOwner()) } // (observe tier; dev includes it)
    if let Some(h) = signalHook.get() { h(crate::core::identities::Named::Signal(&node)) }
    let n = node.clone();
    (accessor(node), Func::from_rc(Rc::new(move |v: WriteArg| setSignal(&n, v))))
}

/// `createSignal(fn, options?)`: a writable memo. It derives from `fn` and can be written like a signal; a write
/// lands at once and never re-runs `fn` on its own; when a source changes, `fn` re-runs with the written value as
/// `prev`.
pub fn createWritableMemo(f: ComputeFunction, options: Option<&MemoOptions>) -> R<Signal> {
    let node = computed(f, options)?;
    node._config.set(node._config.get() & !CONFIG_AUTO_DISPOSE);
    let n = node.clone();
    Ok((accessor(node), Func::from_rc(Rc::new(move |v: WriteArg| setMemo(&n, v)))))
}

/// `createOptimistic(value, options?)` (and `createOptimistic()`): an optimistic signal. A write is a guess over the
/// transition of the frame it is made in, shown at once, reverting when the transition ends; outside such a frame
/// it is as if it never happened.
pub fn createOptimistic(value: Value, options: Option<&SignalOptions>) -> Signal {
    let node = signal(value, options);
    if cfg!(feature = "dev") { dev::registerGraph(&Value::keyed(node.clone()), getOwner()) } // (observe tier; dev includes it)
    let n = node.clone();
    (accessor(node), Func::from_rc(Rc::new(move |v: WriteArg| optimisticWrite(&n, v))))
}

/// `createOptimistic(fn, options?)`: the memo form. Its own recompute is the truth: equal to the guess it confirms
/// silently, different it corrects at the transition's commit.
pub fn createOptimisticMemo(f: ComputeFunction, options: Option<&MemoOptions>) -> R<Signal> {
    let node = computed(f, options)?;
    node._config.set(node._config.get() & !CONFIG_AUTO_DISPOSE);
    let n = node.clone();
    Ok((accessor(node), Func::from_rc(Rc::new(move |v: WriteArg| optimisticWrite(&n, v)))))
}

/// Creates a readonly derived reactive memoized signal: `createMemo(compute, options?)`. `compute` receives its
/// previous value (the `loadingValue` first, if given). An async compute's reads surface as pending.
pub fn createMemo(compute: ComputeFunction, options: Option<&MemoOptions>) -> R<SourceAccessor> {
    Ok(accessor(computed(compute, options)?))
}

const MISSING_EFFECT_FN_MESSAGE: &str = concat!(
    "[MISSING_EFFECT_FN] createEffect requires both a compute function and an effect function. ",
    "Use `createEffect(() => signal(), value => doWork(value))`. ",
    "If you want a derived value, use `createMemo`. ",
    "If you want a one-shot side effect, just call the function directly."
);
/// Dev `MISSING_EFFECT_FN` (`effectFn === undefined`): a Rust caller cannot leave `effectFn` out; the JS bindings,
/// whose callers can, call this (in dev) and throw what it returns, before `createEffect`.
pub fn missingEffectFn() -> Thrown {
    dev::emitDiagnostic("MISSING_EFFECT_FN", "lifecycle", "error", MISSING_EFFECT_FN_MESSAGE);
    jsError(MISSING_EFFECT_FN_MESSAGE)
}

/// Creates a reactive effect with separate compute and effect phases: `createEffect(compute, effectFn, options?)`.
/// `compute(prev)` runs reactively (put the reactive reads there); `effectFn(next, prev)` runs imperatively after the
/// queue flushes and may return a cleanup. Without an `error` handler (see [`createEffectBundle`]) a compute-phase
/// error is logged and the run skipped. An effect-phase throw escalates to the nearest error boundary (or halts).
pub fn createEffect(compute: ComputeFunction, effectFn: EffectFunction, options: Option<&EffectOptions>) -> R<()> {
    // (dev MISSING_EFFECT_FN: see `missingEffectFn`.) `effectFn.effect || effectFn`, `effectFn.error` (none)
    effect(compute, effectFn, None, Some(EffectOptions::core(options, true, None)))
}

/// `createEffect(compute, { effect, error }, options?)`: `error` intercepts compute-phase errors (see
/// [`EffectBundle`]); rethrowing from it escalates to the nearest error boundary.
pub fn createEffectBundle(compute: ComputeFunction, effectFn: EffectBundle, options: Option<&EffectOptions>) -> R<()> {
    effect(compute, effectFn.effect, Some(effectFn.error), Some(EffectOptions::core(options, true, None)))
}

/// Creates a reactive computation that runs during the render phase: `createRenderEffect(compute, effectFn,
/// options?)`. Same split as `createEffect`, scheduled inside the render queue. For renderer plumbing.
pub fn createRenderEffect(compute: ComputeFunction, effectFn: EffectFunction, options: Option<&EffectOptions>) -> R<()> {
    effect(compute, effectFn, None, Some(EffectOptions::core(options, false, None)))
}

/// Creates a tracked reactive effect where tracking and side effects happen in the same scope:
/// `createTrackedEffect(compute, options?)`. `compute` may return a cleanup.
///
/// Deprecated in Solid: use `createEffect(compute, effect)`, or `onSettled` for one-time DOM work. It may run several
/// times for one change or tear; writes in it are queued into the same flush's continuation; `flush()` cannot be
/// called from inside it.
pub fn createTrackedEffect(compute: TrackedFn, options: Option<&BaseEffectOptions>) -> R<()> {
    trackedEffect(compute, options.map(|o| NodeOptions { name: o.name.clone(), loc: o.loc.clone(), ..NodeOptions::default() }))
}

/// `track(() => { reactive reads })`: arms a reaction (`createReaction`'s result)
pub type Reaction = Func<dyn Fn(Func<dyn Fn() -> R<()>>) -> R<()>>;

/// Creates a reactive computation that runs after the render phase with flexible tracking:
/// `const track = createReaction(effectFn, options?); track(() => { reactive reads })`. `effectFn` is called (with
/// no arguments: `undefined`, `undefined`) once when what the last `track` read is invalidated; `track` again to
/// re-arm.
pub fn createReaction(effectFn: EffectFunction, options: Option<&EffectOptions>) -> Reaction {
    reaction(effectFn, None, options)
}

/// `createReaction({ effect, error }, options?)`
pub fn createReactionBundle(effectFn: EffectBundle, options: Option<&EffectOptions>) -> Reaction {
    reaction(effectFn.effect, Some(effectFn.error), options)
}

/// `createReaction`'s body: `effect` is `effectFn.effect || effectFn`, `error` is `effectFn.error`.
fn reaction(effectFn: EffectFn, error: Option<ErrorFn>, options: Option<&EffectOptions>) -> Reaction {
    let cl: Rc<Slot<Option<Disposable>>> = Rc::new(Slot::new(None));
    {
        let cl = cl.clone();
        cleanup(disposable(move || match cl.get() { Some(c) => c(), None => Ok(()) }), getOwner());
    }
    let owner = getOwner();
    // The currently armed effect node. `track()` replaces the previous subscription (1.x semantics): without
    // disposing the superseded arm, its sources stayed live (firing the callback for replaced dependencies), each
    // accumulated arm delivered its own fire, and un-fired arms leaked as live effect nodes until the owner
    // disposed (#2861).
    let arm: Rc<Slot<Option<N>>> = Rc::new(Slot::new(None));
    let options = EffectOptions::core(options, true, Some(true));
    Func::from_rc(Rc::new(move |tracking: Func<dyn Fn() -> R<()>>| {
        if let Some(a) = arm.get() {
            dispose(&a);
            arm.set(None);
        }
        let (arm1, arm2, cl, effectFn, error, options) = (arm.clone(), arm.clone(), cl.clone(), effectFn.clone(), error.clone(), options.clone());
        runWithOwner(owner.clone(), move || {
            effect(
                Func::from_rc(Rc::new(move |_prev: Option<Value>| {
                    let node = getOwner().expect("createReaction: an effect's compute runs under the effect");
                    arm1.set(Some(node.clone()));
                    tracking()?;
                    Ok(Value::new(node))
                })),
                Func::from_rc(Rc::new(move |node: Value, _prev: Value| {
                    arm2.set(None);
                    if let Some(c) = cl.get() { c()? }
                    let cleanup = effectFn(Value::undefined(), Value::undefined())?;
                    // (dev: "Reaction callback returned an invalid cleanup value": a typed return is a cleanup or
                    // none.)
                    cl.set(cleanup);
                    dispose(&node.get::<N>());
                    Ok(None)
                })),
                error,
                Some(options),
            )
        })
    }))
}

/// `onValue: (v: T) => void` of `watch`
type OnValue = Func<dyn Fn(Value) -> R<()>>;
/// `onError: (e: unknown) => void` of `watch`
type OnError = Func<dyn Fn(Thrown) -> R<()>>;
/// `inPass?: (v: T) => void` of `watch`
type InPass = Func<dyn Fn(&Value)>;

/// A promise over a reactive expression (`resolve`, `until`, `refresh`'s waiter): a pass that runs the expression
/// and delivers what it read on a microtask. Not an effect: a flush parked by the action `yield`ing on this promise
/// stashes its effect runs with the transaction (#2930); the heap runs a pass parked or not. A pending read re-runs
/// it when the source lands; the expression throwing settles the rejection. By posture (#3482, #3490):
/// - the reader of the transaction it was created in (`own`: an action's body, a `refresh()` called there) delivers
///   that frame — the staged landing an action holds;
/// - a mainline reader whose pass read a frame another transaction holds joined it (L2, born held — F-7) and
///   delivers at that commit: the committed view, never a foreign hold's unrevealed frame.
///
/// `own` defaults to `flushTransaction` in the TypeScript; callers here pass it.
fn watch(f: Accessor, onValue: OnValue, onError: OnError, config: u32, inPass: Option<InPass>, own: Option<Tx>) -> R<()> {
    if config & CONFIG_AUTHORITATIVE != 0 {
        GlobalQueue__truth.set(Some(Func::from_rc(Rc::new(truthRead) as Rc<dyn Fn(&N) -> R<Option<Value>>>)));
        GlobalQueue__confirmed.set(Some(Func::from_rc(Rc::new(truthConfirmed) as Rc<dyn Fn(&Tx)>)));
    }
    // `config` is on the node for its first pass too (the pass runs inside `computed()`): `until`'s predicate is
    // authoritative from its first read, or an already-displayed guess would satisfy it in a later slice. (REDERIVE
    // after: the first pass's own error is the promise's rejection.)
    let c = computed(
        Func::from_rc(Rc::new(move |_prev: Option<Value>| {
            let v: Result<Value, Thrown> = match f() {
                Ok(v) => Ok(v),
                Err(e) => {
                    if e.is::<NotReadyError>() { return Err(e) }
                    // An error is an answer (D-41): delivered by the same frame rule. (D-42, dev: the runtime's
                    // catch, not a user's.)
                    if cfg!(feature = "dev") { dev::forgetThrownRead() }
                    Err(unwrapStatusError(e))
                }
            };
            let c = getOwner().expect("watch: a pass runs under its computed");
            // A truth reader waits out a `createDeferred` flight its value derives from, which serves everyone else
            // the stale answer (D-40).
            let lag = if config & CONFIG_AUTHORITATIVE != 0 { GlobalQueue__lagging.get().and_then(|l| l(&c)) } else { None };
            if let Some(lag) = lag { return Err(Thrown::traced(NotReadyError::new(Some(lag)))) }
            // (Outside a flush a mainline pass joins through `passTx`.)
            let joined = flushTransaction.get().or_else(|| passTx.get());
            if c._flags.get() & REACTIVE_JOINED != 0 {
                if let Some(joined) = &joined {
                    if own.as_ref().is_none_or(|own| !resolveTx(own).same(&resolveTx(joined))) {
                        staleReader(&c, &resolveTx(joined));
                        return Ok(Value::undefined());
                    }
                }
            }
            match v {
                Err(e) => {
                    let onError = onError.clone();
                    queueMicrotaskR(move || onError(e));
                }
                Ok(v) => {
                    if let Some(inPass) = &inPass { inPass(&v) }
                    let onValue = onValue.clone();
                    queueMicrotaskR(move || onValue(v));
                }
            }
            Ok(Value::undefined())
        })),
        Some(&NodeOptions { _extraConfig: config, ..NodeOptions::default() }),
    )?;
    c._config.set(c._config.get() | CONFIG_REDERIVE);
    Ok(())
}

/// Awaits a reactive expression and returns its first fully-settled value as a `Promise`: pending async reads are
/// waited on; an error settling instead (an async source rejecting included) rejects it. Must be called outside a
/// tracking scope: it does not subscribe.
///
/// ```text
/// const initial = await resolve(() => user());
/// ```
pub fn resolve(f: Accessor) -> R<Promise<Value>> {
    if cfg!(feature = "dev") && getObserver().is_some() {
        return Err(jsError(
            "Cannot call resolve inside a reactive scope; it only resolves the current value and does not track updates.",
        ));
    }
    let (promise, r) = Promise::with_resolvers();
    // (the executor: a throw rejects the promise)
    let run = || -> R<()> {
        let (res, rej) = (r.clone(), r.clone());
        createRoot(
            move |dispose| {
                let (d1, d2) = (dispose.clone(), dispose);
                watch(
                    f,
                    Func::from_rc(Rc::new(move |value: Value| { res.resolve(value); d1() })),
                    Func::from_rc(Rc::new(move |err: Thrown| { rej.reject(err); d2() })),
                    0,
                    None,
                    flushTransaction.get(),
                )
            },
            None,
            false,
        )
    };
    if let Err(e) = run() { r.reject(e) }
    Ok(promise)
}

/// Invalidates one reactive source, forcing it to re-execute even if its inputs have not changed, and returns a
/// promise for the target's next quiescent state (the re-ask, and anything that supersedes it, has settled).
///
/// Takes a Solid-created accessor or a projected store. A write-like invalidation: it does not read the target's
/// value; refreshing a plain signal accessor is a no-op that resolves immediately. The promise is safe to ignore (a
/// failed refetch does not surface an unhandled rejection). Accessor targets resolve with the settled value, store
/// targets with the store; a failed re-ask rejects. Called while the target's previous answer is still out (outside
/// an action), it waits for that answer to land, then re-asks once; calls made meanwhile share that re-ask.
pub fn refresh(target: &Refreshable) -> R<Promise<Value>> {
    let node = target.refreshNode()?;
    let Some(node) = node else {
        if cfg!(feature = "dev") {
            let message = concat!(
                "[INVALID_REFRESH_TARGET] refresh() expects a Solid source accessor or refreshable store. ",
                "Pass the original source target, not a wrapper function or derived property read."
            );
            dev::emitDiagnostic("INVALID_REFRESH_TARGET", "write", "error", message);
            return Err(jsError(message));
        }
        return Ok(Promise::resolve(Value::undefined()));
    };
    // Mark now, watch on a microtask. The waiter is resolve()'s machinery with two extra reader bits, but it must
    // NOT compute at call time (effects recompute eagerly on creation): same-tick refreshes coalesce into ONE re-ask
    // only because every mark lands before anything pulls, and eager per-call pulls turned three refreshes into
    // three fetches. Deferred, the waiter's first read sees the coalesced state: FRESH_READ pulls the node through
    // recompute if it is still dirty (self-deduping — a clean node no-ops, so N waiters cost one pull; this also
    // closes the race where a waiter reads the PRE-re-ask value as settled and delivers stale), after which the read
    // either parks on the re-ask's pending window (async — the settle walk re-runs it on every landing, equal-value
    // included, and a rejection arrives through the effect's error channel) or serves the sync answer. resolve()'s
    // own eager compute is untouched: created after a refresh it still settles stale-while-revalidate (#2930) — its
    // contract is "first settled value", not "next quiescent state".
    // The transaction `refresh()` is called in (an action's slice): the waiter, created on the microtask below, is
    // its reader (`watch`).
    let own = flushTransaction.get();
    // A re-ask while the same question's answer is out waits for that answer, then re-asks once: the answer is a
    // valid value (D-34, F-9). Superseding it, a poll faster than the response never landed one, and a hold that read
    // the polled node never settled (#5094). The calls made meanwhile mark after the landing's flush, so they
    // coalesce as same-tick calls do, and their waiters deliver the re-ask's answer. An action's `refresh()` re-asks
    // in its hold at once (D-31).
    let flight = node._x.get().and_then(|x| x._inFlight.get());
    let later = own.is_none()
        && node._statusFlags.get() & STATUS_PENDING != 0
        && node._flags.get() & (REACTIVE_CHECK | REACTIVE_DIRTY) == 0
        && matches!(flight, Some(Flight::Promise(_)));
    markRefresh(&node, later)?;
    let (promise, r) = Promise::<Value>::with_resolvers();
    // (the executor)
    {
        let target = target.clone();
        let (node, asked) = (node.clone(), flight.clone());
        let run: Rc<dyn Fn() -> R<()>> = Rc::new(move || {
            if later && sameFlight(&node._x.get().and_then(|x| x._inFlight.get()), &asked) { markRefresh(&node, false)? }
            // The root is load-bearing: an ownerless computed is auto-disposing, and the settle walk releases an
            // unobserved one instead of re-running it, so the waiter would never see the refetch land (#3888).
            // Settle disposes the waiter directly; the capture runs inside the watcher's own pass, where the ambient
            // owner IS the watcher — exactly what dispose() takes.
            let waiter: Rc<Slot<Option<N>>> = Rc::new(Slot::new(None));
            let (node, target, own) = (node.clone(), target.clone(), own.clone());
            let (res, rej) = (r.clone(), r.clone());
            let make = move |_dispose: Rc<dyn Fn() -> R<()>>| {
                let (w0, w1, w2) = (waiter.clone(), waiter.clone(), waiter.clone());
                watch(
                    func0(move || {
                        if w0.with(|w| w.is_none()) { w0.set(getOwner()) }
                        // Authoritative: the truth beneath a guess (`until`'s view). A guessed node's own re-ask is
                        // not answered by it (#3895): park on that flight, or reject with its error.
                        let v = read(&node)?;
                        if node._config.get() & CONFIG_GUESS != 0 && node._statusFlags.get() & (STATUS_PENDING | STATUS_ERROR) != 0 {
                            return Err(errorOf(&node));
                        }
                        Ok(v)
                    }),
                    Func::from_rc(Rc::new(move |value: Value| {
                        // `typeof target === "function" ? value : target`
                        res.resolve(match &target { Refreshable::Accessor(_) => value, Refreshable::Store(s) | Refreshable::Other(s) => s.clone() });
                        dispose(&w1.get().expect("refresh: the waiter's pass captured it"));
                        Ok(())
                    })),
                    Func::from_rc(Rc::new(move |err: Thrown| {
                        rej.reject(err);
                        dispose(&w2.get().expect("refresh: the waiter's pass captured it"));
                        Ok(())
                    })),
                    CONFIG_FRESH_READ | CONFIG_AUTHORITATIVE,
                    None,
                    own,
                )
            };
            createRoot(make, None, false)
        });
        if later {
            let Some(Flight::Promise(p)) = &flight else { unreachable!("`later`: the flight is a thenable") };
            // `const re = () => queueMicrotask(run); flight.then(re, re)`
            let (run1, run2) = (run.clone(), run.clone());
            let _ = p.then(
                move |_: Value| -> Out<Value> { queueMicrotaskR(move || run1()); Ok(Next::Value(Value::undefined())) },
                move |_: Thrown| -> Out<Value> { queueMicrotaskR(move || run2()); Ok(Next::Value(Value::undefined())) },
            );
        } else {
            queueMicrotaskR(move || run());
        }
    }
    // Fire-and-forget refresh must not turn a failed refetch into an unhandled rejection; awaiting callers attach
    // their own handlers to `promise`.
    let _ = promise.catch(|_| Ok(Next::Value(Value::undefined())));
    Ok(promise)
}

// `Truthy<T>`: `Exclude<T, false | 0 | 0n | "" | null | undefined>`, a type only (see `truthy`).

/// The global `AbortSignal`, or the surface `until` uses of it (port has no `AbortSignal`)
pub trait GlobalAbortSignal {
    fn aborted(&self) -> bool;
    fn reason(&self) -> Thrown;
    /// `addEventListener("abort", listener, { once })`
    fn addEventListener(&self, r#type: &str, listener: Func<dyn Fn()>, once: bool);
    /// `removeEventListener("abort", listener)`: the same listener (`Func::same`)
    fn removeEventListener(&self, r#type: &str, listener: &Func<dyn Fn()>);
}

/// `UntilOptions`
#[derive(Clone, Default)]
pub struct UntilOptions {
    /// Reject with `TimeoutError` if the predicate has not turned truthy within this many milliseconds. Strongly
    /// recommended when the confirming truth arrives over a transport that can drop (sockets, subscriptions).
    pub timeout: Option<f64>,
    /// Reject with `signal.reason` on abort.
    pub signal: Option<Rc<dyn GlobalAbortSignal>>,
}

/// Awaits a reactive predicate and resolves the first time it settles truthy, with that value. Falsy results and
/// pending reads both mean "not yet": the subscription stays live. An error settling it (a throw, or an async source
/// rejecting) rejects it, as do timeout and abort. Where `resolve` answers "what is this value", `until` answers
/// "when does the world confirm this condition": the acknowledgment for mutations confirmed on a live data channel.
/// Must be called outside a tracking scope.
///
/// ```text
/// await until(() => messages.some(m => m.clientId === clientId), { timeout: 10_000 });
/// ```
pub fn until(f: Accessor, options: Option<UntilOptions>) -> R<Promise<Value>> {
    if cfg!(feature = "dev") && getObserver().is_some() {
        return Err(jsError("Cannot call until inside a reactive scope; await it from an action or another imperative scope."));
    }
    let (promise, r) = Promise::with_resolvers();
    // (the executor: a throw rejects the promise)
    let run = || -> R<()> {
        let signal = options.as_ref().and_then(|o| o.signal.clone());
        if let Some(signal) = &signal { if signal.aborted() { r.reject(signal.reason()); return Ok(()) } }
        // The awaiting action's transaction, if any (its body runs joined to it). `until()` is a declaration of
        // relatedness (#3164 follow-up): the predicate names the condition that confirms the action, so the frame
        // whose landing flips it truthy is the confirming event by the user's own definition — it reveals WITH the
        // action's settle, not before (`saving=true` beside the confirmed `version=1` is a tear no timeline
        // contains). Updates that do not flip the predicate reveal freely.
        let t = flushTransaction.get();
        let r = r.clone();
        let timeout = options.as_ref().and_then(|o| o.timeout);
        createRoot(
            move |dispose| {
                let timer: Rc<Slot<Option<Timeout>>> = Rc::new(Slot::new(None));
                let onAbort: Rc<Slot<Option<Func<dyn Fn()>>>> = Rc::new(Slot::new(None));
                let settle: Rc<dyn Fn(&dyn Fn()) -> R<()>> = {
                    let (timer, onAbort, signal) = (timer.clone(), onAbort.clone(), signal.clone());
                    Rc::new(move |fire: &dyn Fn()| {
                        timer.with(|t| if let Some(t) = t { clear_timeout(t) });
                        if let Some(l) = onAbort.get() { signal.as_ref().unwrap().removeEventListener("abort", &l) }
                        fire();
                        dispose()
                    })
                };
                // Authoritative: the predicate sees the truth, never the action's own optimistic guess — a guess
                // cannot satisfy the wait for its own confirmation.
                let (s1, s2, r1, r2) = (settle.clone(), settle.clone(), r.clone(), r.clone());
                watch(
                    f,
                    Func::from_rc(Rc::new(move |value: Value| {
                        // Falsy is "not yet": keep the subscription live and wait for the next evaluation. Only a
                        // truthy settled value resolves.
                        if truthy(&value) { s1(&|| r1.resolve(value.clone()))? }
                        Ok(())
                    })),
                    Func::from_rc(Rc::new(move |err: Thrown| s2(&|| r2.reject(err.clone())))),
                    CONFIG_AUTHORITATIVE,
                    Some(Func::from_rc(Rc::new(move |value: &Value| {
                        // The flip, inside the pass of the flush carrying it: the flush joins the action's
                        // transaction, and what it staged is held and revealed with the action.
                        if let Some(t) = &t {
                            if truthy(value) && globalQueue()._running.get() && resolveTx(t)._open.get() != 0 { joinFuture(Some(t)) }
                        }
                    }))),
                    flushTransaction.get(),
                )?;
                if let Some(ms) = timeout {
                    let (settle, r) = (settle.clone(), r.clone());
                    timer.set(Some(set_timeout(
                        move || if let Err(e) = settle(&|| r.reject(Thrown::new(TimeoutError::new(None)))) { reportUncaught(e) },
                        ms,
                    )));
                }
                if let Some(signal) = &signal {
                    let (settle, r, s) = (settle.clone(), r.clone(), signal.clone());
                    let l: Func<dyn Fn()> = Func::from_rc(Rc::new(move || {
                        if let Err(e) = settle(&|| r.reject(s.reason())) { reportUncaught(e) }
                    }));
                    onAbort.set(Some(l.clone()));
                    signal.addEventListener("abort", l, true);
                }
                Ok(())
            },
            None,
            false,
        )
    };
    if let Err(e) = run() { r.reject(e) }
    Ok(promise)
}

/// Schedules `callback` to run once after the reactive graph has fully settled (every pending async read inside the
/// current owner resolved and the queue flushed). The canonical lifecycle primitive in 2.0: component setup that
/// returns its teardown (replacing 1.x `onMount` + `onCleanup`), a post-settle "ready" hook, or work after an
/// event's action. Reads in it are not tracked. It runs during the settle flush: writes are queued into the same
/// flush's continuation, reads keep returning the settled values, `flush()` cannot be called, `onCleanup` is not
/// allowed (return a cleanup: honored only when called from an owned scope; returning one unowned is a dev error).
pub fn onSettled(callback: TrackedFn) -> R<()> {
    let owner = getOwner();
    if owner.as_ref().is_some_and(|o| o._config.get() & CONFIG_CHILDREN_FORBIDDEN == 0) {
        // OBSERVE: options `{ name: "onSettled" }`
        let cb = callback.clone();
        trackedEffect(Func::from_rc(Rc::new(move || untrack(|| cb(), None))), None)
    } else {
        globalQueue().enqueue(EFFECT_USER, fire(callback), None);
        Ok(())
    }
}
/// `function fire()` of `onSettled` (re-enqueued as a new closure: identity does not matter to the queue).
fn fire(callback: TrackedFn) -> QueueCallback {
    Func::from_rc(Rc::new(move |_: u32| {
        // Settled means derived. A settle that reverts optimism (or replays gated reads) only enqueues the affected
        // subscribers; the pass after the commit re-derives them. Fired in the commit pass, the callback read the
        // optimistic source already reverted beside a sync memo of it still holding the optimistic value — reads do
        // not pull (#3411). Fall to the next pass while the heap has work; `run` swapped the queue, so this lands
        // there, and `enqueue` keeps the drain alive.
        let dq = dirtyQueue();
        if dq._max.get() >= dq._min.get() {
            globalQueue().enqueue(EFFECT_USER, fire(callback.clone()), None);
            return Ok(());
        }
        // Unowned, out-of-band fire (no owner, or a children-forbidden one this one-shot must not bind to): a
        // returned cleanup has no lifecycle to attach to. Reject it in dev; in production the return is simply
        // dropped — never bound to an unrelated owner or run eagerly.
        let cleanup = callback()?;
        if cfg!(feature = "dev") && cleanup.is_some() {
            let message = "[SETTLED_CLEANUP_UNOWNED] onSettled returned a cleanup in an unowned scope; a cleanup can only be honored under an owner. Call your setup helper from an owned scope (e.g. the component body) instead of from inside an event handler, tracked effect, or another onSettled.";
            dev::emitDiagnostic("SETTLED_CLEANUP_UNOWNED", "lifecycle", "error", message);
            return Err(jsError(message));
        }
        Ok(())
    }))
}

/// Schedules `callback` to run once, right after the pending flush finishes, in the same microtask checkpoint. Unlike
/// `onSettled` it never waits on async work. Its main use is keeping a write out of another update's hold: a write
/// made in `onFlush` is its own update. Call it from event handlers and effect callbacks (in an owned scope it warns
/// in dev: use `onSettled` there). Several callbacks run in call order, each in its own flush.
pub fn onFlush(callback: Func<dyn Fn() -> R<()>>) {
    if cfg!(feature = "dev") {
        if let Some(owner) = getOwner() {
            if owner._config.get() & CONFIG_CHILDREN_FORBIDDEN == 0 && !inRefCallback() {
                let message = "[ON_FLUSH_IN_OWNED_SCOPE] onFlush called in an owned scope (a component body or a computation). It is meant for event handlers and effect callbacks; to run work after this scope's first stable render, use onSettled.";
                dev::reportDiagnosticAt("ON_FLUSH_IN_OWNED_SCOPE", "lifecycle", "warn", message, &owner);
            }
        }
    }
    // The frame's flush is queued (or already draining) ahead of this microtask, so the callback's writes start a
    // flush of their own. Each callback flushes before the next runs, so async work one starts never holds another's
    // writes.
    schedule();
    queueMicrotaskR(move || {
        callback()?;
        flush()
    });
}

// ---- `src/index.ts`'s exports, and where each lives in this crate (a checklist for the JS bindings)
//
// from ./core/index.js:
//   $REFRESH                 — no symbol: `SourceAccessor::node` / `Refreshable` (signals.rs)
//   action                   — core/action.rs `action`
//   ContextNotFoundError     — core/error.rs `ContextNotFoundError`
//   NoOwnerError             — core/error.rs `NoOwnerError`
//   NotReadyError            — core/error.rs `NotReadyError`
//   TimeoutError             — core/error.rs `TimeoutError`
//   createContext            — core/context.rs `createContext`
//   createOwner              — core/owner.rs `createOwner`
//   createRoot               — core/owner.rs `createRoot`
//   runWithOwner             — core/core.rs `runWithOwner`
//   flush                    — core/scheduler.rs `flush` (`flush(fn)`: `flushFn`)
//   getNextChildId           — core/owner.rs `getNextChildId`
//   peekNextChildId          — core/owner.rs `peekNextChildId`
//   getContext, setContext   — core/context.rs `getContext`, `setContext`
//   getOwner                 — core/owner.rs `getOwner`
//   isDisposed               — core/owner.rs `isDisposed`
//   getObserver              — core/owner.rs `getObserver`
//   isEqual                  — core/core.rs `isEqual`
//   untrack                  — core/core.rs `untrack`
//   isPending, latest        — core/verdict.rs `isPending`, `latest`
//   SUPPORTS_PROXY           — core/constants.rs, if ported (a JS-engine fact: the bindings answer it)
//   setSnapshotCapture, markSnapshotScope, releaseSnapshotScope, clearSnapshots — core/core.rs
//   enforceLoadingBoundary   — core/scheduler.rs `enforceLoadingBoundary`
//   enableExternalSource     — core/external.rs `enableExternalSource`
//   resetErrorHalt           — core/scheduler.rs `resetErrorHalt`
//   configureClientErrors    — core/error_hooks.rs `configureClientErrors`
//   ROOT_ERROR_HOOK          — core/scheduler.rs `ROOT_ERROR_HOOK` (a WeakMap, not a symbol)
//   setConsoleFooter         — core/dev.ts: not ported (dev tier)
//   runRefCallback           — core/core.rs `runRefCallback`
//   strictReadTracked        — core/core.rs `strictReadTracked`
//   verdict                  — core/core.rs `verdict` (thread-local)
//   clock                    — core/scheduler.rs `clock` (thread-local)
//   setWriteHook             — core/core.rs `setWriteHook`
//   setSignalIdentities, setReadWatch, signalName — core/identities.rs
//   setSwapHook, isHidden    — core/scheduler.rs; heldRead — core/core.rs; actionDepth — core/scheduler.rs
//   DEV, OBSERVE             — not ported: core/dev.ts and the observe tier
//   types (Owner, Context, ContextRecord, IQueue, ExternalSource*, Refreshable, ...): `types::N`,
//     core/context.rs `Context`, core/scheduler.rs `IQueue`, core/external.rs; `Refreshable` here; the dev/observe
//     types (AttributionSlot, ClientError*, Records*, Diagnostic*, DevHooks, ...): not ported except
//     core/error_hooks.rs's client-error types
// from ./core/copies.js:
//   runAsSolidCopy, checkForeignOwnerless — core/copies.rs
// from ./core/dev.js:
//   forgetThrownRead         — core/dev.rs (stub: dev tier not ported)
// from ./store/edges.js:
//   storeName                — not ported: store/
// from ./signals.js (here):
//   createSignal             — `createSignal` (value) / `createWritableMemo` (fn)
//   createOptimistic         — `createOptimistic` (value) / `createOptimisticMemo` (fn)
//   createMemo               — `createMemo`
//   createEffect             — `createEffect` (fn) / `createEffectBundle` ({ effect, error }); dev
//                              MISSING_EFFECT_FN: `missingEffectFn`
//   createRenderEffect       — `createRenderEffect`
//   createTrackedEffect      — `createTrackedEffect`
//   createReaction           — `createReaction` (fn) / `createReactionBundle` ({ effect, error })
//   refresh, resolve, until  — `refresh`, `resolve`, `until`
//   onSettled, onFlush, onCleanup — `onSettled`, `onFlush`, `onCleanup`
//   types: Truthy (`truthy`, private), UntilOptions, Accessor, SourceAccessor, Setter, Signal, ComputeFunction,
//     EffectFunction, EffectBundle, EffectOptions, SignalOptions, MemoOptions — here; NoInfer: a TS device only
// from ./map.js:            mapArray, repeat, Maybe — map.rs
// from ./store/index.js:    every store export (createStore, createProjection, reconcile, snapshot, ...) — not
//                           ported: store/
// from ./affects.js:        affects — affects.rs `affects`
// from ./deferred.js:       createDeferred — deferred.rs `createDeferred`
// from ./from.js:           from, FromSource — from.rs `from`, `FromSource`
// from ./flatten.js:        flatten — not ported: flatten.ts
// from ./boundaries.js:     createLoadingBoundary, createErrorBoundary — boundaries.rs
// from ./reveal.js:         createRevealOrder, RevealOrder — reveal.rs
