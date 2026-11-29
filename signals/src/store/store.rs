//! Port of `src/store/store.ts`: plain stores on L2 (plan sec. 31, S1).
//!
//! A store is a tree of L2 nodes and nothing else carries reactive state:
//!
//! - **Leaf nodes** (one per tracked-or-written key, lazy; `slotSignal`, one literal): `_value` committed,
//!   `_pendingValue` this batch's staging.
//! - **Presence nodes** (`in` tracks presence, not value — R13) and the **deep witness** (`deep()` subscribes one node
//!   per record).
//! - The **container node** `k` (plan sec. 31.3, Q-A): the `$TRACK` node given a value. `_value` is the committed
//!   backing, `_pendingValue` the pending backing the draft mutates — so a write to a key nobody reads has a staging
//!   home the scheduler owns. Structural readers (`ownKeys`, iteration, `$TRACK`, `length`, `deep`) subscribe to it;
//!   value readers never do (R1: node existence is unobservable).
//!
//! The committed backing (`t.v`) is owned raw (CoW: a user object is shared until the first write privatizes it and
//! its ancestor chain). It mutates at exactly one moment — the flush's commit (`_storeCommit`), after the container
//! node committed its staging. Reads: context-free readers see the committed backing until the flush; a pass sees the
//! staging (signal parity, RUL-1); the draft reads its own staging.
//!
//! Perf contracts (plan sec. 31.4): lazy nodes; one literal per node; O(written) per setter (`wk`); overlay drafts for
//! large plain records; zero allocation for adopted-but-unread objects.
//!
//! User data is `port::Object`; the proxy is `port::Proxy` over an empty shell with [`Traps`] as its handler. A slot
//! node's `_host` holds its target as `Value::with_eq(Obj<StoreTarget>)` and `_key` its key as
//! `PropertyKey::to_value()`; a container's value is its backing as `Object::to_value()`. The module's top-level
//! statements are [`install`].
#![allow(non_snake_case, dead_code)]
use crate::core::constants::*;
use crate::core::copies::checkForeignRead;
use crate::core::core::{
    captureWriteSnapshot, context, devRead, disposalDepth, inRefCallback, isEqualFn, notePromotedWrite, ownedScopeWriteMessage,
    pullComputed, read as readNode, setSignal, slotSignal, snapshotCaptureActive, stagedRead, stagedScreen, strictRead,
    strictReadActive, tracking, untrack, untrackDepth, verdict, writeHook, WriteSubject,
    REACTIVE_WRITE_IN_OWNED_SCOPE_SIGNAL_MESSAGE,
};
use crate::core::dev::{self, DiagnosticEvent, PostAwaitHolder};
use crate::core::error::{JsError, NotReadyError};
use crate::core::graph::{link, setSlotUnobserved};
use crate::core::heap::insertIntoHeap;
use crate::core::identities::{signalHook, Named};
use crate::core::owner::{getObserver, getOwner};
use crate::core::r#async::Flight;
use crate::core::scheduler::{
    dirtyQueue, flushTransaction, globalQueue, holdNode, insertSubs, installStoreHooks, joinFuture, joinPassTx, laneStageHook,
    list, observeFlightHook, passLane, queuePendingNode, resolveTx, schedule, txOf, GlobalQueue__slotFlight,
    GlobalQueue__storeNode, GlobalQueue__storeWrappable, Tx,
};
use crate::core::types::{EqualsFn, WriteArg, N};
use crate::core::{Global, R};
use crate::store::hooks::{affectsHooks, optHooks};
use crate::store::target::{
    asTarget, isOwned, lookupTarget, markDescendants, sameFam, setLookup, StoreFamily, StoreTarget, WrittenKeys, OWNER,
    OWNER_KEY,
};
use crate::store::types::{
    installShallowView, isRawValue, isWrappable, markRawIngest, markRawOne, rawValuesUsed, writeOverride, DraftFn, KeyFn,
    StoreOptions, StoreReturn, StoreSetter, PATCH, PROXY, RECORD, TARGET, TARGET_KEY, TRACK, TRACK_KEY,
};
use port::{Array, Descriptor, Func, Map, Obj, Object, PropertyKey, Proxy, ProxyHandler, Set, Slot, Symbol, Thrown, Value, WeakMap};
use std::cell::Cell;
use std::rc::Rc;

pub use crate::store::types::markRaw;

/// `SetStoreFunction<T> = (fn: (draft: T) => T | void) => void`
pub type SetStoreFunction = StoreSetter;

port::thread_local! {
    /// `$DEEP`: key of the deep-witness slot node (never a user key)
    static DEEP_: Symbol = Symbol::new(Some(if cfg!(feature = "dev") { "STORE_DEEP" } else { "0" }));
}
/// `$DEEP`
pub fn DEEP() -> Symbol { DEEP_.with(|s| s.clone()) }
fn DEEP_KEY() -> PropertyKey { PropertyKey::sym(&DEEP()) }

// ---- small helpers for the JS the TypeScript writes inline (not in the TypeScript)

/// a string key
fn K(s: &str) -> PropertyKey { PropertyKey::str(s) }
/// `k === sym` for a brand symbol (by identity: `PropertyKey`'s `==` cannot tell JS symbols apart on the web)
fn keyIs(k: &PropertyKey, sym: &Symbol) -> bool { k.symbol().is_some_and(|s| s.same(sym)) }
/// `k === "s"`
fn keyStr(k: &PropertyKey, s: &str) -> bool { k.as_str().as_deref() == Some(s) }
/// `v !== null && typeof v === "object"`: the object, if it is one (functions are not)
fn isObj(v: &Value) -> Option<Object> { if v.is_function() { None } else { Object::from_value(v) } }
/// `v` is the object `o` (`v === o`)
fn valIs(v: &Value, o: &Object) -> bool { Object::from_value(v).is_some_and(|x| x.same(o)) }
/// core's `isEqual` (`===`), objects compared by identity whatever `Value` carries them (a JS object read from a
/// property and the same object as an `Object` are one object)
fn isEqual(a: &Value, b: &Value) -> bool {
    a.strict_eq(b) || matches!((Object::from_value(a), Object::from_value(b)), (Some(x), Some(y)) if x.same(&y))
}
/// a target as a `Value` (what `$TARGET` answers, a slot node's `_host`, a backing's `$OWNER` stamp)
fn tval(t: &Obj<StoreTarget>) -> Value { Value::keyed(t.clone()) }
/// `t.px`
fn px(t: &Obj<StoreTarget>) -> Object { t.px.get().expect("a target's proxy") }
/// `t.px === o`
fn pxIs(t: &Obj<StoreTarget>, o: &Object) -> bool { t.px.get().is_some_and(|p| p.same(o)) }
/// `v?.[$TARGET]`: the target a value answers (a store proxy, or a projection's draft wrapper), if any
fn targetOfValue(v: &Value) -> R<Option<Obj<StoreTarget>>> {
    match Object::from_value(v) { Some(o) => Ok(asTarget(&o.get(&TARGET_KEY())?)), None => Ok(None) }
}
/// a container node's value: the backing it holds
fn backingOf(v: &Value) -> Object { Object::from_value(v).expect("a container node's value is a backing") }
/// a slot node's key
fn keyOf(node: &N) -> PropertyKey {
    PropertyKey::from_value(&node._key.get().expect("a slot node's key")).expect("a slot node's key is a property key")
}
/// `o.length` (a number, `NaN` when it has none)
fn lengthOf(o: &Object) -> R<f64> { Ok(o.get(&K("length"))?.to_number()) }
/// a set's members now (a loop that must stop early or may throw)
fn items<T: port::Key>(s: &Set<T>) -> Vec<T> { let mut v = vec![]; s.for_each(|x| v.push(x)); v }
/// `Reflect.ownKeys(dict)` of a per-key node dictionary (`Object.create(null)`): integer keys ascending, then strings,
/// then symbols, each in insertion order
fn dictKeys(m: &Map<PropertyKey, N>) -> Vec<PropertyKey> {
    let (mut ints, mut strs, mut syms) = (vec![], vec![], vec![]);
    m.for_each(|k, _| match k.as_index() { Some(i) => ints.push((i, k)), None => if k.is_symbol() { syms.push(k) } else { strs.push(k) } });
    port::sort_by_key(&mut ints, |e| e.0);
    let mut out: Vec<PropertyKey> = ints.into_iter().map(|e| e.1).collect();
    out.extend(strs);
    out.extend(syms);
    out
}
/// `d.get || d.set`
fn accessorDesc(d: &Descriptor) -> bool { d.get.as_ref().is_some_and(|g| g.truthy()) || d.set.as_ref().is_some_and(|s| s.truthy()) }
/// `od?.x !== nd?.x` for a descriptor field (a missing one is `undefined`)
fn fieldDiffers(a: Option<&Value>, b: Option<&Value>) -> bool {
    !isEqual(a.unwrap_or(&Value::undefined()), b.unwrap_or(&Value::undefined()))
}
/// `() => v`: a write of `v` as the value itself, never as an updater
fn thunk(v: Value) -> WriteArg { WriteArg::Update(Func::from_rc(Rc::new(move |_: Value| Ok(v.clone())))) }
/// `typeof nv === "function" ? () => nv : nv`
fn valueArg(nv: Value) -> WriteArg { if nv.is_function() { thunk(nv) } else { WriteArg::Value(nv) } }
#[inline] fn hasC(n: &N, b: u32) -> bool { (n._config.get() & b) != 0 }
#[inline] fn hasF(n: &N, b: u32) -> bool { (n._flags.get() & b) != 0 }
#[inline] fn hasS(n: &N, b: u32) -> bool { (n._statusFlags.get() & b) != 0 }
/// `t === flushTransaction`
fn isFlushTx(t: &Tx) -> bool { flushTransaction.get().is_some_and(|f| f.same(t)) }
/// `t._fam !== null`
fn hasFam(t: &Obj<StoreTarget>) -> bool { t._fam.with(|f| f.is_some()) }
/// `t.del?.has(key)`
fn deleted(t: &Obj<StoreTarget>, key: &PropertyKey) -> bool { t.del.with(|d| d.as_ref().is_some_and(|d| d.has(key))) }
/// `t.pb === src`
fn isPB(t: &Obj<StoreTarget>, src: &Object) -> bool { t.pb.with(|p| p.as_ref().is_some_and(|p| p.same(src))) }
/// `wrap(v, target, key)` of a wrappable value, as a value
fn wrapV(v: &Value, target: &Obj<StoreTarget>, key: &PropertyKey) -> R<Value> {
    Ok(wrap(&isObj(v).expect("a wrappable value is an object"), Some(target), Some(key), None)?.to_value())
}

/// (not in the TypeScript) a slot node's `_host`: its target
pub fn hostOf(node: &N) -> Option<Obj<StoreTarget>> {
    node._host.with(|h| h.as_ref().and_then(asTarget))
}
/// (not in the TypeScript) `(n as any)._host?._fam?.node`: a slot node's family derive (core's `_fam` sites)
pub fn hostFamilyNode(n: &N) -> Option<N> { hostOf(n).and_then(|t| t._fam.get()).and_then(|f| f.node.get()) }

// ---- wrap / dedupe

/// `function TargetShape(value, parent, parentKey, fam)`: the pre-shaped target constructor (every field assigned in
/// one fixed order). In Solid it is the proxy's handler too (`TargetShape.prototype = traps`); here that is [`Traps`].
fn TargetShape(value: &Object, parent: Option<&Obj<StoreTarget>>, parentKey: Option<&PropertyKey>, fam: Option<Obj<StoreFamily>>) -> R<StoreTarget> {
    // Chained-backing flag (backing IS another store's proxy, §7b) — cached so the hot read path never does a per-read
    // symbol lookup on the backing.
    let ch = !value.get(&TARGET_KEY())?.is_undefined();
    let o = fam.as_ref().is_some_and(|f| f.opt.get());
    Ok(StoreTarget {
        v: Slot::new(value.clone()),
        ch: Cell::new(ch),
        pb: Slot::new(None),
        n: Slot::new(None),
        h: Slot::new(None),
        k: Slot::new(None),
        dk: Slot::new(None),
        u: Slot::new(parent.cloned()),
        pk: Slot::new(parentKey.cloned()),
        px: Slot::new(None),
        d: Cell::new(false),
        a: Cell::new(false),
        sc: Cell::new(0),
        kc: Cell::new(0),
        nc: Cell::new(0),
        hc: Cell::new(0),
        _fam: Slot::new(fam),
        o: Cell::new(o),
        s: Cell::new(false),
        ovl: Cell::new(false),
        del: Slot::new(None),
        wk: Slot::new(None),
        #[cfg(not(limonite))]
        _weak: Default::default(),
    })
}

/// A target and its proxy (an empty shell, `[]` or `{}`: V8 checks trap results against the shell's own keys), its
/// lookup entry. `fam`: `None` is left out (the parent's family, or none), `Some(None)` an explicit `null`.
fn createTarget(value: &Object, parent: Option<&Obj<StoreTarget>>, parentKey: Option<&PropertyKey>, fam: Option<Option<Obj<StoreFamily>>>) -> R<Obj<StoreTarget>> {
    let fam = match fam { Some(f) => f, None => parent.and_then(|p| p._fam.get()) };
    let t = Obj::new(TargetShape(value, parent, parentKey, fam)?);
    // Empty: V8 checks trap results against the proxy target's own keys.
    let shell = if value.is_array() { Object::new_array() } else { Object::new() };
    t.px.set(Some(Proxy::new(&shell, Rc::new(Traps { target: t.clone() }))));
    setLookup(value, &t);
    // TEST: `ingestedRaw.add(value)` for a value the store does not own.
    Ok(t)
}

/// The proxy wrapping `value` (in `fam`; `None` is left out: the parent's family), made on first need; a markRaw'd
/// value, and a same-family or plain-store proxy, come back as they are.
pub fn wrap(value: &Object, parent: Option<&Obj<StoreTarget>>, parentKey: Option<&PropertyKey>, fam: Option<Option<Obj<StoreFamily>>>) -> R<Object> {
    let fam = match fam { Some(f) => f, None => parent.and_then(|p| p._fam.get()) };
    // markRaw'd values never wrap through ANY store (R42; sticky raw-marking is one half of the
    // never-both-wrapped-and-raw invariant, RUL-12).
    if rawValuesUsed.get() && isRawValue(&value.to_value()) { return Ok(value.clone()) }
    if let Some(existing) = lookupTarget(value, fam.as_ref())? { return Ok(px(&existing)) }
    let t = asTarget(&value.get(&TARGET_KEY())?);
    if let Some(t) = t.filter(|t| pxIs(t, value)) {
        // Foreign-family proxies re-wrap into THIS family (writes stay isolated); same-family and plain-store
        // proxies pass through.
        if fam.is_none() || sameFam(t._fam.get().as_ref(), fam.as_ref()) { return Ok(value.clone()) }
        return Ok(px(&createTarget(value, parent, parentKey, Some(fam))?));
    }
    Ok(px(&createTarget(value, parent, parentKey, Some(fam))?))
}

/// Unwrap our own proxies to their current backing; leave everything else. A projection draft wrapper is registered
/// as its target's alias (projection.ts `wrapDraft`) — adopted as a backing, it would forward to itself (#3767).
pub fn unwrapValue(v: &Value) -> R<Value> {
    let Some(o) = isObj(v) else { return Ok(v.clone()) };
    if let Some(t) = asTarget(&o.get(&TARGET_KEY())?) {
        if pxIs(&t, &o) || lookupTarget(&o, t._fam.get().as_ref())?.is_some_and(|x| x.same(&t)) {
            // A draft escaping into other storage must be a REAL container that becomes this target's committed
            // backing at fold (the shared-raw contract) — a prototype overlay is neither.
            if t.ovl.get() { materializePB(&t)?; }
            return Ok(t.pb.get().unwrap_or_else(|| t.v.get()).to_value());
        }
    }
    Ok(v.clone())
}

// ---- nodes: pure subscription points (values used only for equality gating)

/// `slotNodeEquals`: the comparator of every leaf, `host` its target (Solid's one shared function reads it as
/// `this._host`; here each leaf's closure carries it). Logical-slot equality: values resolving to the same child
/// target are the same slot (privatization/adoption swap raw identity without changing the logical value — only
/// changed leaves notify, R9).
fn slotNodeEquals(host: &Obj<StoreTarget>, a: &Value, b: &Value) -> R<bool> { Ok(isEqual(a, b) || sameLogicalSlot(host, a, b)?) }
/// `slotNodeEquals` as a leaf's `_equals`. Traced: the target it carries holds the leaf (natively the collector must
/// see the edge to free a store).
fn slotEquals(host: &Obj<StoreTarget>) -> EqualsFn { Func::traced(host.clone(), slotNodeEquals) }

/// `never = false`: the deep witness's comparator — the store decides when it notifies (`equals: false` is `None`).
fn never() -> Option<EqualsFn> { None }

/// `a === b || (a !== a && b !== b)` (SameValueZero for keys)
pub fn sameKey(a: &Value, b: &Value) -> bool { isEqual(a, b) || (!a.strict_eq(a) && !b.strict_eq(b)) }

/// The container node's comparator: a staging is a backing (identity — a pending backing is never "equal" to the
/// committed one). A guess never sits on the container: it is the target's carrier's (optimistic.ts, S2).
pub fn containerEquals(_a: &Value, _b: &Value) -> bool { isEqual(_a, _b) }
port::thread_local! {
    static CONTAINER_EQUALS: EqualsFn = Func::from_rc(Rc::new(|a: &Value, b: &Value| Ok(containerEquals(a, b))));
}
fn containerEqualsFn() -> EqualsFn { CONTAINER_EQUALS.with(|f| f.clone()) }

fn sameLogicalSlot(target: &Obj<StoreTarget>, a: &Value, b: &Value) -> R<bool> {
    let (Some(a), Some(b)) = (isObj(a), isObj(b)) else { return Ok(false) };
    let fam = target._fam.get();
    let Some(at) = lookupTarget(&a, fam.as_ref())? else { return Ok(false) };
    Ok(lookupTarget(&b, fam.as_ref())?.is_some_and(|bt| bt.same(&at)))
}

port::thread_local! {
    /// Slot nodes whose last subscriber left while they still held a staging: released at the commit that resolves
    /// it (`drainFolds`).
    static deferredReleases: Set<N> = Set::new();
}
fn deferredReleasesSet() -> Set<N> { deferredReleases.with(|s| s.clone()) }

