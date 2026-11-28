//! Port of `src/store/projection.ts`: projections (plan sec. 31, S3; INTERNALS §7/§7b).
//!
//! A projection is a computed store: the derive runs inside a computed — the **firewall** — whose pass writes the
//! store through a draft; its output is adopted through the reconcile channel (replace-mode root: entity changes
//! merge in place, the root proxy is stable for life). Children wrap into the projection's own FAMILY (writes land
//! here, never in a source family).
//!
//! The firewall exists so writes from inside a computation are safe (the derive owns its leaves); the price is the
//! ordering obligation: before any value is served through the projection, the derive is brought up to date —
//! **without** the reader subscribing to it (the propagation barrier). The store's traps do that pull
//! (`pullFamily`, store.rs): core's `read()` of the firewall with no link. No per-leaf back-pointer, nothing in core.
//!
//! JS shapes: a store (and a projection, `Refreshable<Store<T>>`) is its proxy, an `Object`; the derive `fn` is a
//! [`ProjectionFn`]; `key` is types.rs's [`ProjectionKey`].
use crate::core::constants::{CONFIG_AUTO_DISPOSE, CONFIG_VERDICT, STATUS_ERROR, STATUS_PENDING, STATUS_UNINITIALIZED};
use crate::core::core::computed;
use crate::core::error::NotReadyError;
use crate::core::heap::enqueueSub;
use crate::core::owner::{getOwner, isDisposed};
use crate::core::r#async::{addPendingSource, forEachDependent, handleAsync, landBySetter, propagateStatus,
    settlePendingSource, CommitFn, FailFn, OnErrorFn, SetterFn};
use crate::core::scheduler::{insertSubs, laneServedHook, observeFlightHook, passLane, question, schedule, setPassLane,
    setQuestion};
use crate::core::types::{disposable, ComputeFn, Disposable, NodeOptions, N};
use crate::core::{Global, R};
use crate::store::hooks::optHooks;
use crate::store::reconcile::{nodeKeys, reconcileState};
use crate::store::store::{protoOf, runDirect, storeSetter, wrap};
use crate::store::target::{asTarget, setLookup, StoreFamily, StoreTarget};
use crate::store::types::{isWrappable, markRawIngest, setWriteOverride, DraftFn, ProjectionKey, ProjectionOptions,
    ProjectionStoreReturn, TARGET};
use port::{json, Descriptor, Func, Obj, Object, PropertyKey, Proxy, ProxyHandler, Thrown, TypeError, Value};
use std::rc::Rc;

/// The derive: `(draft: T) => void | T | Promise<void | T> | AsyncIterable<void | T>`. It returns `undefined`, a
/// value, or a flight (`Value::new(Flight::Promise(..))` / `Value::new(Flight::Iterable(..))`). The seedless form
/// (`() => T`) has the same type and ignores its draft.
pub type ProjectionFn = Func<dyn Fn(Object) -> R<Value>>;
/// `aroundWrite: (op: () => void) => void`: runs a draft write (`op`) inside the caller's bracket
pub type AroundWrite = Func<dyn Fn(Disposable) -> R<()>>;
/// `wrapCommit: (write: () => void, value: T) => void`
pub type WrapCommit = Func<dyn Fn(Disposable, Value) -> R<()>>;

// ---- helpers (no TypeScript counterpart)