fn releaseSlot(node: &N) {
    let t = hostOf(node).expect("a slot node's target");
    let key = keyOf(node);
    if keyIs(&key, &TRACK()) {
        if t.k.get().is_some_and(|k| k.same(node)) { t.k.set(None) }
    } else if keyIs(&key, &PATCH()) {
        return; // a guess carrier lives and dies with its lane (optimistic.ts sweep)
    } else if keyIs(&key, &DEEP()) {
        if t.dk.get().is_some_and(|k| k.same(node)) { t.dk.set(None) }
    } else if let Some(n) = t.n.get().filter(|n| n.get(&key).is_some_and(|x| x.same(node))) {
        n.delete(&key);
        // An emptied dictionary is dropped (#5024): the target outlives its readers while the app holds the raw
        // object.
        t.nc.set(t.nc.get() - 1);
        if t.nc.get() == 0 { t.n.set(None) }
    } else if let Some(h) = t.h.get().filter(|h| h.get(&key).is_some_and(|x| x.same(node))) {
        h.delete(&key);
        t.hc.set(t.hc.get() - 1);
        if t.hc.get() == 0 { t.h.set(None) }
    }
    // The family's index keeps only targets that still carry a node.
    if let Some(fam) = t._fam.get() {
        if t.nc.get() == 0 && t.k.with(|k| k.is_none()) && t.dk.with(|k| k.is_none()) && t.h.with(|h| h.is_none()) {
            fam.live.delete(&t);
        }
    }
}

/// A node was born on `target`: a family target enters the live index.
fn noteNode(target: &Obj<StoreTarget>, node: &N, key: &PropertyKey) -> R<()> {
    if let Some(fam) = target._fam.get() { fam.live.add(target.clone()) }
    markDescendants(target);
    if let Some(h) = affectsHooks.get() { (h._born)(target, node, key)? }
    Ok(())
}

// Shared slot-node release handler: registered once (`install`); the core sweep dispatches CONFIG_SLOT_NODE nodes
// here (graph.rs). A dropped node is unreachable through the store — a fresh read makes a fresh node. A staged write
// — or a lane's value (a guess, S4) — is state only the node holds: its release waits for the commit that resolves
// it. So does a leaf of a held container (#4146).
fn slotKept(node: &N) -> bool {
    node._pendingValue.with(|p| p.is_some())
        || hasC(node, CONFIG_OVERRIDE)
        || hostOf(node).and_then(|t| t.k.get()).is_some_and(|k| hasC(&k, CONFIG_HELD))
}
/// The handler `setSlotUnobserved` installs.
fn slotUnobserved(node: &N) {
    if slotKept(node) { deferredReleasesSet().add(node.clone()) } else { releaseSlot(node) }
}

/// A node born while its container has a staging is born from the two frames (A29): committed from the committed
/// backing, the staging from the pending one — and held by the container's transaction when the container is held
/// (#3706: the unit of the hold is the key — a key the batch left unchanged stages nothing and holds no one).
fn bornStaged(target: &Obj<StoreTarget>, node: &N, staged: Value, key: &PropertyKey) -> R<()> {
    if let Some(eq) = node._equals.get() { if eq(&node._value.get(), &staged)? { return Ok(()) } }
    queuePendingNode(node);
    node._pendingValue.set(Some(staged));
    let Some(k) = target.k.get() else { return Ok(()) }; // a node-less staging holds nothing (`stageOn`)
    // The staging is a derive's lane pass's (`stageOn` → `holdWithDerive` listed the container in the lane, #4478),
    // not a guess's: the leaf takes it as the lane's derivation (E3, D-25; #4451, D-39).
    if laneStageHook.with(|s| s.with(|h| h.is_some())) && (k._config.get() & (CONFIG_OVERRIDE | CONFIG_GUESS)) == CONFIG_OVERRIDE {
        holdWithDerive(target, node, Some(&txOf(&k)));
    }
    // Held by the container's transaction only for a key the HELD staging changed — a mainline layer's change above
    // it stages mainline. (A container carrying a guess is a lane's: the flush's park decides — unless a correction
    // folded under the guess, D-34: the key is that correction's hold's.)
    else if hasC(&k, CONFIG_HELD) && heldKeyChanged(target, key, true)? {
        let l = txOf(&k);
        if !hasC(&k, CONFIG_OVERRIDE) || l.folded.with(|f| f.is_some()) {
            holdNode(node, &resolveTx(&l._parent.get().unwrap_or_else(|| l.clone())));
        }
    }
    // A28 (4): a batch written inside a creation-time pass is promoted — its late-materialized leaf with it.
    if hasC(&k, CONFIG_PROMOTED) { notePromotedWrite(node) }
    Ok(())
}

/// The leaf for `key`, made on first need. `accKnown` (first-read dedupe): the get trap's accessor probe passed
/// through, so creation skips the second descriptor scan (-1 = unknown, the default; 0/1 = probed).
pub fn getNode(target: &Obj<StoreTarget>, key: &PropertyKey, accKnown: i8) -> R<N> {
    let nodes = match target.n.get() { Some(m) => m, None => { let m = Map::new(); target.n.set(Some(m.clone())); m } };
    if let Some(node) = nodes.get(key) { return Ok(node) }
    // Accessor-ness resolved ONCE per node (no per-object descriptor scan on reads): accessor keys serve through
    // Reflect.get with the proxy receiver.
    let pb = target.pb.get();
    let v = committed(target).get(key)?;
    let acc = if accKnown == -1 { isAccessorKey(&pb.clone().unwrap_or_else(|| target.v.get()), key)? } else { accKnown == 1 };
    let created = slotSignal(v, slotEquals(target), tval(target), key.to_value(), acc);
    if let Some(pb) = pb {
        if !created.acc.get() {
            let staged = if deleted(target, key) { Value::undefined() } else { pb.get(key)? };
            bornStaged(target, &created, staged, key)?;
        }
    }
    // OBSERVE: property nodes named by path segment ("store.todos"), with the store's `loc` and owner.
    nodes.set(key.clone(), created.clone());
    target.nc.set(target.nc.get() + 1);
    noteNode(target, &created, key)?;
    Ok(created)
}

pub fn getHasNode(target: &Obj<StoreTarget>, key: &PropertyKey) -> R<N> {
    let nodes = match target.h.get() { Some(m) => m, None => { let m = Map::new(); target.h.set(Some(m.clone())); m } };
    if let Some(node) = nodes.get(key) { return Ok(node) }
    let created = slotSignal(Value::with_eq(committed(target).has(key)?), isEqualFn(), tval(target), key.to_value(), false);
    if let Some(pb) = target.pb.get() {
        let staged = pb.has(key)? && !deleted(target, key);
        bornStaged(target, &created, Value::with_eq(staged), key)?;
    }
    // OBSERVE: the node's owner stamp.
    nodes.set(key.clone(), created.clone());
    target.hc.set(target.hc.get() + 1);
    noteNode(target, &created, key)?;
    Ok(created)
}

/// Observe tier: a guess carrier's label (`<store>.$guess`), location and owner.
pub fn nameCarrier(_g: &N, _t: &Obj<StoreTarget>) {
    // OBSERVE: `_name` = `<store name>.$guess`, `_loc`, and the owner stamp (attribution only).
}

/// The container node (plan sec. 31.3): created by the first structural subscription or the first write that needs
/// to stage. Its committed value is the committed backing.
pub fn getContainerNode(target: &Obj<StoreTarget>) -> R<N> {
    if let Some(k) = target.k.get() { return Ok(k) }
    let k = slotSignal(target.v.get().to_value(), containerEqualsFn(), tval(target), TRACK_KEY().to_value(), false);
    target.k.set(Some(k.clone()));
    // OBSERVE: the node's owner stamp.
    noteNode(target, &k, &TRACK_KEY())?;
    // Born while a batch is staged without a node (`stageOn`): the node takes the staging as its own — the pre-batch
    // backing committed, the pending backing staged — so whoever asked for it reads the frame it would have read had
    // the node been there from the write.
    if let Some(pb) = target.pb.get() {
        if !directCommit.get() {
            k._value.set(preBatch(target).to_value());
            k._pendingValue.set(Some(pb.to_value()));
            queuePendingNode(&k);
        }
    }
    Ok(k)
}

/// Q-A's escape hatch (plan sec. 33; measured plan sec. 41.4): a staging needs the container node as its home only
/// when something can read the frame through it — a structural subscriber (the node exists), lane work, a pass
/// outside a flush (its write is promoted at the pass's end, A28 (4)), or a derive a transaction holds. Otherwise the
/// backing and the fold queue are the whole staging. If the flush parks, the seam materializes and holds the node
/// then (`storeParkHook`).
fn stageOn(target: &Obj<StoreTarget>, pb: &Object) -> R<()> {
    if target.k.with(|k| k.is_none())
        && passLane.with(|s| s.with(|l| l.is_none()))
        && (context.with(|s| s.with(|c| c.is_none())) || globalQueue()._running.get())
        && !deriveHolds(target)
    {
        return Ok(());
    }
    let k = getContainerNode(target)?;
    if k._pendingValue.with(|p| p.is_none()) { queuePendingNode(&k) }
    k._pendingValue.set(Some(pb.to_value()));
    // A28 (4): a write issued inside a pass outside a flush (a creation-time derive) is promoted at the pass's end —
    // the batch with it.
    if context.with(|s| s.with(|c| c.is_some())) { notePromotedWrite(&k) }
    if hasFam(target) && !userWrite.get() { holdWithDerive(target, &k, None) }
    Ok(())
}

/// The projection's derive is held by a transaction and this is its own write (not a user setter's): the staging is
/// the derive's (`holdWithDerive`).
fn deriveHolds(target: &Obj<StoreTarget>) -> bool {
    let fw = target._fam.get().and_then(|f| f.node.get());
    fw.is_some_and(|fw| !userWrite.get() && hasC(&fw, CONFIG_HELD))
}

/// `storePark` (installed with `installStoreHooks`): the flush parks with `t`.
fn storePark(t: &Tx) -> R<()> {
    let list = foldList.get();
    let mut i = 0;
    while i < list.len() {
        let target = list.get(i).unwrap();
        if target.k.with(|k| k.is_none()) && target.pb.with(|p| p.is_some()) { holdNode(&getContainerNode(&target)?, t) }
        i += 1;
    }
    if let Some(h) = optHooks.get() { (h.park)(t)? }
    Ok(())
}

port::thread_local! {
    /// Set where the only deep node is created, so a bundle without deep() folds its guards away.
    pub static deepUsed: Cell<bool> = const { Cell::new(false) };
}

fn getDeepNode(target: &Obj<StoreTarget>) -> R<N> {
    if let Some(dk) = target.dk.get() { return Ok(dk) }
    deepUsed.set(true);
    let dk = slotSignal(Value::with_eq(0.0f64), containerEqualsFn(), tval(target), DEEP_KEY().to_value(), false);
    dk._equals.set(never());
    target.dk.set(Some(dk.clone()));
    // OBSERVE: the node's owner stamp.
    noteNode(target, &dk, &DEEP_KEY())?;
    Ok(dk)
}

pub fn bumpDeep(t: &Obj<StoreTarget>) -> R<()> {
    if let Some(dk) = t.dk.get() { setSignal(&dk, WriteArg::Value(Value::with_eq(1.0f64)))?; }
    Ok(())
}

/// The structural readers' one notification: a membership/arrangement change on the container (the staging is
/// already on the node; `setSignal` re-stages the same backing and walks the subscribers — and, on later steps,
/// routes a held or lane-owned container the way any node is).
fn notifyContainer(k: &N, pb: &Object) -> R<()> {
    // A container carrying an arrangement guess takes the write as a landing on the guess (`laneWrite` →
    // `supersede`, judged by `containerEquals`); otherwise the structural readers are walked. Not a derive's lane pass
    // that listed the container already (#4478, #4843).
    if (k._config.get() & (CONFIG_OVERRIDE | CONFIG_GUESS)) == (CONFIG_OVERRIDE | CONFIG_GUESS) {
        setSignal(k, WriteArg::Value(pb.to_value()))?;
    } else {
        if hasC(k, CONFIG_HELD) { joinFuture(Some(&txOf(k))) }
        if snapshotCaptureActive.get() { captureWriteSnapshot(k, k._value.get()) }
        insertSubs(k);
        schedule();
    }
    Ok(())
}

// Observe-tier labels and owners (attribution).
fn storeRoot(target: &Obj<StoreTarget>) -> Obj<StoreTarget> {
    let mut root = target.clone();
    while let Some(u) = root.u.get() { root = u }
    root
}
// OBSERVE: `storeRootOwner` and `stampNodeOwner` (a node's `_owner` from `storeOwners`), and the `storeNames` /
// `storeLocs` WeakMaps (the store's `name` and `loc` options, carried onto every property node).

/// Observe tier: records the store's `name`/`loc` for its property nodes' labels.
pub fn nameStore(_proxy: &Object, _name: Option<&str>, _loc: Option<&str>) -> R<()> {
    // OBSERVE: `storeNames.set(target, name)`, `storeLocs.set(target, loc)` (once the attribution engine is on).
    Ok(())
}

// ---- clones (CoW privatization)

/// `hasOwn.call(o, key)`
fn hasOwn(o: &Object, key: &PropertyKey) -> R<bool> { o.has_own(key) }
/// `protoOf = Object.getPrototypeOf`
pub fn protoOf(o: &Object) -> R<Option<Object>> { o.get_prototype_of() }
/// `setProto = Object.setPrototypeOf` (returns the object)
fn setProto(o: &Object, proto: Option<&Object>) -> R<Object> { o.set_prototype_of(proto.cloned())?; Ok(o.clone()) }
/// `lookupGetter.call(o, key)` (`__lookupGetter__`): the getter of the first object on the chain with `key` own
/// (`undefined`: `None`)
fn lookupGetter(o: &Object, key: &PropertyKey) -> R<Option<Value>> {
    let mut cur = Some(o.clone());
    while let Some(c) = cur {
        if let Some(d) = c.get_own_property_descriptor(key)? { return Ok(d.get.filter(|g| !g.is_undefined())) }
        cur = c.get_prototype_of()?;
    }
    Ok(None)
}
/// `lookupSetter.call(o, key)` (`__lookupSetter__`)
fn lookupSetter(o: &Object, key: &PropertyKey) -> R<Option<Value>> {
    let mut cur = Some(o.clone());
    while let Some(c) = cur {
        if let Some(d) = c.get_own_property_descriptor(key)? { return Ok(d.set.filter(|g| !g.is_undefined())) }
        cur = c.get_prototype_of()?;
    }
    Ok(None)
}
/// `propertyIsEnumerable.call(o, key)`
fn propertyIsEnumerable(o: &Object, key: &PropertyKey) -> R<bool> {
    Ok(o.get_own_property_descriptor(key)?.is_some_and(|d| d.enumerable == Some(true)))
}
/// (not in the TypeScript) `p === q` for prototypes (`null` is `None`)
fn sameProto(p: &Option<Object>, q: &Option<Object>) -> bool {
    match (p, q) { (None, None) => true, (Some(a), Some(b)) => a.same(b), _ => false }
}

fn isOwnAccessor(src: &Object, key: &PropertyKey) -> R<bool> {
    Ok(hasOwn(src, key)? && (lookupGetter(src, key)?.is_some() || lookupSetter(src, key)?.is_some()))
}

// Own accessors, and a class's prototype getters (they run on the proxy).
fn isAccessorKey(src: &Object, key: &PropertyKey) -> R<bool> {
    Ok(isOwnAccessor(src, key)? || (!keyStr(key, "__proto__") && !hasOwn(src, key)? && lookupGetter(src, key)?.is_some()))
}

/// `{ ...source }`: own enumerable properties as data properties of a new plain object
fn spreadObject(source: &Object) -> R<Object> {
    let clone = Object::new();
    for key in source.own_keys()? {
        if propertyIsEnumerable(source, &key)? { clone.define_property(&key, Descriptor::data(source.get(&key)?))?; }
    }
    Ok(clone)
}
/// `source.slice()` of an array (holes stay holes)
fn sliceArray(source: &Object) -> R<Object> {
    let a = Object::new_array();
    let n = lengthOf(source)? as u32;
    for i in 0..n { let k = PropertyKey::index(i); if hasOwn(source, &k)? { a.set(&k, source.get(&k)?)?; } }
    a.set(&K("length"), Value::with_eq(n as f64))?;
    Ok(a)
}
/// `[...source]` of an array (holes read as `undefined`)
fn spreadArray(source: &Object) -> R<Object> {
    let a = Object::new_array();
    let n = lengthOf(source)? as u32;
    for i in 0..n { let k = PropertyKey::index(i); a.set(&k, source.get(&k)?)?; }
    Ok(a)
}

/// Shallow clone into store ownership. Plain data (grade 2) spreads; anything else copies descriptors (accessors
/// kept, everything made configurable).
pub fn cloneRaw(source: &Object, t: &Obj<StoreTarget>) -> R<Object> {
    if t.sc.get() == 0 { scanAccessorsOnce(t)?; }
    if t.sc.get() == 2 {
        let clone = spreadObject(source)?;
        clone.set(&OWNER_KEY(), tval(t))?;
        return Ok(clone);
    }
    // A plain array with no accessors and no named keys beyond `length` (`kc` counts own keys) clones by `slice()`:
    // the descriptor path allocates one descriptor per element, O(n) per first draft write.
    let clone;
    if !t.a.get() && (t.kc.get() as f64) <= lengthOf(source)? + 1.0 && sameProto(&protoOf(source)?, &Some(Object::array_prototype())) {
        clone = sliceArray(source)?;
    } else {
        let mut descs: Vec<(PropertyKey, Descriptor)> = vec![];
        for key in source.own_keys()? {
            let Some(mut d) = source.get_own_property_descriptor(&key)? else { continue };
            if keyStr(&key, "length") && source.is_array() { continue }
            d.configurable = Some(true);
            if !accessorDesc(&d) { d.writable = Some(true) } else { t.a.set(true) }
            descs.push((key, d));
        }
        // An array subclass keeps its prototype (#4670): the copy is a real array (`Array.isArray`, exotic `length`)
        // re-prototyped to the source's.
        clone = if source.is_array() { setProto(&Object::new_array(), protoOf(source)?.as_ref())? } else { Object::create(protoOf(source)?.as_ref()) };
        for (key, d) in descs { clone.define_property(&key, d)?; }
    }
    clone.set(&OWNER_KEY(), tval(t))?;
    Ok(clone)
}

/// Wide plain clone (many keys): null-prototype build, then reset.
fn wideClone(source: &Object, t: &Obj<StoreTarget>) -> R<Object> {
    let clone = Object::create(None);
    for key in source.own_keys()? { clone.set(&key, source.get(&key)?)?; }
    setProto(&clone, Some(&Object::object_prototype()))?;
    clone.set(&OWNER_KEY(), tval(t))?;
    Ok(clone)
}

fn copyOwn(to: &Object, from: &Object, key: &PropertyKey) -> R<()> {
    let d = from.get_own_property_descriptor(key)?.expect("copyOwn: an own key");
    // (An array's `length` is assigned: the same as defining it with its own descriptor, which port's native objects
    // refuse — non-configurable — though they support `length` itself.)
    if to.is_array() && keyStr(key, "length") && !accessorDesc(&d) {
        to.set(key, d.value.unwrap_or_default())?;
    } else if accessorDesc(&d) || d.enumerable != Some(true) || d.writable != Some(true) || d.configurable != Some(true) {
        to.define_property(key, d)?;
    } else {
        to.set(key, d.value.unwrap_or_default())?;
    }
    Ok(())
}

/// One descriptor scan per container (grade 1/2, `a`, `kc`).
fn scanAccessorsOnce(target: &Obj<StoreTarget>) -> R<bool> {
    let src = target.v.get();
    let keys = src.own_keys()?;
    let mut plain = sameProto(&protoOf(&src)?, &Some(Object::object_prototype()));
    for key in &keys {
        if isOwnAccessor(&src, key)? {
            target.a.set(true);
            plain = false;
            break;
        }
        if plain && !propertyIsEnumerable(&src, key)? { plain = false }
    }
    target.sc.set(if plain { 2 } else { 1 });
    target.kc.set(keys.len() as i32);
    Ok(!target.a.get())
}

// ---- the pending backing

const OVERLAY_MIN_KEYS: i32 = 32;
const OVERLAY_REBUILD_MAX_KEYS: i32 = 1024;
const OVERLAY_REBUILD_MIN_ADDS: usize = 16;
port::thread_local! {
    /// `WK_ALL`: the written-keys bound is unusable (an array length write); compared by identity
    static WK_ALL_: Obj<WrittenKeys> = Obj::new(WrittenKeys::default());
}
/// `WK_ALL`
fn WK_ALL() -> Obj<WrittenKeys> { WK_ALL_.with(|w| w.clone()) }
fn isWkAll(w: &Option<Obj<WrittenKeys>>) -> bool { w.as_ref().is_some_and(|w| w.same(&WK_ALL())) }

fn plainProto(o: &Object) -> R<bool> {
    let p = protoOf(o)?;
    Ok(match &p { None => true, Some(p) => p.same(&Object::object_prototype()) || p.same(&Object::array_prototype()) })
}

/// An overlay with many adds (or any delete) rebuilds the committed container at flatten so its shape stays fast
/// (#3689).
fn overlayRebuilds(t: &Obj<StoreTarget>, pb: &Object) -> R<bool> {
    if t.kc.get() > OVERLAY_REBUILD_MAX_KEYS { return Ok(false) }
    if t.del.with(|d| d.as_ref().is_some_and(|d| d.size() > 0)) { return Ok(true) }
    let wk = t.wk.get();
    if let Some(w) = &wk {
        if !w.same(&WK_ALL()) && w.u.with(|u| u.is_none()) && w.keys.size() <= OVERLAY_REBUILD_MIN_ADDS { return Ok(false) }
    }
    let v = t.v.get();
    let mut adds = 0;
    for key in pb.own_keys()? {
        if !hasOwn(&v, &key)? {
            adds += 1;
            if adds > OVERLAY_REBUILD_MIN_ADDS { return Ok(true) }
        }
    }
    Ok(false)
}

/// Downgrade an overlay to a real clone (a consumer needs a container).
pub fn materializePB(target: &Obj<StoreTarget>) -> R<Object> {
    let pb = target.pb.get().expect("materializePB: a pending backing");
    if !target.ovl.get() { return Ok(pb) }
    let base = if target.sc.get() == 2 { wideClone(&target.v.get(), target)? } else { cloneRaw(&target.v.get(), target)? };
    let clone = overlayOnto(target, &base, &pb)?;
    target.pb.set(Some(clone.clone()));
    // The staging IS the pending backing: re-point the container node.
    if let Some(k) = target.k.get() {
        if k._pendingValue.with(|p| p.as_ref().is_some_and(|p| valIs(p, &pb))) { k._pendingValue.set(Some(clone.to_value())) }
    }
    Ok(clone)
}

/// The batch's pending backing, created on the first draft write: an overlay of an owned plain-data record above the
/// key threshold, a clone otherwise. Staged on the container node (the scheduler owns its lifetime) and queued for the
/// fold at the flush's commit.
fn ensurePB(target: &Obj<StoreTarget>) -> R<Object> {
    let pb = target.pb.get();
    // An optimistic edit composes on the view the user saw and becomes guesses at the setter's exit: nothing is
    // staged, nothing folds (optimistic.ts).
    if let Some(h) = optHooks.get() {
        if target.o.get() && userWrite.get() && !pendingNotifySet().has(target) {
            let d = (h.draft)(target)?;
            target.pb.set(Some(d.clone()));
            return Ok(d);
        }
    }
    match pb {
        Some(p) if !isOwned(&p)? => {
            // An adopted object awaiting its fold is the user's: the draft writes a clone of it. The clone is the
            // batch's staging — unless the adoption is HELD (another transaction's): then the held staging stays the
            // adoption and the draft is a mainline layer above it (#3612/#3688). The holder's own write joins its hold
            // (D-8, A34): the clone is the staging its landing commits (#5093).
            let c = cloneRaw(&p, target)?;
            target.pb.set(Some(c.clone()));
            if let Some(k) = target.k.get() {
                if !hasC(&k, CONFIG_HELD) || isFlushTx(&txOf(&k)) { k._pendingValue.set(Some(c.to_value())) }
            }
            Ok(c)
        }
        Some(p) => Ok(p),
        None => {
            let v = target.v.get();
            if !directCommit.get() { queueFold(target) }
            let pb;
            if !target.ch.get()
                && !v.is_array()
                && (if target.sc.get() != 0 { !target.a.get() } else { scanAccessorsOnce(target)? })
                && target.kc.get() > OVERLAY_MIN_KEYS
                && isOwned(&v)?
            {
                pb = Object::create(Some(&v));
                target.pb.set(Some(pb.clone()));
                target.ovl.set(true);
            } else {
                match cloneRaw(&v, target) {
                    Ok(c) => {
                        pb = c;
                        target.pb.set(Some(pb.clone()));
                    }
                    Err(e) => {
                        // #4808: a nested write through a chained store still loading its first answer (the clone
                        // reads it) is dropped, as a write to a loading store is — the first answer replaces it (A25)
                        // — and the outer keeps following the inner store.
                        if !e.is::<NotReadyError>() { return Err(e) }
                        if cfg!(feature = "dev") { devWriteThroughLoading(target) }
                        // The write lands on a backing no one reads.
                        return Ok(Object::new());
                    }
                }
            }
            if !directCommit.get() { stageOn(target, &pb)? }
            Ok(pb)
        }
    }
}

/// Privatize `target`'s committed backing (and its ancestor chain — a shared parent cannot point at an owned child).
/// Not a reactive event.
fn privatizeCommitted(target: &Obj<StoreTarget>) -> R<()> {
    if isOwned(&target.v.get())? { return Ok(()) }
    let before = target.v.get();
    let clone = cloneRaw(&before, target)?;
    // Mid-batch (a staging is open on this target) the fold still sees the backing the batch started from: the queue
    // recorded it (`foldOlds`).
    target.v.set(clone);
    target.ch.set(false);
    if let Some(u) = target.u.get() {
        privatizeCommitted(&u)?;
        // TEST: devAssertNeverUserMutation(target.u.v)
        let pv = u.v.get();
        let slot = parentSlotKey(target, &before.to_value())?;
        if valIs(&pv.get(&slot)?, &before) { pv.set(&slot, target.v.get().to_value())?; }
    }
    Ok(())
}

/// The key this target sits under in its parent — re-resolved by identity when an array parent moved it (#3282).
/// Not searched when the slot already holds this target's backing.
fn parentSlotKey(target: &Obj<StoreTarget>, expected: &Value) -> R<PropertyKey> {
    let pk = target.pk.get().expect("parentSlotKey: a parent key");
    let pv = target.u.get().expect("parentSlotKey: a parent").v.get();
    let at = pv.get(&pk)?;
    if isEqual(&at, expected) || valIs(&at, &target.v.get()) || !pv.is_array() { return Ok(pk) }
    let n = lengthOf(&pv)? as u32;
    let mut found = None;
    for i in 0..n { if isEqual(&pv.get(&PropertyKey::index(i))?, expected) { found = Some(i); break } }
    let Some(i) = found else { return Ok(pk) };
    let at = PropertyKey::index(i);
    target.pk.set(Some(at.clone()));
    Ok(at)
}

/// Overlay flatten (#3044): own keys onto the owned committed backing in place — the backing keeps its identity.
fn flattenOverlay(t: &Obj<StoreTarget>, pb: &Object) -> R<()> {
    privatizeCommitted(t)?;
    overlayOnto(t, &t.v.get(), pb)?; // the caller (`foldTarget`) closes the staging
    Ok(())
}

/// An overlay's own keys and deletions onto `to` (the two are disjoint: a write un-deletes its key); the overlay is
/// closed.
fn overlayOnto(t: &Obj<StoreTarget>, to: &Object, pb: &Object) -> R<Object> {
    for key in pb.own_keys()? {
        if t.sc.get() == 2 { to.set(&key, pb.get(&key)?)?; } else { copyOwn(to, pb, &key)? }
    }
    if let Some(del) = t.del.get() {
        for key in items(&del) { to.delete(&key)?; }
        t.kc.set(t.kc.get() - del.size() as i32);
        t.del.set(None);
    }
    t.ovl.set(false);
    Ok(to.clone())
}

/// Adoption (a setter's returned replacement; reconcile and projection landings): the incoming object becomes the
/// backing by reference at the fold — no clones, no user-object mutation, ownership resets to shared. The nodes are
/// told now (`notify`, default `true`), diffed against the view they were LAST told (#3296): the draft's pending
/// backing when one preceded the adoption this batch, else the committed backing.
pub fn adoptPB(target: &Obj<StoreTarget>, incoming: &Object, notify: bool) -> R<()> {
    if !directCommit.get() { queueFold(target) }
    let base = if target.pb.with(|p| p.is_some()) {
        if target.ovl.get() { materializePB(target)?; }
        target.pb.get().unwrap()
    } else {
        target.v.get()
    };
    // #4146 for an adoption (#5005): before a user's adoption swaps a HELD container's staging, its keys get their
    // leaves, born from the two frames, so a change stages on its key as a trap write's would.
    if userWrite.get() && target.k.get().is_some_and(|k| hasC(&k, CONFIG_HELD)) && !base.is_array() {
        // `for (const key in { ...base, ...incoming })`
        let union = spreadObject(&base)?;
        for key in incoming.own_keys()? {
            if propertyIsEnumerable(incoming, &key)? { union.define_property(&key, Descriptor::data(incoming.get(&key)?))?; }
        }
        for key in union.keys()? { deferredReleasesSet().add(getNode(target, &key, -1)?) }
    }
    if directCommit.get() {
        target.pb.set(None);
        if let Some(k) = target.k.get() { k._value.set(incoming.to_value()) }
    } else {
        // Eager (INTERNALS §3): the backing swaps now — handlers read the adopted object before the flush — while the
        // container node, when there is one (`stageOn`), keeps the committed frame (`_value`) for readers a hold keeps
        // on it, and stages the adoption for the fold's path copy.
        target.pb.set(Some(incoming.clone()));
        stageOn(target, incoming)?;
    }
    target.v.set(incoming.clone());
    target.ch.set(!incoming.get(&TARGET_KEY())?.is_undefined());
    target.ovl.set(false);
    target.del.set(None);
    target.sc.set(0);
    target.a.set(false);
    target.wk.set(None); // adoption supersedes staged trap writes
    let owner = asTarget(&incoming.get(&OWNER_KEY())?);
    if owner.is_some_and(|o| sameFam(o._fam.get().as_ref(), target._fam.get().as_ref())) {
        incoming.set(&OWNER_KEY(), tval(target))?;
    } else {
        setLookup(incoming, target);
    }
    // TEST: `ingestedRaw.add(incoming)` for an object the store does not own.
    // S2: the landing reaches each live guess carrier as the truth it is judged against (a returned-rows derive never
    // passes `notifyWrites`).
    if let Some(h) = optHooks.get() { if target.o.get() { (h.judge)(target, incoming)? } }
    if notify && !base.same(incoming) { notifyFold(target, &base, incoming)? }
    Ok(())
}

// ---- the fold: owned raw's one mutation point, at the flush's commit

port::thread_local! {
    /// The fold queue: the targets with a batch open (`pb !== null` IS the membership — a target is queued exactly
    /// while it carries a staging; the drain skips one already folded), and beside each its PRE-BATCH committed
    /// backing (`foldOlds`), in two reusable arrays swapped with their spares at each drain (plan sec. 41.5, 43.2).
    /// A lookup by target indexes the list through a map built on first use per batch (`foldIndex`).
    static foldList: Slot<Array<Obj<StoreTarget>>> = Slot::new(Array::new());
    static foldOlds: Slot<Array<Object>> = Slot::new(Array::new());
    static foldSpare: Slot<Array<Obj<StoreTarget>>> = Slot::new(Array::new());
    static foldOldsSpare: Slot<Array<Object>> = Slot::new(Array::new());
    static foldIndex: Slot<Option<Map<Obj<StoreTarget>, u32>>> = const { Slot::new(None) };
}

/// Before the staging is set and before an adoption swaps the backing.
fn queueFold(target: &Obj<StoreTarget>) {
    if target.pb.with(|p| p.is_some()) { return }
    schedule();
    let list = foldList.get();
    if let Some(ix) = foldIndex.get() { ix.set(target.clone(), list.len() as u32) }
    list.push(target.clone());
    foldOlds.get().push(target.v.get());
}

/// The committed backing before this batch (valid while `pb !== null`).
fn preBatch(t: &Obj<StoreTarget>) -> Object {
    let ix = match foldIndex.get() {
        Some(ix) => ix,
        None => {
            let ix = Map::new();
            let list = foldList.get();
            for i in 0..list.len() { ix.set(list.get(i).unwrap(), i as u32) }
            foldIndex.set(Some(ix.clone()));
            ix
        }
    };
    match ix.get(t) { None => t.v.get(), Some(at) => foldOlds.get().get(at as usize).unwrap() }
}

/// The flush committed its pending nodes: fold every pending backing whose container node committed (its staging is
/// gone — `_value` is the backing now) into the committed home; one a later step holds (its node still staged) waits
/// for the flush that commits it. Then the deferred slot releases.
fn drainFolds() -> R<()> {
    if foldList.get().len() != 0 {
        let list = foldList.get();
        let olds = foldOlds.get();
        foldList.set(foldSpare.get());
        foldOlds.set(foldOldsSpare.get());
        foldSpare.set(list.clone());
        foldOldsSpare.set(olds.clone());
        foldIndex.set(None);
        let mut i = 0;
        while i < list.len() {
            let t = list.get(i).unwrap();
            i += 1;
            if t.pb.with(|p| p.is_none()) { continue } // folded already (a direct commit)
            let k = t.k.get();
            if k.is_some_and(|k| k._pendingValue.with(|p| p.is_some())) {
                // held: commits with its hold
                foldList.get().push(t.clone());
                foldOlds.get().push(olds.get(i - 1).unwrap());
            } else {
                foldTarget(&t, &olds.get(i - 1).unwrap())?;
            }
        }
        list.set_length(0);
        olds.set_length(0);
    }
    let releases = deferredReleasesSet();
    if releases.size() != 0 {
        for node in items(&releases) {
            if node._subs.with(|s| s.is_none()) && !slotKept(&node) {
                releases.delete(&node);
                releaseSlot(&node);
            }
        }
    }
    Ok(())
}
/// `GlobalQueue._slotFlight`: is a slot node's truth in flight? Its family's derive is — lanes (A17, #2864: a guess
/// mid-refetch stands in for the flight) and marks read it.
fn slotFlight(n: &N) -> bool { hostFamilyNode(n).is_some_and(|fw| hasS(&fw, STATUS_PENDING)) }

/// The commit hook installed with `installStoreHooks`.
fn storeCommit() -> R<()> {
    drainFolds()?;
    if let Some(h) = optHooks.get() { (h.sweep)()? }
    Ok(())
}

/// `GlobalQueue._storeNode = getNode` (the store half of `affects()`): `t` a target (`Value::with_eq(Obj<StoreTarget>)`)
/// and `key` a property key as Values.
fn storeNodeHook(t: &Value, key: &Value) -> R<N> {
    let t = asTarget(t).expect("GlobalQueue._storeNode: a store target");
    getNode(&t, &PropertyKey::from_value(key).expect("GlobalQueue._storeNode: a property key"), -1)
}

/// `GlobalQueue._storeWrappable = isWrappable`. (The hook's type cannot throw: a throwing prototype probe answers
/// "not wrappable".)
fn storeWrappableHook(v: &Value) -> bool { isWrappable(v).unwrap_or(false) }

port::thread_local! {
    /// A projection's creation run commits directly (a memo's first value is its `_value`, not a staging): the draft
    /// still writes a clone of the seed, nothing is staged on the nodes, and the setter's exit folds the touched
    /// containers at once. Only the synchronous first run.
    static directCommit: Cell<bool> = const { Cell::new(false) };
}
pub fn runDirect(r#fn: impl FnOnce() -> R<()>) -> R<()> {
    let was = directCommit.get();
    directCommit.set(true);
    let r = r#fn();
    directCommit.set(was);
    r
}