fn targetKey() -> PropertyKey { PropertyKey::sym(&TARGET()) }
/// `x[$TARGET]` as a target
fn targetOf(o: &Object) -> R<Option<Obj<StoreTarget>>> { Ok(asTarget(&o.get(&targetKey())?)) }
fn typeError(message: &str) -> Thrown { Thrown::new(TypeError(message.into())) }
/// `typeof v === "object" && v !== null`: the object, else `None`
fn isObject(v: &Value) -> Option<Object> { if v.is_function() { None } else { Object::from_value(v) } }
fn draftFn(f: impl Fn(Object) -> R<Value> + 'static) -> DraftFn { Func::from_rc(Rc::new(f)) }

/// Wrap a store proxy as a projection DRAFT: every operation carries the write override (the derive is the author —
/// its ops must not hit the status gate, even in a continuation after an `await`/`yield` where the sync write scope
/// has closed).
///
/// FAKE TARGET, not the store proxy itself (#3060): after a proxy trap returns, the engine validates the trap's
/// answer against the proxy's TARGET; with the store proxy as target those checks re-enter the store's traps OUTSIDE
/// the override bracket.
fn wrapDraft(
    inner: &Object,
    isActive: Func<dyn Fn() -> bool>,
    aroundWrite: Option<AroundWrite>,
    shallow: bool,
    afterWrite: Option<Disposable>,
    asking: Option<Func<dyn Fn() -> u32>>,
) -> R<Object> {
    let traps = DraftTraps { inner: inner.clone(), isActive, aroundWrite, shallow, afterWrite, asking };
    let px = Proxy::new(&if inner.is_array() { Object::new_array() } else { Object::new() }, Rc::new(traps));
    // The wrapper stands for its store proxy wherever the derive's result carries it (`wrap`, `unwrapValue`,
    // reconcile's slot matching).
    if let Some(t) = targetOf(inner)? { setLookup(&px, &t) }
    Ok(px)
}

/// `traps` of `wrapDraft`: the draft proxy's handler, holding what the TypeScript's closures capture. `mutate` and
/// `read` (closures there) are its methods.
pub struct DraftTraps {
    pub inner: Object,
    pub isActive: Func<dyn Fn() -> bool>,
    pub aroundWrite: Option<AroundWrite>,
    pub shallow: bool,
    pub afterWrite: Option<Disposable>,
    pub asking: Option<Func<dyn Fn() -> u32>>,
}
impl DraftTraps {
    /// `mutate(op)`: a write while the draft is live, under the write override and the flight's question (A18
    /// provenance: a continuation's write is the flight's answer; lanes.ts `laneWrite`); `afterWrite` after.
    /// Always `true`.
    fn mutate(&self, op: Disposable) -> R<bool> {
        if !(self.isActive)() { return Ok(true) }
        setWriteOverride(true);
        let prevQ = question.get();
        if let Some(asking) = &self.asking { setQuestion(asking()) }
        let r = match &self.aroundWrite { Some(around) => around(op), None => op() };
        setWriteOverride(false);
        setQuestion(prevQ);
        r?;
        if let Some(after) = &self.afterWrite { after()? }
        Ok(true)
    }
    /// `read(op)`: a read under the write override
    fn read<T>(&self, op: impl FnOnce() -> R<T>) -> R<T> {
        setWriteOverride(true);
        let r = op();
        setWriteOverride(false);
        r
    }
}
impl ProxyHandler for DraftTraps {
    /// a read; an object value comes back wrapped as a draft too (not when shallow, not `$TARGET`)
    fn get(&self, _target: &Object, prop: &PropertyKey, _receiver: &Value) -> R<Value> {
        let value = self.read(|| self.inner.get(prop))?;
        if !self.shallow && !prop.symbol().is_some_and(|s| s.same(&TARGET())) {
            if let Some(o) = isObject(&value) {
                return Ok(wrapDraft(&o, self.isActive.clone(), self.aroundWrite.clone(), false, self.afterWrite.clone(), self.asking.clone())?.to_value());
            }
        }
        Ok(value)
    }
    fn has(&self, _target: &Object, prop: &PropertyKey) -> R<bool> { self.read(|| self.inner.has(prop)) }
    fn set(&self, _target: &Object, prop: &PropertyKey, value: Value, _receiver: &Value) -> R<bool> {
        let (inner, prop) = (self.inner.clone(), prop.clone());
        self.mutate(disposable(move || { inner.set(&prop, value.clone())?; Ok(()) }))
    }
    fn delete_property(&self, _target: &Object, prop: &PropertyKey) -> R<bool> {
        let (inner, prop) = (self.inner.clone(), prop.clone());
        self.mutate(disposable(move || { inner.delete(&prop)?; Ok(()) }))
    }
    fn own_keys(&self, _target: &Object) -> R<Vec<PropertyKey>> { self.read(|| self.inner.own_keys()) }
    fn get_prototype_of(&self, _target: &Object) -> R<Option<Object>> { protoOf(&self.inner) }
    /// the inner descriptor, made configurable
    fn get_own_property_descriptor(&self, _target: &Object, prop: &PropertyKey) -> R<Option<Descriptor>> {
        let d = self.read(|| self.inner.get_own_property_descriptor(prop))?;
        Ok(d.map(|mut d| { d.configurable = Some(true); d }))
    }
    fn define_property(&self, _target: &Object, prop: &PropertyKey, desc: Descriptor) -> R<bool> {
        let (inner, prop) = (self.inner.clone(), prop.clone());
        self.mutate(disposable(move || { inner.define_property(&prop, desc.clone())?; Ok(()) }))
    }
    #[cfg(not(limonite))]
    fn trace(&self, t: &mut gcmodule::Tracer) { port::Trace::trace(&self.inner, t) }
}

/// A copy of `v`: shallow (`slice()` / `{ ...v }`) or deep (`JSON.parse(JSON.stringify(v))`).
fn cloneState(v: &Object, shallow: bool) -> R<Object> {
    if !shallow {
        let text = json::stringify(&v.to_value())?.ok_or_else(|| typeError("\"undefined\" is not valid JSON"))?;
        return Object::from_value(&json::parse(&text)?).ok_or_else(|| typeError("cloneState: not an object"));
    }
    if v.is_array() {
        // `v.slice()`: the elements, holes kept
        let out = Object::new_array();
        let len = v.get(&PropertyKey::str("length"))?;
        for i in 0..len.to_number() as u32 {
            let k = PropertyKey::index(i);
            if v.has(&k)? { out.set(&k, v.get(&k)?)?; }
        }
        out.set(&PropertyKey::str("length"), len)?;
        return Ok(out);
    }
    // `{ ...v }`: own enumerable keys, symbols included, read with `[[Get]]`
    let out = Object::new();
    for k in v.own_keys()? {
        if v.get_own_property_descriptor(&k)?.is_some_and(|d| d.enumerable != Some(false)) { out.set(&k, v.get(&k)?)?; }
    }
    Ok(out)
}

/// The derive's pass went pending (a new question in flight): every reader of a leaf learns it as a reader of the
/// derive would (A9: any leaf reports the firewall's refetch), by core's rule for a dependency going pending
/// (`notifyStatus`). The leaves do not subscribe to the derive, so the family does the walk.
fn wakeFamily(fam: &Obj<StoreFamily>) -> R<()> {
    let fw = fam.node.get().ok_or_else(|| typeError("wakeFamily: the family has no derive"))?;
    // Pending on the derive itself, whatever source took it there (#4271): the leaves are not that source's
    // dependents, so only the family's settle reaches the readers parked here (#4305).
    let error = Thrown::traced(NotReadyError::new(Some(fw.clone())));
    fam._woke.set(true);
    // A leaf the optimistic engine keeps off the wake (`ask`).
    let skip = match optHooks.get() { Some(hooks) => (hooks.ask)(fam)?, None => None };
    forEachFamilyNode(fam, &mut |n| {
        if n._subs.with(|s| s.is_none()) || skip.as_ref().is_some_and(|skip| skip(n)) { return Ok(()) }
        // The leaf carries the derive's pending as a propagated copy, as a memo between them would (core
        // `retryReaches`); the landing's walk retires the copy first (`settleFamily` → `settlePendingSource`).
        addPendingSource(n, &fw);
        // Its readers: core's propagation from the leaf (a verdict or re-derive reader re-runs, any other is pending
        // derivatively on the derive and queued for the frame).
        propagateStatus(n, STATUS_PENDING, Some(error.clone()))
    })
}

/// The derive's flight rejected: every live reader of the family re-derives (its pull throws the derive's error),
/// except one already showing this very `error` (D-41: its error arm runs once; #4457). (`error?: unknown`: `None`
/// is `undefined`.)
fn errorFamily(fam: &Obj<StoreFamily>, error: Option<Thrown>) -> R<()> {
    forEachFamilyNode(fam, &mut |n| {
        if n._subs.with(|s| s.is_none()) { return Ok(()) }
        forEachDependent(n, &mut |sub, _| {
            let shows = sub._statusFlags.get() & STATUS_ERROR != 0
                && match (sub._x.get().and_then(|x| x._error.get()), &error) { (Some(a), Some(b)) => a.same(b), _ => false };
            if !shows { enqueueSub(sub) }
            Ok(())
        })
    })?;
    schedule();
    Ok(())
}

/// The flight landed: the readers the wake left pending on the derive settle — core's walk, from each leaf (the
/// leaves are not the derive's dependents, so its own settle walk does not reach them).
fn settleFamily(fam: &Obj<StoreFamily>) -> R<()> {
    if !fam._woke.get() { return Ok(()) }
    fam._woke.set(false);
    let fw = fam.node.get().ok_or_else(|| typeError("settleFamily: the family has no derive"))?;
    forEachFamilyNode(fam, &mut |n| if n._subs.with(|s| s.is_some()) { settlePendingSource(n, Some(&fw)) } else { Ok(()) })?;
    // The landing is the derive's change for a reader parked on the derive itself, whatever status the landing pass
    // began from.
    insertSubs(&fw);
    Ok(())
}

/// A source's status reached the derive by propagation (core `propagateStatus`), its pass not re-run: the family
/// learns it as from the pass's own throw. (`this: StoreFamily`: the family is the first parameter; `fam.st` is it.)
fn familyStatus(fam: &Obj<StoreFamily>, status: u32, error: Option<Thrown>) -> R<()> {
    if status & STATUS_PENDING != 0 { wakeFamily(fam) }
    // No status: the source's settle walk retired the derive's pending, its pass not re-run — the readers waiting on
    // the derive settle with it (F-9). A re-run would ask again (F-12, D-41).
    else if status == 0 { settleFamily(fam) }
    // The error rides along: a reader the derive's own pass already handed it is not handed it again.
    else if status & STATUS_ERROR != 0 { errorFamily(fam, error) }
    else { Ok(()) }
}

/// Every node of the family's live targets: value nodes, presence nodes, the container and deep-witness nodes.
fn forEachFamilyNode(fam: &Obj<StoreFamily>, f: &mut dyn FnMut(&N) -> R<()>) -> R<()> {
    // (`for (const t of fam.live)`: a live walk of the set; the first throw stops it)
    let mut thrown: Option<Thrown> = None;
    fam.live.for_each(|t| {
        if thrown.is_some() { return }
        let mut visit = || -> R<()> {
            if let Some(nodes) = t.n.get() { for key in nodeKeys(&nodes) { if let Some(n) = nodes.get(&key) { f(&n)? } } }
            if let Some(has) = t.h.get() { for key in nodeKeys(&has) { if let Some(n) = has.get(&key) { f(&n)? } } }
            if let Some(k) = t.k.get() { f(&k)? }
            if let Some(dk) = t.dk.get() { f(&dk)? }
            Ok(())
        };
        if let Err(e) = visit() { thrown = Some(e) }
    });
    match thrown { Some(e) => Err(e), None => Ok(()) }
}

/// The derive's pass: run `fn` against a draft of the store; commit its result (sync, or each async landing)
/// through the reconcile channel. Draft validity is per run (R37): live from here until the NEXT run starts (a sync
/// derive pushing into the draft from a subscription callback, #3585, is the model use). Returns the owner.
pub fn runProjectionComputed(
    wrappedStore: &Object,
    f: &ProjectionFn,
    key: &ProjectionKey,
    wrapCommit: Option<WrapCommit>,
    aroundDraftWrite: Option<AroundWrite>,
) -> R<N> {
    let owner = getOwner().ok_or_else(|| typeError("runProjectionComputed: no owner"))?;
    let target = targetOf(wrappedStore)?.ok_or_else(|| typeError("runProjectionComputed: not a store"))?;
    let fam = target._fam.get().ok_or_else(|| typeError("runProjectionComputed: the store has no family"))?;
    let run = fam.run.get() + 1;
    fam.run.set(run);
    // A verdict reader's pass that is the hold's work reads plainly, as a pending node's is (core `recompute`, #3884,
    // D-25), so the landing it computes is the one a reader held on it shows (#4491; D-30, F-2). For this pass only.
    // (Out of the hold's verdict lane too, where its seat put the pass — never out of a guess's lane, F-6.)
    if observeFlightHook.get().is_some() && (fam._woke.get() || fam.w.get() != 0) {
        fam.w.set(0);
        owner._config.set(owner._config.get() & !CONFIG_VERDICT);
        if let Some(lane) = passLane.get() {
            if lane._parent.get().and_then(|p| p._verdict.get()).is_some_and(|v| v.same(&lane)) { setPassLane(None) }
        }
    }
    // Open loading window (seedLoadingValue): the observable store IS commit #0 for the whole first flight — the
    // derive works a detached shadow of the seed so draft writes cannot tear through to readers (#2988).
    let shadow = if owner._loading.get() { Some(cloneState(&target.v.get(), target.s.get())?) } else { None };
    // The question a write of this run answers: inside a slice, the slice's; in a continuation — the flight still
    // registered — the flight's (`handleAsync` stamped it with the action that asked).
    let asking: Func<dyn Fn() -> u32> = {
        let owner = owner.clone();
        Func::from_rc(Rc::new(move || {
            let q = question.get();
            if q != 0 { return q }
            match owner._x.get() { Some(x) if x._inFlight.with(|f| f.is_some()) => x._q.get(), _ => 0 }
        }))
    };
    let isActive: Func<dyn Fn() -> bool> = {
        let (fam, owner) = (fam.clone(), owner.clone());
        Func::from_rc(Rc::new(move || fam.run.get() == run && !isDisposed(&owner)))
    };
    // A write after the run returned (a continuation, a callback) arms the drain itself when no landing will.
    let afterWrite = {
        let owner = owner.clone();
        disposable(move || {
            if owner._statusFlags.get() & STATUS_PENDING == 0 && !owner._loading.get() { schedule() }
            Ok(())
        })
    };
    let draft = wrapDraft(wrappedStore, isActive, aroundDraftWrite, target.s.get(), Some(afterWrite), Some(asking.clone()))?;
    // The creation run commits directly (a memo's first value is its `_value`); every later run — a re-derive in a
    // flush, an async landing — stages and commits with the flush like a memo's recompute.
    let first = run == 1;
    let body = {
        let (f, owner, fam, target, wrappedStore, key, asking) =
            (f.clone(), owner.clone(), fam.clone(), target.clone(), wrappedStore.clone(), key.clone(), asking.clone());
        draftFn(move |s: Object| {
            let result = f(shadow.clone().unwrap_or_else(|| s.clone()))?;
            let commit: Rc<dyn Fn(Value, u32) -> R<()>> = {
                let (owner, fam, target, wrappedStore, key, asking, wrapCommit, shadow, s) = (owner.clone(), fam.clone(),
                    target.clone(), wrappedStore.clone(), key.clone(), asking.clone(), wrapCommit.clone(), shadow.clone(), s.clone());
                Rc::new(move |v: Value, wake: u32| {
                    let mut v = v;
                    // Shadow run: commit a detached snapshot, never the shadow itself (adoption takes the value by
                    // identity — handing it the live shadow would fuse the draft to the observable store).
                    if let Some(shadow) = &shadow {
                        if v.is_undefined() || v.strict_eq(&shadow.to_value()) { v = cloneState(shadow, target.s.get())?.to_value() }
                    }
                    if !v.strict_eq(&s.to_value()) && !v.is_undefined() {
                        let write = {
                            let (v, wrappedStore, key, asking) = (v.clone(), wrappedStore.clone(), key.clone(), asking.clone());
                            disposable(move || {
                                let prevQ = question.get();
                                setQuestion(asking());
                                let (v, key) = (v.clone(), key.clone());
                                let r = storeSetter(&wrappedStore, &draftFn(move |st| {
                                    reconcileState(&v, &st.to_value(), &key, true)?;
                                    Ok(Value::undefined())
                                }), false);
                                setQuestion(prevQ);
                                r
                            })
                        };
                        match &wrapCommit { Some(wrapCommit) => wrapCommit(write, v.clone())?, None => write()? }
                    }
                    // A landing (not the sync pass's own commit): the readers held pending on the derive settle —
                    // unless core keeps the derive pending: lane work this pass served the committed value of a flight
                    // still in the air (core `recompute`, #4862; F-4, #4927).
                    if (!first || owner._statusFlags.get() & STATUS_UNINITIALIZED == 0)
                        && !(match laneServedHook.get() {
                            Some(served) if owner._statusFlags.get() & STATUS_PENDING != 0 => served(&owner, None, true)?,
                            _ => false,
                        })
                    {
                        settleFamily(&fam)?;
                    }
                    // A commit is the derive's change for the readers that observed its flight (linked by
                    // `pullFamily`), as a memo's landing is (#4070). A pass of a settled derive has none (`wake` 0):
                    // a link left is a stale one a held frame keeps (A30); woken by every pass, a reader feeding a key
                    // the pass peeks at looped (#4342).
                    if wake != 0 { insertSubs(&owner) }
                    Ok(())
                })
            };
            let land: SetterFn = {
                let (owner, commit) = (owner.clone(), commit.clone());
                Func::from_rc(Rc::new(move |value: Value, uninitialized: u32, fail: FailFn| {
                    let commit = commit.clone();
                    let commitFn: CommitFn = Func::from_rc(Rc::new(move |v: Value| commit(v, 1)));
                    landBySetter(&owner, value, &commitFn, uninitialized, &fail)
                }))
            };
            let onError: OnErrorFn = {
                let (owner, fam) = (owner.clone(), fam.clone());
                Func::from_rc(Rc::new(move |error: Thrown, pending: bool| {
                    // The flight rejected: the leaves' readers learn it from here — they do not subscribe to the
                    // derive. Pending again (a NotReady rejection): the wake, as for the pass. Errored: every live
                    // reader re-derives and meets the error at its pull (memo parity, #2897; a held derive's error is
                    // staged, D-41, #4489).
                    if first && owner._statusFlags.get() & STATUS_UNINITIALIZED != 0 { return Ok(()) }
                    if pending { wakeFamily(&fam) } else { errorFamily(&fam, Some(error)) }
                }))
            };
            let sync = handleAsync(&owner, result, Some(land), Some(onError))?;
            // (The status is the one before this pass: `recompute` sets it after.)
            if !owner._loading.get() { commit(sync, owner._statusFlags.get() & (STATUS_PENDING | STATUS_ERROR))? }
            Ok(Value::undefined())
        })
    };
    let pass = || storeSetter(&draft, &body, false);
    if let Err(e) = if first { runDirect(pass) } else { pass() } {
        // A flight went up (NotReady out of the pass — the derive's own): the leaves' readers learn it from here.
        // A synchronous error the same way (#3956): every live reader re-derives and meets it.
        if !first { if e.is::<NotReadyError>() { wakeFamily(&fam)? } else { errorFamily(&fam, Some(e.clone()))? } }
        return Err(e);
    }
    // A pass that returned with a flight up (an iterator's sync first yield): the wake, as for the throw. Not a sync
    // pass that superseded one — the status it reads is the dead flight's (#3181).
    if owner._statusFlags.get() & STATUS_PENDING != 0
        && owner._x.get().is_some_and(|x| x._inFlight.with(|f| f.is_some()))
        && !owner._loading.get()
        && !first
    {
        wakeFamily(&fam)?;
    }
    Ok(owner)
}

/// A derived store's family and root (`opt`: an optimistic store's, its derive `fn` optional; the plain form has
/// none). `seed` `None` is `null`/`undefined` (an empty record).
pub fn createProjectionInternal(
    f: Option<ProjectionFn>,
    seed: Option<Object>,
    options: Option<&ProjectionOptions>,
    opt: bool,
) -> R<Object> {
    // projection.ts imports affects-marks: its module load (the `GlobalQueue._marked`/`_mark` hooks)
    crate::affects_marks::install();
    // and store.ts (its hooks), as importing it does
    crate::store::store::install();
    // Seedless (`fn` takes no draft): the root starts as an empty record. It is a draft like any seed, never
    // observable before the first landing (A25).
    let seed = seed.unwrap_or_else(Object::new);
    let keyOption = match options.and_then(|o| o.key.clone()) { None => ProjectionKey::Name("id".into()), Some(k) => k };
    let fam = Obj::new(StoreFamily::default());
    fam.st.set(Some(Func::from_rc(Rc::new(familyStatus))));
    fam._shallow.set(options.is_some_and(|o| o.shallow));
    fam.opt.set(opt);
    // The row key, for a child paired after the adoption (store.rs `adoptChild`, #3712) as the adoption pairs them.
    fam.key.set(Some(match &keyOption {
        ProjectionKey::Fn(k) => Some(k.clone()),
        ProjectionKey::Null => None,
        ProjectionKey::Name(name) => {
            let name = PropertyKey::str(name);
            Some(Func::from_rc(Rc::new(move |row: &Value| -> R<Value> {
                if isWrappable(row)? { if let Some(o) = Object::from_value(row) { return o.get(&name) } }
                Ok(Value::undefined())
            })))
        }
    }));
    let store = wrap(&seed, None, None, Some(Some(fam.clone())))?;
    if fam._shallow.get() {
        if let Some(t) = targetOf(&store)? { t.s.set(true) }
        markRawIngest(&seed)?;
    }
    let nodeOptions: Option<NodeOptions> = if options.is_some_and(|o| o.seedLoadingValue) {
        Some(NodeOptions { loadingValue: Some(Value::undefined()), ..Default::default() })
    } else {
        None
    };
    // OBSERVE: `storeOwners.set(target, getOwner())`, so attribution places the projection's property nodes under the
    // owner in scope (#4035).
    // OBSERVE: `options.name` / `options.loc` on the node options and `nameStore(store, name, loc)`.
    if let Some(f) = f {
        let compute: ComputeFn = {
            let (fam, store, keyOption) = (fam.clone(), store.clone(), keyOption.clone());
            Func::from_rc(Rc::new(move |_: Option<Value>| -> R<Value> {
                if fam.node.with(|n| n.is_none()) { fam.node.set(getOwner()) }
                runProjectionComputed(&store, &f, &keyOption, None, None)?;
                Ok(Value::undefined())
            }))
        };
        let node = computed(compute, nodeOptions.as_ref())?;
        node._config.set(node._config.get() & !CONFIG_AUTO_DISPOSE);
        fam.node.set(Some(node.clone()));
        // The derive's leaves are not its dependents: a mark's repoll (affects-marks) and a source's status (core
        // `propagateStatus`, `familyStatus`) reach their readers through this.
        node._fam.set(Some(fam.clone()));
    }
    Ok(store)
}

/// `createProjection(fn, seed, options?)` (the seeded overload): a derived store; `fn` runs in a computed and
/// writes its draft, readers of keys re-run only when the keys they read change (the firewall). `fn` may be async
/// or an async iterator; the seed (a value or a store) is a draft until the first landing (A25).
pub fn createProjection(f: ProjectionFn, seed: &Object, options: Option<&ProjectionOptions>) -> R<Object> {
    createProjectionInternal(Some(f), Some(seed.clone()), options, false)
}

/// `createProjection(fn, seed?: null, options?)` (the seedless overload: `fn` takes no draft and returns a complete
/// plain-object root; `options.seedLoadingValue` does not apply).
pub fn createProjectionSeedless(f: ProjectionFn, options: Option<&ProjectionOptions>) -> R<Object> {
    createProjectionInternal(Some(f), None, options, false)
}

/// `createStore(fn, seed, options)`: a projection with a user setter. Returns `[store, setStore]`.
pub fn createStoreDerived(f: ProjectionFn, seed: Option<Object>, options: Option<&ProjectionOptions>) -> R<ProjectionStoreReturn> {
    let store = createProjectionInternal(Some(f), seed, options, false)?;
    let s = store.clone();
    Ok((store, Func::from_rc(Rc::new(move |f: DraftFn| storeSetter(&s, &f, true)))))
}