/// Fold one target's pending backing into its committed home.
fn foldTarget(t: &Obj<StoreTarget>, old: &Object) -> R<()> {
    let k = t.k.get();
    if let Some(pb) = t.pb.get() {
        if pb.same(&t.v.get()) {
            // An eager adoption nothing wrote after: the backing is already the adopted object (shared ownership —
            // never cloned).
        } else if t.ovl.get()
            && (!t.v.get().same(old)
                || (!overlayRebuilds(t, &pb)?
                    && !k.as_ref().and_then(|k| k._x.get()).and_then(|x| x._snapshotValue.get()).is_some_and(|s| valIs(&s, old))))
        {
            // Overlay flatten (#3044): the backing keeps its identity, so the `t.v === old` gate below skips path
            // copying and the adopted-notify. A backing privatized mid-batch is a fresh clone the parent already
            // points at.
            flattenOverlay(t, &pb)?;
        } else if !t.v.get().same(old) {
            // Privatized mid-batch (a child's path copy repointed us): the owned backing takes the written keys.
            privatizeCommitted(t)?;
            let v = t.v.get();
            let wk = t.wk.get();
            if wk.is_some() && !isWkAll(&wk) {
                let mut w = wk;
                while let Some(ws) = w {
                    for key in items(&ws.keys) {
                        if hasOwn(&pb, &key)? { copyOwn(&v, &pb, &key)? } else { v.delete(&key)?; }
                    }
                    w = ws.u.get();
                }
            } else {
                for key in pb.own_keys()? { if !keyIs(&key, &OWNER()) { copyOwn(&v, &pb, &key)? } }
                for key in old.own_keys()? {
                    if !keyIs(&key, &OWNER()) && !hasOwn(&pb, &key)? { v.delete(&key)?; }
                }
            }
        } else {
            // The clone (or adopted object) becomes the committed backing (path copy below).
            let nv = if t.ovl.get() { materializePB(t)? } else { pb.clone() };
            t.v.set(nv.clone());
            t.ch.set(!nv.get(&TARGET_KEY())?.is_undefined());
        }
        t.pb.set(None);
        t.wk.set(None); // the written-keys window closes with the commit
    }
    if let Some(k) = &k {
        // The node's committed value is the backing. A container nobody subscribes to was a transient staging home
        // (INTERNALS §5) — gone with the batch.
        if k._subs.with(|s| s.is_none()) { t.k.set(None) } else { k._value.set(t.v.get().to_value()) }
    }
    if !t.v.get().same(old) {
        if let Some(u) = t.u.get() {
            let slot = parentSlotKey(t, &old.to_value())?;
            if valIs(&u.v.get().get(&slot)?, old) {
                privatizeCommitted(&u)?;
                // TEST: devAssertNeverUserMutation(t.u.v)
                u.v.get().set(&slot, t.v.get().to_value())?;
            }
        }
    }
    Ok(())
}

// ---- write-time notification (setter exit)

port::thread_local! {
    /// A user setter wrote a key whose staging is a derivation another transaction holds (A34 (3), #3612): the hold
    /// re-derives over the write.
    static heldDerivationHit: Cell<bool> = const { Cell::new(false) };
    /// The open setter is a USER'S (`storeSetter(.., guard = true)`), not the derive's draft or landing.
    static userWrite: Cell<bool> = const { Cell::new(false) };
    /// A hold whose staging the outermost user setter read from its draft (#5046).
    static draftReadTx: Slot<Option<Tx>> = const { Slot::new(None) };
}
/// Is the open setter a user's? (reconcile.ts: a user's reconcile on an optimistic family writes the draft.)
pub fn userWriting() -> bool { userWrite.get() }

fn heldDerivation(t: &Obj<StoreTarget>, node: Option<&N>, key: &PropertyKey) -> R<bool> {
    if !hasFam(t) || !userWrite.get() { return Ok(false) }
    if let Some(node) = node {
        return Ok((node._config.get() & (CONFIG_HELD | CONFIG_MANUAL_WRITE)) == CONFIG_HELD && !isFlushTx(&txOf(node)));
    }
    let Some(k) = t.k.get() else { return Ok(false) };
    Ok(hasC(&k, CONFIG_HELD) && !isFlushTx(&txOf(&k)) && heldKeyChanged(t, key, true)?)
}

/// Setter exit: one node write per changed observed key (the leaves stage like signals — holds and lanes engage here
/// on later steps), presence and deep witnesses, and the container when membership changed.
fn notifyWrites(t: &Obj<StoreTarget>) -> R<()> {
    let Some(mut pb) = t.pb.get() else { return Ok(()) };
    // Optimistic channel: a user's writes on an optimistic family become guesses on the nodes (lanes); the draft is
    // discarded, the committed backing never touched.
    if let Some(h) = optHooks.get() {
        if t.o.get() {
            if userWrite.get() {
                // The draft is discarded first: the diff reads the target (its nodes are born from the committed
                // frame, not the draft).
                t.pb.set(None);
                t.wk.set(None);
                let set = (h.writes)(t, &pb)?;
                t.pb.set(set);
                return Ok(());
            }
            // The derive's draft: new rows under guessed rows are paired with them first (D-34, #4329); the frame then
            // reaches each live guess carrier as the truth it is judged against (S2).
            (h.pair)(t, &pb, false)?;
            (h.judge)(t, &pb)?;
        }
    }
    let old = t.v.get();
    // Devtools mutation hook: full-key diff (dev-only cost) so unobserved writes report too. Overlay backings
    // materialize first so the diff walks a real container.
    if cfg!(feature = "dev") && dev::hooks().onStoreNodeUpdate.with(|h| h.is_some()) {
        if t.ovl.get() { materializePB(t)?; }
        pb = t.pb.get().unwrap();
        let state = px(t).to_value();
        for key in pb.own_keys()? {
            if (pb.is_array() && keyStr(&key, "length")) || keyIs(&key, &OWNER()) { continue }
            let ov = old.get(&key)?;
            let nv = pb.get(&key)?;
            if !isEqual(&ov, &nv) { dev::onStoreNodeUpdate(&state, &key.to_value(), &nv, &ov)? }
        }
        for key in old.own_keys()? {
            if pb.has(&key)? || keyIs(&key, &OWNER()) { continue }
            dev::onStoreNodeUpdate(&state, &key.to_value(), &Value::undefined(), &old.get(&key)?)?;
        }
    }
    let nodes = t.n.get();
    // Written-keys bound: trap writes record their keys, so the notify visits O(written) nodes instead of every
    // subscription on the record. Falls back to the full node scan when the bound can't hold: no trap granularity (wk
    // null), an array length write (WK_ALL), accessors on the record (t.a), or a non-plain prototype. Overlay pbs
    // chain to the COMMITTED object (#3044). THIS setter's keys only (D-8, #3743).
    let wk0 = t.wk.get();
    let writtenKeys = if isWkAll(&wk0) || t.a.get() || !plainProto(&if t.ovl.get() { t.v.get() } else { pb.clone() })? { None } else { wk0 };
    // OBSERVE: attrHooks.storeWrite(t, old, pb, writtenKeys)
    if hasFam(t) && !heldDerivationHit.get() {
        if let Some(wk) = &writtenKeys {
            for key in items(&wk.keys) {
                if heldDerivation(t, nodes.as_ref().and_then(|n| n.get(&key)).as_ref(), &key)? {
                    heldDerivationHit.set(true);
                    break;
                }
            }
        }
    }
    if let Some(nodes) = &nodes {
        let keys = match &writtenKeys { Some(w) => items(&w.keys), None => dictKeys(nodes) };
        for key in keys {
            let Some(node) = nodes.get(&key) else { continue };
            let mut own = false;
            let accPath = node.acc.get() || {
                own = hasOwn(&pb, &key)?;
                own && lookupGetter(&pb, &key)?.is_some()
            };
            if accPath {
                // Accessor keys: the node is linked for shape-change notification, its value is never served (the
                // getter runs with the proxy receiver on read) — FORCE wakes the readers. A data descriptor falls
                // through so the cleared-acc hot read serves it (#3949).
                node.acc.set(isAccessorKey(&pb, &key)?);
                let od = old.get_own_property_descriptor(&key)?;
                let nd = pb.get_own_property_descriptor(&key)?;
                if nd.as_ref().map_or(true, accessorDesc) {
                    if fieldDiffers(od.as_ref().and_then(|d| d.get.as_ref()), nd.as_ref().and_then(|d| d.get.as_ref()))
                        || fieldDiffers(od.as_ref().and_then(|d| d.set.as_ref()), nd.as_ref().and_then(|d| d.set.as_ref()))
                        || fieldDiffers(od.as_ref().and_then(|d| d.value.as_ref()), nd.as_ref().and_then(|d| d.value.as_ref()))
                    {
                        setSignal(&node, forceArg())?;
                    }
                    continue;
                }
                let nd = nd.unwrap();
                let ndv = nd.value.clone().unwrap_or_default();
                if od.as_ref().is_some_and(accessorDesc) || !isEqual(&od.as_ref().and_then(|d| d.value.clone()).unwrap_or_default(), &ndv) {
                    setSignal(&node, thunk(ndv))?;
                }
                continue;
            }
            // A removed `__proto__` is told `undefined`, never the prototype (core R30, #4672); an own key pays
            // nothing. (An overlay's written keys are own on it or in `del`.)
            let nv = if own || !(deleted(t, &key) || keyStr(&key, "__proto__")) { pb.get(&key)? } else { Value::undefined() };
            // A key a live guess covers: its readers read the carrier, and the carrier's judgement of this landing
            // tells them (A17). The leaf records the value and says nothing (S2).
            if let Some(h) = optHooks.get() {
                if t.o.get() && (h.covers)(t, &key, false)? {
                    coveredSet(&node, nv);
                    continue;
                }
            }
            setSignal(&node, thunk(nv))?;
            if hasFam(t) {
                // The derive's write is a derivation; a user setter's is a proposal (A34 (3)'s discriminator).
                if !userWrite.get() {
                    node._config.set(node._config.get() & !CONFIG_MANUAL_WRITE);
                    holdWithDerive(t, &node, None);
                } else {
                    node._config.set(node._config.get() | CONFIG_MANUAL_WRITE);
                }
            }
        }
    }
    if let Some(has) = t.h.get() {
        let keys = match &writtenKeys { Some(w) => items(&w.keys), None => dictKeys(&has) };
        for key in keys {
            if let Some(node) = has.get(&key) {
                if let Some(h) = optHooks.get() {
                    if t.o.get() && (h.covers)(t, &key, true)? {
                        coveredSet(&node, Value::with_eq(pb.has(&key)? && !deleted(t, &key)));
                        continue;
                    }
                }
                setSignal(&node, WriteArg::Value(Value::with_eq(pb.has(&key)? && !deleted(t, &key))))?;
                if hasFam(t) && !userWrite.get() { holdWithDerive(t, &node, None) }
            }
        }
    }
    if deepUsed.get() && t.dk.with(|d| d.is_some()) {
        if t.del.with(|d| d.as_ref().is_some_and(|d| d.size() > 0)) {
            bumpDeep(t)?;
        } else {
            let keys = match &writtenKeys { Some(w) => items(&w.keys), None => pb.own_keys()? };
            for key in keys {
                if keyIs(&key, &OWNER()) { continue }
                let nv = pb.get(&key)?;
                let ov = old.get(&key)?;
                let changed = if isObj(&nv).is_some() { !targetsEqual(&ov, &nv)? } else { !isEqual(&ov, &nv) };
                if changed {
                    bumpDeep(t)?;
                    break;
                }
            }
        }
    }
    // The container: structural readers hear membership/arrangement changes only (R9) — the compare is the store's,
    // against the committed frame. A container carrying an arrangement guess is told whether or not anyone
    // subscribes: the write is a landing on the guess (`notifyContainer`).
    if let Some(k) = t.k.get() {
        if k._subs.with(|s| s.is_some()) || hasC(&k, CONFIG_OVERRIDE) {
            let changed = if t.ovl.get() {
                let mut c = t.del.with(|d| d.as_ref().is_some_and(|d| d.size() > 0));
                if !c {
                    for key in pb.own_keys()? {
                        if !hasOwn(&old, &key)? {
                            c = true;
                            break;
                        }
                    }
                }
                c
            } else if pb.is_array() && old.is_array() {
                arrayStructureChanged(&old, &pb)?
            } else {
                membershipChanged(&old, &pb)?
            };
            if changed { notifyContainer(&k, &pb)? }
        }
    }
    Ok(())
}

/// A covered leaf records the truth and says nothing (S2). A staging it was born with or held from an older landing
/// (`bornStaged`) is that older truth: the hold's commit lands this one, never the older one once the guess ends
/// (#4904).
fn coveredSet(node: &N, v: Value) {
    node._value.set(v.clone());
    if node._pendingValue.with(|p| p.is_some()) { node._pendingValue.set(Some(v)) }
}

port::thread_local! {
    /// `FORCE`: accessor-node wake sentinel — readers re-run and re-invoke the getter
    static FORCE_: Symbol = Symbol::new(None);
}
fn FORCE() -> Symbol { FORCE_.with(|s| s.clone()) }
/// `FORCE` as a node's value
fn forceValue() -> Value { Value::with_eq(FORCE()) }
/// `() => FORCE`
fn forceArg() -> WriteArg { thunk(forceValue()) }
/// `v === FORCE`
fn isForce(v: &Value) -> bool { v.is::<Symbol>() && v.get::<Symbol>().same(&FORCE()) }

/// Two raws that wrap to the same target are the same logical value.
pub fn targetsEqual(ov: &Value, nv: &Value) -> R<bool> {
    let (Some(o), Some(n)) = (isObj(ov), isObj(nv)) else { return Ok(false) };
    let Some(ot) = lookupTarget(&o, None)? else { return Ok(false) };
    Ok(lookupTarget(&n, None)?.is_some_and(|nt| nt.same(&ot)))
}

/// Positional identity IS content for arrays (R15).
pub fn arrayStructureChanged(old: &Object, neu: &Object) -> R<bool> {
    let (ol, nl) = (lengthOf(old)?, lengthOf(neu)?);
    if ol != nl { return Ok(true) }
    for i in 0..nl as u32 {
        let k = PropertyKey::index(i);
        let ov = old.get(&k)?;
        let nv = neu.get(&k)?;
        if !isEqual(&ov, &nv) && !targetsEqual(&ov, &nv)? { return Ok(true) }
    }
    Ok(false)
}

pub fn membershipChanged(old: &Object, neu: &Object) -> R<bool> {
    let nk = neu.own_keys()?;
    if old.own_keys()?.len() as i64 - isOwned(old)? as i64 != nk.len() as i64 - isOwned(neu)? as i64 { return Ok(true) }
    for key in nk { if !keyIs(&key, &OWNER()) && !old.has(&key)? { return Ok(true) } }
    Ok(false)
}

/// An adoption's leaf write. A derive's pass that is a lane's work (a display-ahead pass, F-6) writes the lane's
/// derivation (D-25), as its draft writes do (#4631).
fn leafSet(node: &N, v: WriteArg) -> R<()> {
    // A key a live guess covers: the leaf records the value and says nothing (S2).
    let t = hostOf(node).expect("a slot node's target");
    if let Some(h) = optHooks.get() {
        if t.o.get() {
            let key = keyOf(node);
            let presence = t.h.get().and_then(|m| m.get(&key)).is_some_and(|n| n.same(node));
            if (h.covers)(&t, &key, presence)? {
                let val = match v { WriteArg::Value(x) => x, WriteArg::Update(f) => f(node._value.get())? };
                coveredSet(node, val);
                return Ok(());
            }
        }
    }
    setSignal(node, v)?;
    if passLane.with(|s| s.with(|l| l.is_some())) && !userWrite.get() && hasFam(&t) { holdWithDerive(&t, node, None) }
    Ok(())
}

/// One leaf's notification for an adoption diff (descriptor-aware). `probe` default `true`.
pub fn notifyKeyDiff(node: &N, key: &PropertyKey, old: &Object, neu: &Object, probe: bool) -> R<()> {
    if node.acc.get() || (probe && hasOwn(neu, key)? && lookupGetter(neu, key)?.is_some()) {
        node.acc.set(isAccessorKey(neu, key)?);
        let od = old.get_own_property_descriptor(key)?;
        let nd = neu.get_own_property_descriptor(key)?;
        // Data descriptors fall through, as in notifyWrites (#3949).
        if nd.as_ref().map_or(true, accessorDesc) {
            if fieldDiffers(od.as_ref().and_then(|d| d.get.as_ref()), nd.as_ref().and_then(|d| d.get.as_ref()))
                || fieldDiffers(od.as_ref().and_then(|d| d.set.as_ref()), nd.as_ref().and_then(|d| d.set.as_ref()))
                || fieldDiffers(od.as_ref().and_then(|d| d.value.as_ref()), nd.as_ref().and_then(|d| d.value.as_ref()))
            {
                leafSet(node, forceArg())?;
            }
            return Ok(());
        }
        let ov = od.as_ref().and_then(|d| d.value.clone()).unwrap_or_default();
        let nv = nd.as_ref().and_then(|d| d.value.clone()).unwrap_or_default();
        if od.as_ref().is_some_and(accessorDesc) || (!isEqual(&ov, &nv) && !targetsEqual(&ov, &nv)?) { leafSet(node, valueArg(nv))? }
    } else {
        let ov = old.get(key)?;
        let nv = neu.get(key)?;
        // A live chained `old` (a store proxy, §7b) already reads the inner store's next frame, not what the node was
        // last told: written, the node's own equality judging it (#4361).
        if !old.get(&TARGET_KEY())?.is_undefined() || (!isEqual(&ov, &nv) && !targetsEqual(&ov, &nv)?) { leafSet(node, valueArg(nv))? }
    }
    Ok(())
}

pub fn hasAccessorFlag(node: &N) -> bool { node.acc.get() }

/// One leaf's notification when the caller already has both values.
pub fn notifyKeyValue(node: &N, key: &PropertyKey, ov: &Value, nv: &Value, old: &Object, neu: &Object) -> R<()> {
    if node.acc.get() { return notifyKeyDiff(node, key, old, neu, false) }
    if !isEqual(ov, nv) && !targetsEqual(ov, nv)? { leafSet(node, valueArg(nv.clone()))? }
    Ok(())
}

/// The structural half of an adoption's notifications (reconcile does the leaves itself): presence by `in`, DIFFED
/// `old` → `neu` like the leaves (#3743), the container by membership — told when it has structural subscribers OR
/// carries an arrangement guess (S4). A live chained `old` is written unconditionally (#4361).
pub fn notifyFoldTail(t: &Obj<StoreTarget>, old: &Object, neu: &Object) -> R<()> {
    let has = t.h.get();
    let live = !old.get(&TARGET_KEY())?.is_undefined();
    if let Some(has) = &has {
        for key in dictKeys(has) {
            if live || old.has(&key)? != neu.has(&key)? {
                if let Some(n) = has.get(&key) { leafSet(&n, WriteArg::Value(Value::with_eq(neu.has(&key)?)))? }
            }
        }
    }
    if let Some(k) = t.k.get() {
        if k._subs.with(|s| s.is_some()) || hasC(&k, CONFIG_OVERRIDE) {
            let changed = live
                || (if neu.is_array() && old.is_array() { arrayStructureChanged(old, neu)? } else { membershipChanged(old, neu)? });
            if changed { notifyContainer(&k, neu)? }
        }
    }
    Ok(())
}

/// An adoption's notifications: every node of the target, diffed `old` → `neu` (value nodes by key, presence by
/// `in`, the container by membership, the deep witness by identity).
pub fn notifyFold(t: &Obj<StoreTarget>, old: &Object, neu: &Object) -> R<()> {
    if deepUsed.get() && t.dk.with(|d| d.is_some()) && !old.same(neu) { bumpDeep(t)? }
    if let Some(nodes) = t.n.get() {
        for key in dictKeys(&nodes) {
            if let Some(n) = nodes.get(&key) { notifyKeyDiff(&n, &key, old, neu, true)? }
        }
    }
    notifyFoldTail(t, old, neu)
}

// ---- visibility

/// `writeScopes`' members (`Set<any>`: a family or a root target), as two sets (port's `Set` keys a `Value` holding an
/// `Obj` by its own box natively, not by the `Obj`)
#[derive(Clone)]
struct ScopeSet { fams: Set<Obj<StoreFamily>>, roots: Set<Obj<StoreTarget>> }
/// a write scope: a family, else a root target
enum ScopeKey { Fam(Obj<StoreFamily>), Root(Obj<StoreTarget>) }
impl ScopeSet {
    fn new() -> ScopeSet { ScopeSet { fams: Set::new(), roots: Set::new() } }
    fn has(&self, k: &ScopeKey) -> bool { match k { ScopeKey::Fam(f) => self.fams.has(f), ScopeKey::Root(t) => self.roots.has(t) } }
    fn add(&self, k: ScopeKey) { match k { ScopeKey::Fam(f) => self.fams.add(f), ScopeKey::Root(t) => self.roots.add(t) } }
}
#[cfg(not(limonite))]
impl port::Trace for ScopeSet {
    fn trace(&self, t: &mut gcmodule::Tracer) { self.fams.trace(t); self.roots.trace(t) }
    fn is_type_tracked() -> bool { true }
}

port::thread_local! {
    static writing: Cell<u32> = const { Cell::new(0) };
    /// Roots of the stores with an open setter: reads of THEIR drafts are the writer's (no tracking, pending backing
    /// served); every other store reads normally — a derive's external reads are its dependencies (#3037).
    static writeScopes: Slot<Option<ScopeSet>> = const { Slot::new(None) };
    static pendingNotify: Set<Obj<StoreTarget>> = Set::new();
}
fn pendingNotifySet() -> Set<Obj<StoreTarget>> { pendingNotify.with(|s| s.clone()) }

fn scopeKey(target: &Obj<StoreTarget>) -> ScopeKey {
    if let Some(f) = target._fam.get() { return ScopeKey::Fam(f) }
    ScopeKey::Root(storeRoot(target))
}
fn inDraft(target: &Obj<StoreTarget>) -> bool { writeScopes.with(|s| s.with(|w| w.as_ref().is_some_and(|w| w.has(&scopeKey(target))))) }

/// Shallow store: values served verbatim (a nested store proxy still wraps into the family so writes stay isolated).
fn serveShallow(target: &Obj<StoreTarget>, key: &PropertyKey, v: Value) -> R<Value> {
    if let Some(o) = isObj(&v) {
        if !o.get(&TARGET_KEY())?.is_undefined() { return draftServe(target, wrap(&o, Some(target), Some(key), None)?.to_value()) }
    }
    Ok(v)
}
/// A child proxy served to a draft joins the draft's scope.
fn draftServe(target: &Obj<StoreTarget>, proxy: Value) -> R<Value> {
    if let Some(ws) = writeScopes.get() {
        if inDraft(target) {
            if let Some(ct) = targetOfValue(&proxy)? { ws.add(scopeKey(&ct)) }
        }
    }
    Ok(proxy)
}

/// The committed backing: the container node's committed value while a batch is staged on it (an adoption swaps
/// `t.v` eagerly — INTERNALS §3 — and the node keeps the frame committed readers under a hold still see), `t.v`
/// otherwise.
pub fn committed(t: &Obj<StoreTarget>) -> Object {
    if let Some(k) = t.k.get() { return if k._pendingValue.with(|p| p.is_some()) { backingOf(&k._value.get()) } else { t.v.get() } }
    // A node-less staging (`stageOn`): the fold queue remembers the frame.
    if t.pb.with(|p| p.is_some()) { preBatch(t) } else { t.v.get() }
}

/// The pass that sees this flush's staging (signal parity — `read()`'s staged arm): the computation running
/// (`context`, never the owner), unless it is a frame reader (children-forbidden, A32). `None` = the committed frame.
fn stagingReader() -> Option<N> {
    let mut c = context.get()?;
    if c._root.get() { c = c._parentComputed.get()? }
    if hasC(&c, CONFIG_CHILDREN_FORBIDDEN) { None } else { Some(c) }
}

/// The backing a read of `target` is served from (RUL-1, signal parity) — the truth (committed, or the staging a pass
/// may see). An optimistic family's lane values are NOT composed here: a guessed key always has its node, and the
/// node is what serves its value (`nodeValue`); presence and enumeration compose per key / per walk.
fn readSource(target: &Obj<StoreTarget>, key: Option<&PropertyKey>, shape: bool) -> R<Object> {
    // An optimistic setter's read before its first write sees what the writer sees (#3665), never a staging awaiting
    // its fold: the draft is born on the read (and notified at the setter's exit like any).
    if optHooks.with(|s| s.with(|h| h.is_some())) && userWrite.get() && target.o.get() && !pendingNotifySet().has(target) && inDraft(target) {
        let draft = ensurePB(target)?;
        pendingNotifySet().add(target.clone());
        return Ok(draft);
    }
    let Some(pb) = target.pb.get() else { return Ok(target.v.get()) };
    if inDraft(target) || writeOverride.get() {
        // The derive reads its own store through its draft: a key (or the container) a transaction holds is the
        // future, and the pass that reads it derives from the future (core R31 / #3733). A user's setter reading its
        // draft is no pass: it notes the hold, and its writes join it at the setter's exit (#5046).
        if userWrite.get() != writeOverride.get() {
            let leaf = key.and_then(|k| target.n.get().and_then(|n| n.get(k)));
            let k = leaf.clone().or_else(|| target.k.get());
            if let Some(k) = k {
                if (k._config.get() & (CONFIG_HELD | CONFIG_OVERRIDE)) == CONFIG_HELD
                    && (leaf.is_some() || key.is_none() || heldKeyChanged(target, key.unwrap(), true)?)
                {
                    if userWrite.get() { draftReadTx.set(Some(txOf(&k))) } else { joinPassTx(&txOf(&k), false) }
                }
            }
        }
        return Ok(pb);
    }
    let k = target.k.get();
    // A key whose leaf carries a lane's value (a guess, S4): the leaf serves it — the container's frame is not
    // consulted. Unless the container carries the same lane's value (#4821). (A leaf whose lane is gone matches no
    // container: `|| 0`.)
    if let Some(key) = key {
        if let Some(leaf) = target.n.get().and_then(|n| n.get(key)) {
            if hasC(&leaf, CONFIG_OVERRIDE) {
                let lt = leaf._x.get().and_then(|x| x._transaction.get());
                let kt = k.as_ref().and_then(|k| k._x.get()).and_then(|x| x._transaction.get());
                if !matches!((&kt, &lt), (Some(a), Some(b)) if a.same(b)) { return Ok(committed(target)) }
            }
        }
    }
    let held = k.as_ref().is_some_and(|k| hasC(k, CONFIG_HELD));
    // A held container: the hold's unit is the key (#3706). A key the HELD staging left unchanged reads the ambient
    // view (#3688, #3612); a key it changed reads the frame core serves this reader.
    if held { if let Some(key) = key { if !heldKeyChanged(target, key, shape)? { return Ok(pb) } } }
    let Some(c) = stagingReader() else {
        if getObserver().is_some() { return Ok(pb) } // a frame reader's leaf decides the value
        // A projection's writes are its truth as soon as made: a context-free reader sees them before the flush —
        // unless a hold keeps them staged.
        if familyAhead(target) { return Ok(pb) }
        // A verdict window with no reader judges the container like any node — for a key the batch changed; an
        // unchanged key is committed and final (A22).
        if verdict.with(|s| s.with(|v| v.is_none())) || (!held && key.is_some() && !keyChanged(target, key.unwrap(), shape)?) {
            return Ok(if held { backingOf(&k.unwrap()._value.get()) } else { target.v.get() });
        }
        return Ok(match k { None => committed(target), Some(k) => backingOf(&readNode(&k)?) });
    };
    // A pass reading a key the batch left unchanged: the same value in both frames — committed, holding no one.
    // Otherwise the container's frame by core's rules — `read()` of the node WITHOUT a link.
    if !held {
        // A plain pass this flush already served a staging as the screen (REACTIVE_STAGED_READ) reads an unheld
        // staging directly.
        if hasF(&c, REACTIVE_STAGED_READ) && !hasC(&c, CONFIG_VERDICT | CONFIG_CHILDREN_FORBIDDEN) { return Ok(pb) }
        if let Some(key) = key { if !keyChanged(target, key, shape)? { return Ok(committed(target)) } }
        // A node-less staging (`stageOn`): what `read()` of its node would do for this pass.
        if k.is_none() {
            if hasC(&c, CONFIG_VERDICT) && stagedScreen(&c, None)? { return Ok(committed(target)) }
            stagedRead(&c, None)?;
            return Ok(pb);
        }
    }
    let k = k.unwrap();
    Ok(backingOf(&untrack(|| readNode(&k), None)?))
}

/// Did the HELD staging (the container node's, not a mainline layer above it) change `key`? (`shape` default `true`.)
fn heldKeyChanged(target: &Obj<StoreTarget>, key: &PropertyKey, shape: bool) -> R<bool> {
    let k = target.k.get().expect("heldKeyChanged: a container node");
    let v = backingOf(&k._value.get());
    let pb = backingOf(&k._pendingValue.get().expect("heldKeyChanged: a staging"));
    Ok(changedBetween(target, &v, &pb, key, shape)? && !adoptChild(target, key)?)
}

port::thread_local! {
    /// The values of a held frame, built once per frame (the objects among them: only an object is ever looked up).
    static frameRaws: WeakMap<Object, Set<Object>> = WeakMap::new();
}
fn rawsOf(frame: &Object) -> R<Set<Object>> {
    if let Some(raws) = frameRaws.with(|m| m.get(frame)) { return Ok(raws) }
    let raws = Set::new();
    for key in frame.keys()? { if let Some(o) = Object::from_value(&frame.get(&key)?) { raws.add(o) } }
    frameRaws.with(|m| m.set(frame.clone(), raws.clone()));
    Ok(raws)
}

/// The same row at a slot, as the adoption pairs rows (reconcile.ts): two objects whose keys agree — positionally for
/// an unkeyed family (`keyFn` `None`).
pub fn sameRow(pv: &Value, nv: &Value, keyFn: Option<&KeyFn>) -> R<bool> {
    if isObj(pv).is_none() || isObj(nv).is_none() { return Ok(false) }
    match keyFn { None => Ok(true), Some(f) => Ok(sameKey(&f(pv)?, &f(nv)?)) }
}

/// A key of a held adoption whose old and new values are the same row that nothing had proxied when the adoption ran:
/// paired now, as `descend` would have (#3712) — one target, the old raw its committed frame, the new raw its staging,
/// held by the same transaction.
fn adoptChild(target: &Obj<StoreTarget>, key: &PropertyKey) -> R<bool> {
    let k = target.k.get().expect("adoptChild: a container node");
    let old = backingOf(&k._value.get());
    let ov = old.get(key)?;
    let pending = backingOf(&k._pendingValue.get().expect("adoptChild: a staging"));
    let nv = pending.get(key)?;
    // `Array.isArray(old) ? target._fam?.key : null`: `None` is `undefined`
    let keyFn: Option<Option<KeyFn>> = if old.is_array() { target._fam.get().and_then(|f| f.key.get()) } else { Some(None) };
    if target.s.get() { return Ok(false) }
    let Some(keyFn) = keyFn else { return Ok(false) };
    if !sameRow(&ov, &nv, keyFn.as_ref())? || !isWrappable(&ov)? || !isWrappable(&nv)? { return Ok(false) }
    let (ovo, nvo) = (isObj(&ov).unwrap(), isObj(&nv).unwrap());
    let fam = target._fam.get();
    if ovo.is_array() != nvo.is_array()
        || lookupTarget(&ovo, fam.as_ref())?.is_some()
        || lookupTarget(&nvo, fam.as_ref())?.is_some()
        // A raw in both frames (the same objects swapped or reordered) is its own row: pairing it with another would
        // alias the two after the commit.
        || rawsOf(&old)?.has(&nvo)
        || rawsOf(&pending)?.has(&ovo)
    {
        return Ok(false);
    }
    // A raw-marked value wraps to itself, a proxy to its own target: neither is a fresh target around `ov`.
    let ct = asTarget(&wrap(&ovo, Some(target), Some(key), None)?.get(&TARGET_KEY())?);
    let Some(ct) = ct.filter(|ct| ct.v.get().same(&ovo)) else { return Ok(false) };
    adoptPB(&ct, &nvo, false)?;
    holdNode(&getContainerNode(&ct)?, &txOf(&k));
    Ok(true)
}

/// A family target's unheld staging, read with no pass (a handler).
fn familyAhead(target: &Obj<StoreTarget>) -> bool {
    hasFam(target) && context.with(|s| s.with(|c| c.is_none())) && !target.k.get().is_some_and(|k| hasC(&k, CONFIG_HELD))
}

/// Did this batch change `key` — value (slot equality), presence, and (for a `shape` reader, default `true`)
/// enumerability or accessor-ness? A swapped or non-plain prototype, or a chained backing, changes every key (#3706).
fn keyChanged(target: &Obj<StoreTarget>, key: &PropertyKey, shape: bool) -> R<bool> {
    changedBetween(target, &committed(target), &target.pb.get().expect("keyChanged: a staging"), key, shape)
}

fn changedBetween(target: &Obj<StoreTarget>, v: &Object, pb: &Object, key: &PropertyKey, shape: bool) -> R<bool> {
    if target.ch.get() || !pb.get(&TARGET_KEY())?.is_undefined() || !sameProto(&protoOf(pb)?, &protoOf(v)?) || !plainProto(v)? {
        return Ok(true);
    }
    if deleted(target, key) { return v.has(key) }
    let inNew = hasOwn(pb, key)? || (target.ovl.get() && hasOwn(&target.v.get(), key)?);
    if inNew != hasOwn(v, key)? { return Ok(true) }
    if !inNew { return Ok(false) }
    if (shape || target.a.get())
        && (isOwnAccessor(v, key)? || isOwnAccessor(pb, key)? || propertyIsEnumerable(v, key)? != propertyIsEnumerable(pb, key)?)
    {
        return Ok(true);
    }
    let nv = pb.get(key)?;
    let ov = v.get(key)?;
    Ok(!isEqual(&ov, &nv) && !sameLogicalSlot(target, &ov, &nv)?)
}

/// Value of a key with a leaf: core's — `read()` links a tracked reader and, tracked or not, applies the hold and A28
/// rules a signal's read does. A projection's unheld staging is ahead for a handler (`familyAhead`), and is the only
/// value while its derive has never committed (A25; #4355).
fn nodeValue(node: &N, backing: &Value, target: &Obj<StoreTarget>) -> R<Value> {
    let v;
    let fam = target._fam.get();
    if node._pendingValue.with(|p| p.is_some())
        && !hasC(node, CONFIG_HELD)
        && fam.is_some()
        && (context.with(|s| s.with(|c| c.is_none())) || fam.as_ref().unwrap().node.get().is_some_and(|n| hasS(&n, STATUS_UNINITIALIZED)))
    {
        // A pass over a derive that has never committed: the staging is its first answer, not a change — linked and
        // served with no verdict (A19 exc. 1, F-9).
        if cfg!(feature = "dev") { devRead(node)? } // read()'s dev diagnostics, which this read skips
        if let Some(c) = context.get() { if tracking.get() { link(node, &c); } }
        v = node._pendingValue.get().unwrap();
    } else {
        v = readNode(node)?;
    }
    Ok(if isForce(&v) { backing.clone() } else { v })
}

/// Serve a present data key: link the leaf for a tracked reader (creating it on first read), wrap a wrappable child
/// through the per-node wrap cache. `accKnown` default -1.
fn serveDataKey(target: &Obj<StoreTarget>, key: &PropertyKey, backingValue: Value, src: &Object, node: Option<N>, accKnown: i8) -> R<Value> {
    // Read-through (§7b): the inner store's node is the truth; the outer's is a subscription point only.
    let chained = target.ch.get() && src.same(&target.v.get());
    let mut v = backingValue.clone();
    let mut node = node;
    // A write-override read (a derive's draft) serves the backing: the derive composes on the truth.
    if !inDraft(target) && !writeOverride.get() {
        if node.is_none() && getObserver().is_some() { node = Some(getNode(target, key, accKnown)?) }
        if let Some(n) = &node {
            let nv = nodeValue(n, &backingValue, target)?;
            if chained {
                // The link's committed value follows the inner store's (what a lane over it covers, S4).
                n._value.set(backingValue.clone());
            } else {
                v = nv;
            }
        }
    }
    // (The TypeScript inlines `serveKeyValue` here for speed, #4729; the same statements.)
    serveKeyValue(target, key, v, chained, node.as_ref())
}
/// The value of `key` as the reader gets it (the tail of `serveDataKey`, for the optimistic hook's carrier read):
/// shallow-served, a chained raw resolved to the inner store's (#3767, #3859), a wrappable wrapped (cached on the
/// key's node by value identity).
pub fn serveKeyValue(target: &Obj<StoreTarget>, key: &PropertyKey, v: Value, chained: bool, node: Option<&N>) -> R<Value> {
    let mut v = v;
    // A derive's draft wrapper answers `$TARGET` without being a proxy: the inner store's alias (#3767), resolved like
    // a raw (#3859).
    if target.ch.get() && !chained {
        if let Some(o) = isObj(&v) {
            let vt = asTarget(&o.get(&TARGET_KEY())?);
            if !vt.is_some_and(|t| pxIs(&t, &o)) { v = resolveChainedRaw(target, key, &o)? }
        }
    }
    if target.s.get() { return serveShallow(target, key, v) }
    if let Some(node) = node {
        if node.pxv.with(|p| p.as_ref().is_some_and(|p| isEqual(p, &v))) && !v.is_undefined() {
            return draftServe(target, node.px.get().unwrap_or_default());
        }
        if !isWrappable(&v)? { return Ok(v) }
        let p = wrapV(&v, target, key)?;
        node.px.set(Some(p.clone()));
        node.pxv.set(Some(v));
        return draftServe(target, p);
    }
    if !isWrappable(&v)? { return Ok(v) }
    let p = wrapV(&v, target, key)?;
    draftServe(target, p)
}

/// Is `c` among `n`'s subscribers (any pass's link — a kept tail included)? `n`'s subs, not `c`'s deps: the
/// derive's are its few flight observers.
pub fn linkedTo(c: &N, n: &N) -> bool {
    let mut s = n._subs.get();
    while let Some(l) = s {
        if l._sub.same(c) { return true }
        s = l._nextSub.get();
    }
    false
}

/// Does `n` read `c`, through any chain of computations? Only a chain of nodes above `c` can reach it, so the walk
/// stops at `c`'s height (a signal has no height and ends it too).
fn feeds(n: &N, c: &N) -> bool {
    let mut l = n._deps.get();
    while let Some(link) = l {
        let d = &link._dep;
        if d.same(c) || (d.is_computed() && d._height.get() > c._height.get() && feeds(d, c)) { return true }
        l = link._nextDep.get();
    }
    false
}

/// The projection's obligation (plan sec. 31.7 Q-B): before any value is served through a family target, the derive
/// — the firewall — is brought up to date WITHOUT the reader subscribing to it. Core's `read()` of the firewall with
/// no link does all of it. The derive's own draft ops are exempt (the write override): the derive is the author.
fn pullFamily(target: &Obj<StoreTarget>) -> R<()> {
    let fam = target._fam.get().expect("pullFamily: a family target");
    let Some(fw) = fam.node.get() else { return Ok(()) };
    if writeOverride.get() || inDraft(target) { return Ok(()) }
    // A reader the derive itself reads through (its row handed back into its own source, #4970 / #4972) is the
    // derive's input, not its reader: pulling or linking the derive from it would be a cycle.
    let c = context.get();
    if let Some(c) = &c { if c._subs.with(|s| s.is_some()) && feeds(&fw, c) { return Ok(()) } }
    // A settled derive: the pull alone, no link (the barrier). A derive with a flight up (or errored): the reader
    // observes the flight exactly as a reader of a memo would. A staged error (D-41) throws at the pull.
    if hasS(&fw, STATUS_PENDING | STATUS_ERROR) || hasC(&fw, CONFIG_STAGED_ERROR) {
        // An optimistic family carrying guesses that stand in for the flight (A17): the guesses are the display
        // (`stands`, #4336, #4536).
        if verdict.with(|s| s.with(|v| v.is_none())) && hasS(&fw, STATUS_PENDING) {
            if let Some(h) = optHooks.get() { if (h.stands)(target)? { return Ok(()) } }
        }
        // A render effect outside the flight's own flush is the frame, not a derivation: it keeps what it shows and
        // learns of the landing from the leaves the landing changes. One that already observes the flight keeps
        // observing it.
        if let Some(c) = &c {
            if c._type.get() == EFFECT_RENDER
                && hasS(&fw, STATUS_PENDING)
                && hasC(&fw, CONFIG_HELD)
                && !isFlushTx(&txOf(&fw))
                && !linkedTo(c, &fw)
            {
                return Ok(());
            }
        }
        // A pass the pull throws a staged error (D-41) is linked to the derive, untracked too (#4527, #4519). Only a
        // computation has deps to link: a bare owner (#4805) reads as untracked.
        if let Some(c) = &c { if c.is_computed() && hasC(&fw, CONFIG_STAGED_ERROR) { link(&fw, c); } }
        // D-30: a derive that is a verdict reader only through what it reads and waits on a flight it read as a
        // lane's work: its reader reads that flight as the memo's reader would (S-46).
        if observeFlightHook.with(|s| s.with(|h| h.is_some())) && hasC(&fw, CONFIG_VERDICT) && !hasF(&fw, EFFECT_RENDER << 21) && tracking.get() {
            let mut l = fw._deps.get();
            while let Some(link) = l {
                if hasS(&link._dep, STATUS_PENDING) { readNode(&link._dep)?; }
                l = link._nextDep.get();
            }
        }
        readNode(&fw)?;
    } else {
        // #4782: the pull a tracked read makes — the derive brought up to date now and the reader lifted above it.
        let mut r = context.get();
        if let Some(rr) = &r { if rr._root.get() { r = rr._parentComputed.get() } }
        if let Some(r) = &r { pullComputed(&fw, r)? }
        untrack(|| readNode(&fw), None)?;
        // #4491: a derive that is a verdict reader only through what it reads is served the committed value of a
        // flight it reads and settles over it: a tracked reader of the leaves reads that flight as the memo's reader
        // would, and the read marks the derive's next pass (`fam.w`, projection.ts). (REACTIVE_WINDOW, spelled from
        // EFFECT_RENDER.)
        if observeFlightHook.with(|s| s.with(|h| h.is_some())) && hasC(&fw, CONFIG_VERDICT) && !hasF(&fw, EFFECT_RENDER << 21) && tracking.get() {
            fam.w.set(0);
            let mut l = fw._deps.get();
            while let Some(link) = l {
                if hasS(&link._dep, STATUS_PENDING) {
                    fam.w.set(1);
                    readNode(&link._dep)?;
                }
                l = link._nextDep.get();
            }
        }
    }
    Ok(())
}

/// A projection's writes are its derive's: a staging made while the derive is held belongs to the derive's
/// transaction and reveals with it (A19 exc. 2). Callers pass only the derive's own writes, never a user setter's.
/// `lane`: the lane the staging is work of (`None`: left out, the pass's `passLane`; a leaf born from a lane
/// container's staging passes the container's, #4451).
fn holdWithDerive(target: &Obj<StoreTarget>, node: &N, lane: Option<&Tx>) {
    let lane = match lane { Some(l) => Some(l.clone()), None => passLane.get() };
    let fw = target._fam.get().and_then(|f| f.node.get());
    // A pass that is a lane's work (a display-ahead read, F-6): its write is the lane's derivation (D-25); the lane's
    // end commits it.
    if laneStageHook.with(|s| s.with(|h| h.is_some())) {
        if let Some(lane) = &lane {
            if node._pendingValue.with(|p| p.is_some()) && !hasC(node, CONFIG_OVERRIDE) {
                list(node, lane);
                node._config.set(node._config.get() | CONFIG_OVERRIDE);
                return;
            }
        }
    }
    if let Some(fw) = fw {
        // A node carrying a guess is the lane's: its staging is the truth beneath the guess, never re-homed by the
        // store.
        if hasC(&fw, CONFIG_HELD) && node._pendingValue.with(|p| p.is_some()) && !hasC(node, CONFIG_HELD | CONFIG_OVERRIDE) {
            holdNode(node, &txOf(&fw));
            node._x.get().unwrap()._reask.set(fw._x.get().is_some_and(|x| x._reask.get()));
        }
    }
}

/// A chained backing's child (§7b): a raw the inner family owns, or holds at this key, is served as the inner store's
/// wrapper — never a fresh raw-keyed one — so the chained targets are the same objects across settled and pending
/// views.
pub fn resolveChainedRaw(target: &Obj<StoreTarget>, key: &PropertyKey, v: &Object) -> R<Value> {
    let innerT = asTarget(&target.v.get().get(&TARGET_KEY())?).expect("resolveChainedRaw: a chained backing");
    if innerT.ch.get() {
        let iv = resolveChainedRaw(&innerT, key, v)?;
        return Ok(if valIs(&iv, v) { v.to_value() } else { wrapV(&iv, &innerT, key)? });
    }
    if let Some(owned) = lookupTarget(v, innerT._fam.get().as_ref())? { return Ok(px(&owned).to_value()) }
    let held = valIs(&innerT.v.get().get(key)?, v) || match innerT.pb.get() { Some(pb) => valIs(&pb.get(key)?, v), None => false };
    if held && isWrappable(&v.to_value())? { return Ok(wrap(v, Some(&innerT), Some(key), None)?.to_value()) }
    Ok(v.to_value())
}

/// The backing a structural read serves: a tracked reader subscribes to the container and reads the frame core
/// serves it; anyone else reads by `readSource`.
fn enumerationSource(target: &Obj<StoreTarget>) -> R<Object> {
    if !inDraft(target) && !writeOverride.get() && getObserver().is_some() {
        let base = backingOf(&readNode(&getContainerNode(target)?)?);
        if let Some(h) = optHooks.get() {
            if target.o.get() { if let Some(frame) = (h.frame)(target)? { return Ok(frame) } }
        }
        return Ok(base);
    }
    let src = readSource(target, None, false)?;
    if optRead(target) { (optHooks.get().unwrap().view)(target, &src, false) } else { Ok(src) }
}

/// A read on an optimistic family that composes the lanes' values: not the draft's (it composed already), not a
/// derive's write-override read (the derive composes on the truth).
fn optRead(target: &Obj<StoreTarget>) -> bool {
    optHooks.with(|s| s.with(|h| h.is_some())) && target.o.get() && !inDraft(target) && !writeOverride.get()
}

port::thread_local! {
    /// Pollution keys are never served from the prototype (core R30).
    static UNSAFE_KEYS: Set<PropertyKey> = {
        let s = Set::new();
        for k in ["__proto__", "prototype", "constructor"] { s.add(PropertyKey::str(k)) }
        s
    };
}

// ---- traps

/// A trap write: the target is told at the setter's exit, the key recorded in this setter's `wk`. A setter's first
/// write to a target still staged by an earlier setter of the batch opens a set of its own (the notify visits it,
/// D-8) and chains the earlier one behind for the fold's union.
fn touch(target: &Obj<StoreTarget>, key: &PropertyKey) {
    let mut wk = target.wk.get();
    let pending = pendingNotifySet();
    if !pending.has(target) {
        pending.add(target.clone());
        if wk.is_some() && !isWkAll(&wk) {
            let w = Obj::new(WrittenKeys::default());
            w.u.set(target.wk.get());
            target.wk.set(Some(w.clone()));
            wk = Some(w);
        }
    }
    if !isWkAll(&wk) {
        let w = match target.wk.get() { Some(w) => w, None => { let w = Obj::new(WrittenKeys::default()); target.wk.set(Some(w.clone())); w } };
        w.keys.add(key.clone());
    }
}

port::thread_local! {
    /// Dev: targets (and their keys) already warned about for a write outside the setter — #4179's
    /// once-per-target+key memory.
    static warnedOutsideWrites: Slot<Option<WeakMap<Obj<StoreTarget>, Set<PropertyKey>>>> = const { Slot::new(None) };
    /// Dev: set while the runtime itself writes through a proxy it knows the trap ignores (`registerGraph`'s `_owner`
    /// stamp).
    static internalOutsideWrite: Cell<bool> = const { Cell::new(false) };
}

/// `String(key)`
fn keyString(key: &PropertyKey) -> String {
    match key.as_str() { Some(s) => s, None => format!("Symbol({})", key.symbol().and_then(|s| s.description()).unwrap_or_default()) }
}

/// Dev: a write, defineProperty or delete on a store proxy outside its setter's draft is ignored (the trap returns
/// `true` so strict-mode code does not throw) — say so once per target+key instead of silently dropping it (#4179).
fn warnWriteOutsideSetter(target: &Obj<StoreTarget>, key: &PropertyKey, operation: &str) {
    if internalOutsideWrite.get() { return }
    let warned = match warnedOutsideWrites.get() { Some(w) => w, None => { let w = WeakMap::new(); warnedOutsideWrites.set(Some(w.clone())); w } };
    let keys = match warned.get(target) { Some(k) => k, None => { let k = Set::new(); warned.set(target.clone(), k.clone()); k } };
    if keys.has(key) { return }
    keys.add(key.clone());
    let name = keyString(key);
    let access = match key.as_str() {
        // /^[A-Za-z_$][\w$]*$/
        Some(s) if s.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
            && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$') => format!(".{s}"),
        // /^\d+$/
        Some(s) if !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()) => format!("[{s}]"),
        Some(s) => format!("[{}]", port::json::stringify(&Value::with_eq(s.clone())).ok().flatten().unwrap_or_default()),
        None => format!("[{name}]"),
    };
    let hint = if operation == "deleteProperty" { format!("setStore(s => {{ delete s{access} }})") } else { format!("setStore(s => {{ s{access} = value }})") };
    let message = format!(
        "[STORE_WRITE_OUTSIDE_SETTER] {} store property \"{name}\" outside its setter was ignored. Stores are read-only outside the setter's draft: use `{hint}`.",
        if operation == "deleteProperty" { "Deleting" } else { "Writing" }
    );
    dev::reportDiagnosticData(
        "STORE_WRITE_OUTSIDE_SETTER", "write", "warn", &message, Some(name.clone()),
        &[("operation", Some(operation.to_string())), ("property", Some(name))], None,
    );
}

/// #4808: a nested write through a child that is another store still loading its first answer needs that store's
/// contents as the draft's base, and they do not exist yet (its seed is never observable, A25), so the write is
/// refused. Dev names the cause.
fn devWriteThroughLoading(target: &Obj<StoreTarget>) {
    let name = target.pk.get().map(|k| keyString(&k)).unwrap_or_default();
    let message = format!(
        "[STORE_WRITE_THROUGH_LOADING] A store setter wrote inside \"{name}\", which is another store still loading its first answer. The write was dropped: when that store loads, its answer is what shows, as for a write to a loading store itself. Write after it loads, or replace the whole value: `setStore(s => {{ s.{name} = value }})`."
    );
    dev::reportDiagnosticData(
        "STORE_WRITE_THROUGH_LOADING", "write", "warn", &message, Some(name.clone()),
        &[("operation", Some("set".to_string())), ("property", Some(name))], None,
    );
}

/// `traps`: the store proxy's handler. Solid's traps read the target as `this` (`TargetShape.prototype = traps`);
/// here the handler holds it. The shell is empty: a store cannot be frozen or re-prototyped.
pub struct Traps {
    pub target: Obj<StoreTarget>,
}
impl ProxyHandler for Traps {
    fn get(&self, _shell: &Object, key: &PropertyKey, receiver: &Value) -> R<Value> {
        let target = &self.target;
        if cfg!(feature = "dev") && getObserver().is_none() { checkForeignRead() }
        // One typeof gates every brand-symbol compare off the hot string path.
        if key.is_symbol() {
            if keyIs(key, &TARGET()) { return Ok(tval(target)) }
            if keyIs(key, &PROXY()) { return Ok(receiver.clone()) }
            if keyIs(key, &OWNER()) { return Ok(Value::undefined()) } // ownership stamp: never a user key
            if keyIs(key, &RECORD()) { return Ok(Value::undefined()) } // a store is no view (see `viewOf`)
            // refresh()/isPending resolve the projection computed through $REFRESH.
            if keyIs(key, &REFRESH()) {
                return Ok(match target._fam.get().and_then(|f| f.node.get()) { Some(n) => Value::with_eq(n), None => Value::undefined() });
            }
            if keyIs(key, &TRACK()) {
                if hasFam(target) { pullFamily(target)? }
                if !inDraft(target) && getObserver().is_some() {
                    readNode(&getContainerNode(target)?)?;
                    // Link the optimistic carrier the same way ownKeys/`enumerationSource` does (#5007).
                    if let Some(h) = optHooks.get() { if target.o.get() && !writeOverride.get() { (h.frame)(target)?; } }
                    // Structural chaining (§7b): a chained backing's $TRACK reads through to the INNER store's
                    // container — structural notifications land on the source's own node.
                    let srcT = readSource(target, None, false)?;
                    if !srcT.get(&TARGET_KEY())?.is_undefined() { srcT.get(&TRACK_KEY())?; }
                }
                return Ok(Value::undefined());
            }
            // user symbols fall through to the generic path
        }
        // (The witness before the pull: a mark on an uninitialized derived store is witnessed, then the pull throws —
        // loading, declared pending.)
        if verdict.with(|s| s.with(|v| v.is_some())) && getObserver().is_none() {
            if let Some(h) = affectsHooks.get() { (h._witness)(target, Some(key))? }
        }
        if hasFam(target) { pullFamily(target)? }
        // S2: a key a live guess changed reads through the target's carrier, tracked (A17/A24). In the user's draft: a
        // read of another action's live guess (#4788).
        if let Some(h) = optHooks.get() {
            if target.o.get() && !writeOverride.get() {
                if inDraft(target) {
                    (h.drafted)(target, Some(key), false)?;
                } else if let Some(v) = (h.read)(target, key)? {
                    return Ok(v);
                }
            }
        }
        // Hot inline case: existing PLAIN node (non-accessor) read outside any draft. Core's `read()` serves it. A
        // chained target's node is a subscription point and reads through below (#4762).
        let node0 = target.n.get().and_then(|n| n.get(key));
        if writeScopes.with(|s| s.with(|w| w.is_none())) && !writeOverride.get() {
            if let Some(nodeH) = &node0 {
                if !nodeH.acc.get() && !target.ch.get() {
                    let nv = nodeValue(nodeH, &Value::undefined(), target)?;
                    let Some(nvo) = isObj(&nv) else { return Ok(nv) };
                    if target.s.get() { return serveShallow(target, key, nv) }
                    if nodeH.pxv.with(|p| p.as_ref().is_some_and(|p| isEqual(p, &nv))) { return Ok(nodeH.px.get().unwrap_or_default()) }
                    if isWrappable(&nv)? {
                        let p = wrap(&nvo, Some(target), Some(key), None)?.to_value();
                        nodeH.px.set(Some(p.clone()));
                        nodeH.pxv.set(Some(nv));
                        return Ok(p);
                    }
                    return Ok(nv);
                }
            }
        }
        let src = readSource(target, Some(key), false)?;
        // Overlay delete (#3044): a prototype overlay cannot shadow a delete, so deleted keys are tracked aside and
        // read as absent in the pending view.
        if isPB(target, &src) && deleted(target, key) {
            if !inDraft(target) && getObserver().is_some() { readNode(&getNode(target, key, -1)?)?; }
            return Ok(Value::undefined());
        }
        if cfg!(feature = "dev")
            && dev::asyncTailFlights.get() != 0
            && untrackDepth.get() == 0
            && !inDraft(target)
            && key.as_str().is_some_and(|k| k != "then")
            && getObserver().is_none()
            // Own data keys only: a pending backing inherits unrewritten keys from `v`.
            && (hasOwn(&src, key)? || hasOwn(&target.v.get(), key)?)
        {
            // Once per store per computation: the holder is the root target.
            dev::checkPostAwaitRead(target.n.get().and_then(|n| n.get(key)).as_ref(), PostAwaitHolder::Store(&storeRoot(target)), None, key.as_str(), false);
        }
        // Dev strictRead: untracked store reads in labeled scopes warn — the value can never update the reader. `then`
        // is exempt (resolving a promise with a store proxy probes `.then`).
        if cfg!(feature = "dev") {
            if let Some(label) = strictRead.get().filter(|l| !l.is_empty()) {
                if !inDraft(target) && key.as_str().is_some_and(|k| k != "then") && getObserver().is_none() && strictReadActive() {
                    dev::warnStrictReadUntracked(&label, None, None, key.as_str());
                }
            }
        }
        // Accessor keys serve through Reflect.get with the PROXY receiver (R20/R29). Accessor-ness comes from the
        // node's cached flag; the first TRACKED read (which creates the node) probes once. Tracking suppression is
        // PER-TARGET (inDraft), never global (#3037).
        let mut accProbe: i8 = -1;
        {
            let acc = if let Some(n0) = &node0 {
                n0.acc.get()
            } else if !inDraft(target) && getObserver().is_some() {
                let a = isAccessorKey(&src, key)?;
                if src.same(&target.pb.get().unwrap_or_else(|| target.v.get())) { accProbe = if a { 1 } else { 0 } }
                a
            } else {
                false
            };
            if acc {
                if !inDraft(target) && getObserver().is_some() {
                    let n = match &node0 { Some(n) => n.clone(), None => getNode(target, key, accProbe)? };
                    readNode(&n)?;
                }
                let v = src.get_with(key, receiver)?;
                if target.s.get() { return serveShallow(target, key, v) }
                return if isWrappable(&v)? { draftServe(target, wrapV(&v, target, key)?) } else { Ok(v) };
            }
        }
        // Plain-data fast path. Inherited pollution keys are never served (core R30) — checked before the
        // proto-function branch can leak `constructor`. An inherited `constructor` is withheld from drafts only (#4670).
        // Overlay pending backings chain to the committed backing, so "own in the view" means own on either layer.
        let viewOvl = target.ovl.get() && isPB(target, &src);
        let guarded = if keyStr(key, "constructor") { writeOverride.get() || inDraft(target) } else { keyStr(key, "__proto__") || keyStr(key, "prototype") };
        if guarded && !hasOwn(&src, key)? && !(viewOvl && hasOwn(&target.v.get(), key)?) { return Ok(Value::undefined()) }
        let mut v = src.get(key)?;
        if v.is_undefined() && !hasOwn(&src, key)? && !(viewOvl && hasOwn(&target.v.get(), key)?) {
            // Inherited: prototype getters/methods run with the proxy receiver.
            v = src.get_with(key, receiver)?;
            if v.is_function() { return Ok(v) } // proto methods untracked
            // Read-through (§7b): the inner store answers an absent key too.
            if target.ch.get() && src.same(&target.v.get()) { return serveDataKey(target, key, v, &src, node0, accProbe) }
            // Reading a currently-absent own key subscribes to it (R12) — for any target OUTSIDE its own draft scope,
            // even mid-setter (#3037).
            if v.is_undefined() && !inDraft(target) {
                // (`nodeValue` reads — and links — the node it creates.)
                if getObserver().is_some() { getNode(target, key, accProbe)?; }
                if let Some(node) = target.n.get().and_then(|n| n.get(key)) {
                    let nv = nodeValue(&node, &Value::undefined(), target)?;
                    if target.s.get() { return serveShallow(target, key, nv) }
                    return if isWrappable(&nv)? { draftServe(target, wrapV(&nv, target, key)?) } else { Ok(nv) };
                }
            }
            if target.s.get() { return serveShallow(target, key, v) }
            return if isWrappable(&v)? { draftServe(target, wrapV(&v, target, key)?) } else { Ok(v) };
        }
        if v.is_function() && !hasOwn(&src, key)? && !(viewOvl && hasOwn(&target.v.get(), key)?) { return Ok(v) } // proto method
        serveDataKey(target, key, v, &src, node0, accProbe)
    }

    fn has(&self, _shell: &Object, key: &PropertyKey) -> R<bool> {
        let target = &self.target;
        if keyIs(key, &TARGET()) || keyIs(key, &PROXY()) || keyIs(key, &TRACK()) { return Ok(true) }
        if keyIs(key, &OWNER()) || keyIs(key, &RECORD()) { return Ok(false) }
        // (The witness before the pull.)
        if verdict.with(|s| s.with(|v| v.is_some())) && getObserver().is_none() {
            if let Some(h) = affectsHooks.get() { (h._witness)(target, Some(key))? }
        }
        if hasFam(target) { pullFamily(target)? }
        // In the user's draft: presence a live guess changed (#4812).
        if let Some(h) = optHooks.get() { if target.o.get() && !writeOverride.get() && inDraft(target) { (h.drafted)(target, Some(key), true)? } }
        // S2: presence of a key a live guess changed is the carrier frame's.
        if optRead(target) { if let Some(guessed) = (optHooks.get().unwrap().has)(target, key)? { return Ok(guessed) } }
        let src = readSource(target, Some(key), false)?;
        // A tracked reader's presence node answers (born from the two frames; core decides which it sees); everyone
        // else reads the backing. A chained target's node is a subscription point (§7b).
        if !inDraft(target) && !writeOverride.get() && getObserver().is_some() {
            let node = getHasNode(target, key)?;
            let nv = readNode(&node)?;
            if !target.ch.get() || !src.same(&target.v.get()) { return Ok(nv.truthy()) }
            let present = src.has(key)?;
            node._value.set(Value::with_eq(present)); // the link follows the inner store (S4)
            return Ok(present);
        }
        Ok(src.has(key)? && !(isPB(target, &src) && deleted(target, key)))
    }

    fn own_keys(&self, _shell: &Object) -> R<Vec<PropertyKey>> {
        let target = &self.target;
        if verdict.with(|s| s.with(|v| v.is_some())) && getObserver().is_none() {
            if let Some(h) = affectsHooks.get() { (h._witness)(target, None)? }
        }
        if hasFam(target) { pullFamily(target)? }
        if let Some(h) = optHooks.get() { if target.o.get() && !writeOverride.get() && inDraft(target) { (h.drafted)(target, None, true)? } }
        visibleKeys(target, &enumerationSource(target)?)
    }

    fn get_own_property_descriptor(&self, shell: &Object, key: &PropertyKey) -> R<Option<Descriptor>> {
        let target = &self.target;
        if keyIs(key, &OWNER()) || keyIs(key, &RECORD()) { return Ok(None) }
        let obs = getObserver();
        if verdict.with(|s| s.with(|v| v.is_some())) && obs.is_none() {
            if let Some(h) = affectsHooks.get() { (h._witness)(target, Some(key))? }
        }
        if hasFam(target) { pullFamily(target)? }
        // An enumerator (spread, Object.entries) already holds the container node and reads its frame; a descriptor
        // read on its own tracks presence (R13).
        let plain = obs.is_some() && !inDraft(target) && !writeOverride.get();
        let enumerating = plain && observerHoldsContainer(target, obs.as_ref().unwrap());
        // S2: a key a live guess changed is described from the carrier's frame.
        if !enumerating && optRead(target) {
            if let Some(guessed) = (optHooks.get().unwrap().descriptor)(target, key, shell.is_array())? { return Ok(guessed) }
        }
        let src;
        if enumerating {
            src = enumerationSource(target)?;
        } else if plain {
            // The presence node's frame (core decides which) is the one described; the descriptor itself comes from
            // the backing the container's frame serves this reader (#3706 contrast).
            let node = getHasNode(target, key)?;
            let present = readNode(&node)?;
            src = readSource(target, Some(key), true)?;
            if !present.truthy() && (!target.ch.get() || !src.has(key)?) { return Ok(None) }
        } else {
            src = readSource(target, Some(key), true)?;
        }
        let Some(mut desc) = visibleDescriptor(target, &src, key)? else { return Ok(None) };
        // The shell's `length` is writable and non-configurable, and a proxy must report it that way (a frozen source
        // array's is non-writable).
        if keyStr(key, "length") && shell.is_array() { desc.writable = Some(true) } else { desc.configurable = Some(true) }
        Ok(Some(desc))
    }

    fn set(&self, _shell: &Object, key: &PropertyKey, value: Value, _receiver: &Value) -> R<bool> {
        let target = &self.target;
        let draft = inDraft(target);
        if !draft && !writeOverride.get() {
            if cfg!(feature = "dev") { warnWriteOutsideSetter(target, key, "set") }
            return Ok(true);
        }
        if keyStr(key, "__proto__") { return Ok(true) } // pollution guard (core R30)
        // A derived store's draft keeps a proxy of another store, and the key chains to it (§7b read-through; CS-R3,
        // CS-R5) (#4845). A plain store's raw dedupes to the source's own node (CS-R2), so plain stores unwrap.
        let keep = target.s.get()
            || (hasFam(target) && !sameFam(targetOfValue(&value)?.and_then(|t| t._fam.get()).as_ref(), target._fam.get().as_ref()));
        let uv = if keep { value } else { unwrapValue(&value)? };
        let pb = ensurePB(target)?;
        // #4146 (R1; #3706: the hold's unit is the key): a user setter writing a key a HELD container's staging left
        // unchanged gets its leaf first, born from the two frames, and the write stages on it. Kept while the
        // container is held (`deferredReleases`).
        if userWrite.get() && target.k.get().is_some_and(|k| hasC(&k, CONFIG_HELD)) { deferredReleasesSet().add(getNode(target, key, -1)?) }
        if pb.is_array() {
            touch(target, key);
            if keyStr(key, "length") { target.wk.set(Some(WK_ALL())) } else { touch(target, &K("length")) }
        } else {
            touch(target, key);
            if !pb.has(key)? { target.kc.set(target.kc.get() + 1) }
        }
        let unsafe_ = UNSAFE_KEYS.with(|s| s.has(key));
        if unsafe_ || (target.ovl.get() && target.sc.get() != 2 && !hasOwn(&pb, key)?) {
            pb.define_property(key, Descriptor::data(uv.clone()))?;
        } else {
            pb.set(key, uv.clone())?;
        }
        if let Some(d) = target.del.get() { d.delete(key); }
        if unsafe_ { return Ok(true) }
        if target.s.get() && isObj(&uv).is_some() { markRawOne(&uv)? }
        if !draft { notifyWrites(target)? } // a write-override write
        Ok(true)
    }

    fn define_property(&self, _shell: &Object, key: &PropertyKey, desc: Descriptor) -> R<bool> {
        let target = &self.target;
        let draft = inDraft(target);
        if !draft && !writeOverride.get() {
            if cfg!(feature = "dev") { warnWriteOutsideSetter(target, key, "defineProperty") }
            return Ok(true);
        }
        if keyStr(key, "__proto__") { return Ok(true) }
        if accessorDesc(&desc) { target.a.set(true) }
        let mut desc = desc;
        if let Some(v) = &desc.value { desc.value = Some(unwrapValue(v)?) }
        let pb = ensurePB(target)?;
        if target.a.get() || !(desc.enumerable == Some(true) && desc.writable == Some(true) && desc.configurable == Some(true)) { target.sc.set(1) }
        touch(target, key);
        pb.define_property(key, desc)?;
        if let Some(d) = target.del.get() { d.delete(key); }
        if !draft { notifyWrites(target)? } // a write-override write
        Ok(true)
    }

    fn delete_property(&self, _shell: &Object, key: &PropertyKey) -> R<bool> {
        let target = &self.target;
        let draft = inDraft(target);
        if !draft && !writeOverride.get() {
            if cfg!(feature = "dev") { warnWriteOutsideSetter(target, key, "deleteProperty") }
            return Ok(true);
        }
        let pb = ensurePB(target)?;
        touch(target, key);
        // The key count (`kc`) follows a delete the way it follows an add: an own key of the draft leaving is one
        // fewer now. An overlay's override of a committed key is the exception: recorded in `del` and counted at the
        // rebuild.
        let committedKey = target.ovl.get() && hasOwn(&target.v.get(), key)?;
        if hasOwn(&pb, key)? {
            pb.delete(key)?;
            if !committedKey { target.kc.set(target.kc.get() - 1) }
        }
        if committedKey {
            let del = match target.del.get() { Some(d) => d, None => { let d = Set::new(); target.del.set(Some(d.clone())); d } };
            del.add(key.clone());
        }
        if !draft { notifyWrites(target)? } // a write-override write
        Ok(true)
    }

    // The shell is empty: a store cannot be frozen or re-prototyped. It stays extensible, so the source's prototype
    // may be reported (#4670: instanceof).
    fn get_prototype_of(&self, _shell: &Object) -> R<Option<Object>> { protoOf(&self.target.v.get()) }
    fn prevent_extensions(&self, _shell: &Object) -> R<bool> { Ok(false) }
    fn set_prototype_of(&self, _shell: &Object, _proto: Option<Object>) -> R<bool> { Ok(false) }

    /// the target (which holds the proxy: a cycle the collector must see)
    #[cfg(not(limonite))]
    fn trace(&self, t: &mut gcmodule::Tracer) { port::Trace::trace(&self.target, t) }
}

/// Is `obs` subscribed to the container BY THIS PASS (its enumerator holds it)? A link left from a previous pass is
/// stale — the reader must subscribe to the key's presence node or a later add never re-runs it.
fn observerHoldsContainer(target: &Obj<StoreTarget>, obs: &N) -> bool {
    let Some(k) = target.k.get() else { return false };
    let Some(l) = k._subsTail.get() else { return false };
    l._sub.same(obs) && (!hasF(obs, REACTIVE_RECOMPUTING_DEPS) || l._gen.get() == obs._depGen.get())
}

// ---- setter / createStore

const ASYNC_STORE_SETTER_MESSAGE: &str = concat!(
    "[ASYNC_STORE_SETTER] Store setter callback returned a Promise. A store setter is a synchronous transaction: ",
    "the draft closes when the callback returns, so writes after an `await` are lost. ",
    "Move the await into an action() and call the setter from there."
);

/// A store setter inside an owned scope (a memo body) is the owned-scope write violation — the user guard
/// (`mapArray`'s pattern: the node-level writes carry `ownedWrite`; the setter asks).
fn devGuardStoreSetterWrite() -> R<()> {
    if let Some(ctx) = context.get() {
        if !hasC(&ctx, CONFIG_CHILDREN_FORBIDDEN) && disposalDepth.get() == 0 && !inRefCallback() {
            dev::emitDiagnostic_(
                DiagnosticEvent::new("REACTIVE_WRITE_IN_OWNED_SCOPE", "write", "error", REACTIVE_WRITE_IN_OWNED_SCOPE_SIGNAL_MESSAGE)
                    .fields(ctx.id.get().to_option(), ctx._name.get().to_option(), None)
                    .data(&[("operation", Value::with_eq("setStore".to_string()))]),
            );
            return Err(Thrown::new(JsError(ownedScopeWriteMessage(&ctx))));
        }
    }
    Ok(())
}

/// The callback's return has one meaning — a replacement root to adopt — and a thenable can never be that: it is the
/// signature of `setStore(async d => …)`. Setters are synchronous; async orchestration is `action()`'s.
fn devGuardStoreSetterResult(result: &Value) -> R<()> {
    if result.is_undefined() || result.is_null() { return Ok(()) }
    let thenable = result.is::<Flight>()
        || match Object::from_value(result) { Some(o) => o.get(&K("then"))?.is_function(), None => false };
    if thenable {
        let ctx = context.get();
        dev::emitDiagnostic_(
            DiagnosticEvent::new("ASYNC_STORE_SETTER", "write", "error", ASYNC_STORE_SETTER_MESSAGE)
                .fields(ctx.as_ref().and_then(|c| c.id.get().to_option()), ctx.as_ref().and_then(|c| c._name.get().to_option()), None)
                .data(&[("operation", Value::with_eq("setStore".to_string()))]),
        );
        return Err(Thrown::new(JsError(ASYNC_STORE_SETTER_MESSAGE.into())));
    }
    Ok(())
}

/// Runs `fn` on the draft (`proxy`) as one synchronous transaction: the outermost exit notifies the written targets;
/// a returned wrappable replacement is adopted. `guard` (default `true`): a user's setter (dev guards, `userWrite`).
pub fn storeSetter(proxy: &Object, r#fn: &DraftFn, guard: bool) -> R<()> {
    if let Some(h) = writeHook.get() { h(Some(WriteSubject::Store(proxy)))? }
    if cfg!(feature = "dev") && guard { devGuardStoreSetterWrite()? }
    let target = asTarget(&proxy.get(&TARGET_KEY())?).ok_or_else(|| Thrown::new(port::TypeError("storeSetter: not a store".into())))?;
    let prevScopes = writeScopes.get();
    let scopes = ScopeSet::new();
    scopes.add(scopeKey(&target));
    writeScopes.set(Some(scopes));
    let prevUser = userWrite.get();
    userWrite.set(guard);
    // An outermost setter's exit notifies the targets it wrote. A write-override write (a derive's continuation after
    // an `await`, no setter open) is notified at once by its trap but stays listed: dropped here (#4484).
    if writing.get() == 0 && pendingNotifySet().size() != 0 { pendingNotifySet().clear() }
    writing.set(writing.get() + 1);
    let body = (|| -> R<Value> {
        // No untrack: the writing flag already disables store-node linking (draft reads never self-track, proj R2),
        // while EXTERNAL reads must keep tracking — they are the derive's dependencies.
        let mut result = r#fn(proxy.clone())?;
        // A returned replacement on an optimistic family is a user's edit, and its slot is the point of write (S-59):
        // written into the draft as the keyed diff.
        if let Some(h) = optHooks.get() {
            if guard && target.o.get() && !writeOverride.get() && !result.is_undefined() && !valIs(&result, proxy) && isWrappable(&result)? {
                let incoming = isObj(&unwrapValue(&result)?).unwrap();
                (h.reconcile)(proxy, &incoming, target._fam.get().and_then(|f| f.key.get()).flatten())?;
                result = Value::undefined();
            }
        }
        Ok(result)
    })();
    // finally:
    writing.set(writing.get() - 1);
    writeScopes.set(prevScopes);
    // Outermost setter exit: emit write-time notifications (one node write per changed observed key) so holds and
    // lanes engage now.
    if writing.get() == 0 && pendingNotifySet().size() != 0 {
        if let Some(tx) = draftReadTx.get() { joinFuture(Some(&tx)) }
        let touched = items(&pendingNotifySet());
        pendingNotifySet().clear();
        // (A throw here leaves the rest of the `finally` unrun, as in JS.)
        for t in &touched { notifyWrites(t)? }
        // A direct commit (a projection's creation run) folds at the setter's exit, unqueued: the backing is the
        // pre-batch one (nothing swapped).
        if directCommit.get() { for t in &touched { if t.pb.with(|p| p.is_some()) { foldTarget(t, &t.v.get())? } } }
    }
    userWrite.set(prevUser);
    if writing.get() == 0 { draftReadTx.set(None) }
    let result = body?;
    // After the sync writes have notified and before adoption.
    if cfg!(feature = "dev") && guard { devGuardStoreSetterResult(&result)? }
    if !result.is_undefined() && !valIs(&result, proxy) && isWrappable(&result)? {
        // A returned replacement off the optimistic path is adopted as the incoming truth.
        adoptPB(&target, &isObj(&unwrapValue(&result)?).unwrap(), true)?;
    }
    // A34 (3), #3612 — the derived store's twin of `setMemo`: a user write to a derivation another transaction holds
    // is nobody's proposal; it becomes the draft's prior state and the hold re-derives over it.
    if guard && heldDerivationHit.get() {
        heldDerivationHit.set(false);
        let fw = target._fam.get().and_then(|f| f.node.get()).expect("a held derivation's family node");
        if !hasF(&fw, REACTIVE_DIRTY) {
            fw._flags.set((fw._flags.get() & !REACTIVE_CHECK) | REACTIVE_DIRTY);
            insertIntoHeap(&fw, &dirtyQueue());
            schedule();
        }
    }
    Ok(())
}

/// `createStore(initialValue, options?)` (the plain form; the derived `createStore(fn, seed, options?)` is
/// projection.rs's `createStoreDerived`): the proxy over `initialValue` and its setter.
pub fn createStore(initialValue: &Object, options: Option<&StoreOptions>) -> R<StoreReturn> {
    crate::core::core::init();
    install();
    let shallow = options.is_some_and(|o| o.shallow);
    if shallow && cfg!(feature = "dev") {
        // Never both deep-wrapped and raw (R41/R44): a value already tracked as a DEEP store cannot be ingested
        // shallow.
        if lookupTarget(initialValue, None)?.is_some_and(|e| !e.s.get()) {
            return Err(Thrown::new(JsError("createStore({ shallow }): value is already tracked as a deep store".into())));
        }
        if initialValue.get(&TARGET_KEY())?.truthy() {
            return Err(Thrown::new(JsError("createStore({ shallow }): value is already a store proxy".into())));
        }
    }
    let proxy = wrap(initialValue, None, None, None)?;
    let t = asTarget(&proxy.get(&TARGET_KEY())?).expect("a store proxy's target");
    // Dependency edges (store/edges.rs): the root is named like a plain signal.
    if let Some(h) = signalHook.get() { h(Named::Store(&t)) }
    if shallow {
        t.s.set(true);
        markRawIngest(initialValue)?;
    }
    // Dev-tier graph registration (owner signal lists, onGraph); the `_owner` write itself never reaches the proxy —
    // an internal ignored write, not the user's (#4179's warning skips it). (observe tier; dev includes it)
    if cfg!(feature = "dev") {
        internalOutsideWrite.set(true);
        dev::registerGraph(&proxy.to_value(), getOwner());
        internalOutsideWrite.set(false);
    }
    // OBSERVE: `storeOwners.set(target, owner)` and `nameStore(proxy, options?.name, options?.loc)`.
    let p = proxy.clone();
    let setter: SetStoreFunction = Func::from_rc(Rc::new(move |f: DraftFn| storeSetter(&p, &f, true)));
    Ok((proxy, setter))
}

/// The list driver's slot view of a shallow store (types.rs `shallowView`): one `readSource` for the container instead
/// of a trap per slot, except where a slot's own leaf can answer differently (an optimistic family's guesses, a
/// chained backing, accessor keys, or a read inside a draft or write scope).
fn shallowViewOf(t: &Value) -> R<Option<Object>> {
    let Some(t) = asTarget(t) else { return Ok(None) };
    // Any open write scope keeps the trap (it covers `inDraft`).
    if t.s.get() && !(t.ch.get() || t.a.get() || writeScopes.with(|s| s.with(|w| w.is_some())) || writeOverride.get() || t._fam.get().is_some_and(|f| f.opt.get())) {
        if hasFam(&t) { pullFamily(&t)? }
        return Ok(Some(readSource(&t, None, false)?));
    }
    Ok(None)
}

/// True when `proxy` is a SHALLOW store (children served verbatim, slots replaced by reference — #2932).
pub fn storeIsShallow(proxy: &Value) -> R<bool> { Ok(targetOfValue(proxy)?.is_some_and(|t| t.s.get())) }

/// True when `proxy` belongs to a projection family (S3).
pub fn storeHasFamily(proxy: &Value) -> R<bool> { Ok(targetOfValue(proxy)?.is_some_and(|t| hasFam(&t))) }

/// True when `proxy` belongs to an OPTIMISTIC family (S4).
pub fn storeHasOptimisticFamily(proxy: &Value) -> R<bool> { Ok(targetOfValue(proxy)?.is_some_and(|t| t.o.get())) }

// ---- enumeration views (one visibility rule for the traps AND the deep walk)

fn visibleKeys(target: &Obj<StoreTarget>, src: &Object) -> R<Vec<PropertyKey>> {
    let mut keys;
    if target.ovl.get() && isPB(target, src) {
        let v = target.v.get();
        keys = v.own_keys()?;
        if let Some(del) = target.del.get() { if del.size() > 0 { keys.retain(|k| !del.has(k)) } }
        for key in src.own_keys()? { if !hasOwn(&v, &key)? { keys.push(key) } }
    } else {
        keys = src.own_keys()?;
    }
    // The ownership stamp is the last symbol on an owned backing: hide it.
    let mut i = keys.len();
    while i > 0 && keys[i - 1].is_symbol() {
        if keyIs(&keys[i - 1], &OWNER()) {
            keys.remove(i - 1);
            break;
        }
        i -= 1;
    }
    Ok(keys)
}

fn visibleDescriptor(target: &Obj<StoreTarget>, src: &Object, key: &PropertyKey) -> R<Option<Descriptor>> {
    let mut desc = src.get_own_property_descriptor(key)?;
    if target.ovl.get() && isPB(target, src) {
        if deleted(target, key) { return Ok(None) }
        if desc.is_none() { desc = target.v.get().get_own_property_descriptor(key)? }
    }
    Ok(desc)
}

// ---- deep / snapshot

/// `deep()`'s walk state: the backings walked, and the snapshot's copies
struct Deep { visited: Set<Object>, seen: Map<Object, Value> }
impl Deep {
    fn childTarget(&self, t: &Obj<StoreTarget>, child: &Object, key: &PropertyKey) -> R<Option<Obj<StoreTarget>>> {
        let fam = t._fam.get();
        let mut ct = lookupTarget(child, fam.as_ref())?;
        if ct.is_none() {
            if !isWrappable(&child.to_value())? { return Ok(None) }
            wrap(child, Some(t), Some(key), None)?;
            ct = match lookupTarget(child, fam.as_ref())? { Some(c) => Some(c), None => asTarget(&child.get(&TARGET_KEY())?) };
        }
        Ok(ct)
    }
    fn walkT(&self, t: &Obj<StoreTarget>) -> R<()> {
        if hasFam(t) { pullFamily(t)? }
        let src = enumerationSource(t)?;
        if self.visited.has(&src) { return Ok(()) }
        self.visited.add(src.clone());
        readNode(&getDeepNode(t)?)?;
        // Through a chain (#3323): every inner record's container AND deep witness — base writes bump the inner
        // witnesses.
        let mut it = t.clone();
        while it.ch.get() {
            it = asTarget(&it.v.get().get(&TARGET_KEY())?).expect("a chained backing's target");
            readNode(&getContainerNode(&it)?)?;
            readNode(&getDeepNode(&it)?)?;
        }
        for key in visibleKeys(t, &src)? {
            let Some(desc) = visibleDescriptor(t, &src, &key)? else { continue };
            if accessorDesc(&desc) {
                t.a.set(true);
                continue; // accessors track through their own reads when invoked
            }
            let child = desc.value.unwrap_or_default();
            let Some(mut childO) = isObj(&child) else { continue };
            if t.ch.get() && childO.get(&TARGET_KEY())?.is_undefined() {
                childO = isObj(&resolveChainedRaw(t, &key, &childO)?).expect("a resolved raw is an object");
            }
            let Some(ct) = self.childTarget(t, &childO, &key)? else { continue }; // raw-marked: leaf by contract
            self.walkT(&ct)?;
        }
        Ok(())
    }
    /// One pass where the tracked view is the snapshot's backing; else two walks.
    fn fast(&self, t: &Obj<StoreTarget>, raw: &Object) -> R<Option<Object>> {
        if hasFam(t) || t.ch.get() || t.ovl.get() || (!pxIs(t, raw) && !lookupTarget(raw, None)?.is_some_and(|x| x.same(t))) { return Ok(None) }
        let src = enumerationSource(t)?;
        if !src.same(&snapshotBacking(t)?) || self.visited.has(&src) || self.seen.has(&src) || !isWrappable(&src.to_value())? { return Ok(None) }
        // snapshotWalk's resolution must stop at `src` too.
        if !src.same(raw) {
            if let Some(st) = lookupTarget(&src, None)? { if !st.same(t) { return Ok(None) } }
        }
        self.visited.add(src.clone());
        readNode(&getDeepNode(t)?)?;
        Ok(Some(src))
    }
    fn step(&self, t: &Obj<StoreTarget>, cv: &Object, key: &PropertyKey, trackOnly: bool) -> R<Value> {
        let ct = self.childTarget(t, cv, key)?;
        let src = match &ct { Some(ct) if !trackOnly => self.fast(ct, cv)?, _ => None };
        if let Some(src) = src { return snapshotRecord(&src, &self.seen, None, ct.as_ref(), Some(&|a, b, c, d| self.step(a, b, c, d))) }
        if let Some(ct) = &ct { self.walkT(ct)? }
        if !trackOnly { return snapshotWalk(&cv.to_value(), &self.seen, None) }
        Ok(Value::undefined())
    }
}

/// Tracking snapshot: subscribes every reachable record's container and deep witness (one node per record, not one
/// per path), then snapshots.
pub fn deep(value: Value) -> R<Value> {
    let t0 = targetOfValue(&value)?;
    let Some(t0) = t0.filter(|t| t.px.get().is_some_and(|p| valIs(&value, &p))) else { return Ok(value) };
    let raw = Object::from_value(&value).unwrap();
    let d = Deep { visited: Set::new(), seen: Map::new() };
    let first = (|| -> R<Option<Value>> {
        if let Some(src) = d.fast(&t0, &raw)? {
            return Ok(Some(snapshotRecord(&src, &d.seen, None, Some(&t0), Some(&|a, b, c, e| d.step(a, b, c, e)))?));
        }
        Ok(None)
    })();
    match first {
        Ok(Some(v)) => return Ok(v),
        Ok(None) => {}
        Err(e) => {
            // A snapshot read threw mid-pass: subscribe the rest, as the two walks did.
            d.visited.clear();
            d.walkT(&t0)?;
            return Err(e);
        }
    }
    d.walkT(&t0)?;
    snapshotWalk(&value, &d.seen, t0._fam.get())
}

/// `DeepStep = (t, cv, key, trackOnly?) => any`: `deep()`'s per-child step
pub type DeepStep<'a> = dyn Fn(&Obj<StoreTarget>, &Object, &PropertyKey, bool) -> R<Value> + 'a;

/// Non-tracking snapshot: source identity for unowned subtrees (zero copy), a copy for owned ones (they are by
/// definition modified relative to the source). Sees the pending backing (R27).
pub fn snapshot(value: Value) -> R<Value> {
    let t = targetOfValue(&value)?;
    snapshotWalk(&value, &Map::new(), t.and_then(|t| t._fam.get()))
}

/// R27: a snapshot sees the batch's pending backing — a held one (another transaction's future) only from its own
/// draft, or from a pass the container node serves the future (its landing flush, a memo joining).
fn snapshotBacking(t: &Obj<StoreTarget>) -> R<Object> {
    let mut backing = t.v.get();
    if let Some(pb) = t.pb.get() {
        let k = t.k.get();
        if inDraft(t) || writeOverride.get() || k.as_ref().map_or(true, |k| !hasC(k, CONFIG_HELD)) {
            backing = pb.clone();
        } else if stagingReader().is_some() {
            let k = k.unwrap();
            backing = backingOf(&untrack(|| readNode(&k), None)?);
        }
        // materializePB is a no-op (returns pb) without an overlay.
        if backing.same(&pb) { backing = materializePB(t)? }
    }
    if optRead(t) { (optHooks.get().unwrap().view)(t, &backing, false) } else { Ok(backing) }
}

fn snapshotWalk(value: &Value, seen: &Map<Object, Value>, fam: Option<Obj<StoreFamily>>) -> R<Value> {
    let Some(start) = isObj(value) else { return Ok(value.clone()) };
    let mut src = start.clone();
    let mut fam = fam;
    let mut entry = true;
    loop {
        let viaT = asTarget(&src.get(&TARGET_KEY())?);
        let viaProxy = viaT.is_some();
        let mut t = viaT;
        if t.is_none() { if let Some(f) = &fam { t = lookupTarget(&src, Some(f))? } }
        if t.is_none() { t = lookupTarget(&src, None)? }
        let Some(mut tt) = t else { break };
        if entry && !viaProxy && fam.is_some() && !sameFam(tt._fam.get().as_ref(), fam.as_ref()) {
            if let Some(outer) = fam.as_ref().unwrap().map.get(&px(&tt)) { tt = outer }
        }
        if let Some(f) = tt._fam.get() { fam = Some(f) }
        let backing = snapshotBacking(&tt)?;
        if backing.same(&src) { break }
        src = backing;
        entry = false;
    }
    let srcV = if src.same(&start) { value.clone() } else { src.to_value() };
    if !isWrappable(&srcV)? { return Ok(srcV) }
    if let Some(cached) = seen.get(&src) { return Ok(cached) }
    snapshotRecord(&src, seen, fam, None, None)
}

/// `t`/`step` set: `deep()`'s one pass, which also tracks `t`'s children.
fn snapshotRecord(src: &Object, seen: &Map<Object, Value>, fam: Option<Obj<StoreFamily>>, t: Option<&Obj<StoreTarget>>, step: Option<&DeepStep<'_>>) -> R<Value> {
    if isOwned(src)? {
        let isArr = src.is_array();
        let copy = if isArr { Object::new_array() } else { Object::create(protoOf(src)?.as_ref()) };
        seen.set(src.clone(), copy.to_value());
        for key in src.own_keys()? {
            if (isArr && keyStr(&key, "length")) || keyIs(&key, &OWNER()) { continue }
            let desc = src.get_own_property_descriptor(&key)?.expect("an own key's descriptor");
            let cv = desc.value.clone().unwrap_or_default();
            let obj = isObj(&cv);
            if key.is_symbol() && desc.enumerable != Some(true) {
                if let (Some(step), Some(o)) = (step, &obj) { step(t.unwrap(), o, &key, true)?; }
                continue;
            }
            if accessorDesc(&desc) {
                if let Some(t) = t { t.a.set(true) }
                copy.define_property(&key, desc)?;
                continue;
            }
            let walked = match &obj {
                Some(o) => match step { Some(step) => step(t.unwrap(), o, &key, false)?, None => snapshotWalk(&cv, seen, fam.clone())? },
                None => cv.clone(),
            };
            if desc.enumerable == Some(true) && desc.writable == Some(true) && desc.configurable == Some(true) {
                copy.set(&key, walked)?;
            } else {
                copy.define_property(&key, Descriptor { value: Some(walked), ..desc })?;
            }
        }
        if isArr && lengthOf(&copy)? != lengthOf(src)? { copy.set(&K("length"), Value::with_eq(lengthOf(src)?))?; }
        return Ok(copy.to_value());
    }
    seen.set(src.clone(), src.to_value());
    let mut copy: Option<Object> = None;
    for key in src.own_keys()? {
        let Some(desc) = src.get_own_property_descriptor(&key)? else { continue };
        if accessorDesc(&desc) {
            if let Some(t) = t { t.a.set(true) }
            continue;
        }
        let cv = desc.value.unwrap_or_default();
        let Some(o) = isObj(&cv) else { continue };
        let walked = match step { Some(step) => step(t.unwrap(), &o, &key, false)?, None => snapshotWalk(&cv, seen, fam.clone())? };
        if !isEqual(&walked, &cv) {
            let c = match &copy {
                Some(c) => c.clone(),
                None => {
                    let c = if src.is_array() {
                        spreadArray(src)?
                    } else {
                        // `Object.create(protoOf(src), Object.getOwnPropertyDescriptors(src))`
                        let c = Object::create(protoOf(src)?.as_ref());
                        for k in src.own_keys()? { if let Some(d) = src.get_own_property_descriptor(&k)? { c.define_property(&k, d)?; } }
                        c
                    };
                    seen.set(src.clone(), c.to_value());
                    copy = Some(c.clone());
                    c
                }
            };
            c.set(&key, walked)?;
        }
    }
    Ok(match copy { Some(c) => c.to_value(), None => src.to_value() })
}

// OBSERVE: `registerStoreTools({ pathOf, isShallow, deleted, rootOwner, ownerKey, unwrapValue, targetsEqual,
// isRawValue, isWrappable })`, what the attribution engine needs of a store.

/// Devtools `DEV.setSignal` for store property slots (#4679, registered by `install` in dev): through the store
/// setter, so backing state and `onStoreNodeUpdate` stay consistent.
fn devStoreSlotWriter(node: &N, value: Value) -> R<()> {
    let host = hostOf(node);
    let key = node._key.get().and_then(|k| PropertyKey::from_value(&k));
    match (host, key) {
        (Some(host), Some(key)) if host.px.with(|p| p.is_some()) && !keyIs(&key, &TRACK()) => {
            let draftFn: DraftFn = Func::from_rc(Rc::new(move |draft: Object| {
                draft.set(&key, value.clone())?;
                Ok(Value::undefined())
            }));
            storeSetter(&px(&host), &draftFn, true)
        }
        _ => {
            // `setSignal(node, value)`: a function value is an updater
            let arg = if value.is_function() {
                WriteArg::Update(Func::from_rc(Rc::new(move |prev: Value| value.call(&Value::undefined(), &[prev]))))
            } else {
                WriteArg::Value(value)
            };
            setSignal(node, arg)?;
            Ok(())
        }
    }
}

// ---- module load

port::thread_local! { static INSTALLED: Cell<bool> = const { Cell::new(false) }; }
/// store.ts's top-level statements, run once: the slot-node release handler, `GlobalQueue._slotFlight`, the store's
/// park and commit hooks, `GlobalQueue._storeNode` / `_storeWrappable`, the shallow list view and, in dev, the
/// devtools slot writer. (OBSERVE: `registerStoreTools`.)
pub fn install() {
    if INSTALLED.get() { return }
    INSTALLED.set(true);
    setSlotUnobserved(Func::from_rc(Rc::new(slotUnobserved)));
    GlobalQueue__slotFlight.set(Some(Func::from_rc(Rc::new(slotFlight))));
    installStoreHooks(Func::from_rc(Rc::new(storePark)), Func::from_rc(Rc::new(storeCommit)));
    GlobalQueue__storeNode.set(Some(Func::from_rc(Rc::new(storeNodeHook))));
    GlobalQueue__storeWrappable.set(Some(Func::from_rc(Rc::new(storeWrappableHook))));
    installShallowView(Func::from_rc(Rc::new(shallowViewOf)));
    if cfg!(feature = "dev") { dev::registerDevStoreSlotWriter(Func::from_rc(Rc::new(devStoreSlotWriter))) }
}
