//! Port of `src/store/optimistic.ts`: optimistic stores on lanes (plan sec. 31, S4; INTERNALS §3/§7, RUL-3; S2: a
//! guess is a patch).
//!
//! No store-side layer, no backup snapshots, no retaining ledger: a user write to an optimistic store is one GUESS per
//! target — the user's draft, carried by the target's guess carrier (`kg`, a `$PATCH` slot node like a hold's), with
//! the keys the draft changed recorded on it. Lanes do the rest on that one node (`optimisticWrite`, the same write
//! `createOptimistic`'s setter makes): the guess shows under the action's hold, a landing beneath it stages as truth
//! and confirms it when equal (A18/A24), the action's settle dissolves it (a revert to the frame it covered, or the
//! landed truth). The committed backing is never touched by a guess; a guess folds nothing (its truth lands through
//! its own batch).
//!
//! Reads find the carrier by key (store.rs `frameOf`: a key the guess changed reads through it, tracked, by core's
//! lane rules — what the lane shows; presence, descriptors and enumeration are the patch frame's). A chained target's
//! committed frame is the inner store's proxy: an unguessed key reads through to the inner store's current frame by
//! construction.
//!
//! Landings (Q-D, plan sec. 31.7): the derive's output is reconciled against the optimistic VIEW — a row the guess
//! added and the server returns with the same key in the same position keeps its proxy (the row target adopts the
//! server object) — and reaches the carrier as a truth frame (store.rs `notifyWrites` → `setSignal` → lanes
//! `laneWrite`), judged over the guess's own keys (`echoes`): confirmed beneath, re-based over an older truth
//! (`_laneRebase`), folded (D-34), or a correction.
//!
//! The carrier's own record (`guess`, `wk`, `del`, `removed`, `borrowed`, `g`, `qs`: fields the TypeScript adds to
//! the slot node) is a [`CarrierRecord`] in a side table keyed by the node ([`recordOf`]); the carrier's comparator
//! (`patchEquals`, whose `this` is the carrier) closes over that record and the target.
//!
//! JS values: `===` on values is [`sameValue`] (objects by identity, whether they came from JS or were made here);
//! property keys compare with [`keyEq`].
//!
//! The module's load (`GlobalQueue._echoes = ..`, `_slotDirty`, `_slotRerun`, `_slotMerge`, `_laneRebase`,
//! `installOptHooks({..})`) is [`install`].
#![allow(non_snake_case, dead_code, unused_variables)]
use crate::core::constants::*;
use crate::core::core::{context, joinPassAt, read as readNode, setSignal, slotSignal, untrack};
use crate::core::dev::{devGuardOptimisticBeforeLoad, devWarnOptimisticWhileLoading};
use crate::core::error::JsError;
use crate::core::graph::link;
use crate::core::guesses::{guessedValueOf, optimisticWrite, pendingGuessOf};
use crate::core::lanes::{readGuesses, setLaneValue};
use crate::core::owner::getObserver;
use crate::core::scheduler::{
    actionDepth, arr, clock, holdNode, insertSubs, joinFuture, laneDirty, merge, passLane, question, resolveTx,
    staleReader, txOf, Mixed, NodePredicate, Tx, GlobalQueue__confirmed, GlobalQueue__echoes, GlobalQueue__laneRebase,
    GlobalQueue__slotDirty, GlobalQueue__slotMerge, GlobalQueue__slotRerun,
};
use crate::core::truth::{covered, latestOf};
use crate::core::types::{EqualsFn, WriteArg, N};
use crate::core::{Global, R};
use crate::store::hooks::{installOptHooks, OptHooks};
use crate::store::projection::{createProjectionInternal, ProjectionFn};
use crate::store::reconcile::reconcileState;
use crate::store::store::{
    cloneRaw, committed, getHasNode, getNode, linkedTo, sameKey, serveKeyValue, storeSetter, targetsEqual, unwrapValue,
};
use crate::store::target::{asTarget, lookupTarget, StoreFamily, StoreTarget, OWNER_KEY};
use crate::store::types::{isWrappable, DraftFn, ProjectionKey, ProjectionOptions, StoreOptions, StoreSetter, PATCH_KEY, TARGET_KEY};
use port::{Array, Descriptor, Func, Key, Map, Obj, Object, PropertyKey, Set, Slot, Thrown, Value, WeakMap};
// (natively: the collector's tracing, implemented below)
#[cfg(not(limonite))]
use port::Trace;
use std::cell::Cell;
use std::rc::Rc;

/// `type KeyFn = (item: any) => any`: a family's row-key function (user code: it can throw); types.rs's
type KeyFn = crate::store::types::KeyFn;

/// A guess carrier's `g`: `undefined` (no structural guess), `null` (a keyed list guess written while the derive asked
/// a new question, #4525), or the arrangement's rows (a JS array)
#[derive(Clone, Default)]
pub enum Arrangement {
    #[default]
    Undefined,
    Null,
    Rows(Object),
}

/// The fields `guessCarrier` puts on a carrier node (`g.guess = true; g.wk = null; ..`) and `notifyOptimisticWrites`
/// fills (`qs`).
#[derive(Default)]
pub struct CarrierRecord {
    /// `guess`: the node is a store's guess carrier (`readersOf`'s test)
    pub guess: Cell<bool>,
    /// `wk`: the keys the guess wrote (`null`: none yet)
    pub wk: Slot<Option<Set<PropertyKey>>>,
    /// `del`: the keys the guess deleted
    pub del: Slot<Option<Set<PropertyKey>>>,
    /// `removed`: a keyed arrangement guess's row keys the re-base takes from the truth (an empty set still marks a
    /// keyed arrangement guess)
    pub removed: Slot<Option<Set<Value>>>,
    /// `borrowed`: keys this guess's frame only carries over from another live guess's carrier (#4784)
    pub borrowed: Slot<Option<Set<PropertyKey>>>,
    /// `g`: the arrangement (rows) of a structural list guess
    pub g: Slot<Arrangement>,
    /// `qs`: the questions of every action that guessed on this carrier (#4874)
    pub qs: Slot<Option<Set<u32>>>,
}

/// `placed`'s entry, `[Transaction, any]`: the guess's lane and the record the placed one replaced
#[derive(Clone)]
pub struct Placed(pub Tx, pub Value);

port::thread_local! {
    /// S2 — a target's guess carriers, one per lane (per action): `$PATCH` slot nodes whose lane value is the user's
    /// draft, the keys it changed recorded (`wk`, `del`; a keyed list's rows as written and removed keys with it).
    /// Oldest first; a carrier that is no lane's is dropped (`sweepOverlaid`). Off the target (a plain store carries
    /// nothing for the optimistic engine).
    static carriers: WeakMap<Obj<StoreTarget>, Array<N>> = WeakMap::new();
    /// The carriers' records (the fields the TypeScript puts on the node itself).
    static records: WeakMap<N, Obj<CarrierRecord>> = WeakMap::new();
    /// An optimistic setter's targets whose staging was set aside (`draft`), restored when the setter's writes become
    /// guesses (`writes`).
    static optStaged: Map<Obj<StoreTarget>, Object> = Map::new();
    /// #4788 (D-33): the keyed diff a returned array is written by is not the user's read (`diffing`).
    static diffing: Cell<bool> = const { Cell::new(false) };
    /// #4812: a record a live guess put in place (a replaced child), with the record it replaced: what the setter
    /// reads under it derives from that guess, however deep.
    static placed: WeakMap<Object, Placed> = WeakMap::new();
    /// The last reader judged (`heldC`) this pass (`heldAt`, the pass's `clock`; `undefined` is `None`) and its
    /// verdict (`heldV`: 0 `undefined`, 1 `true` from `held`, 2 once this pass linked it): a reader's key reads come
    /// in one run, so each does not re-walk its subscribers.
    static heldC: Slot<Option<N>> = const { Slot::new(None) };
    static heldAt: Cell<Option<u32>> = const { Cell::new(None) };
    static heldV: Cell<u32> = const { Cell::new(0) };
    /// Families with a target carrying a lane value — swept at the flush's commit (`sweepOverlaid`): a target whose
    /// carrier is no lane's any more leaves its family's `_overlaid` and drops the carrier. (Not on the read path: a
    /// guess is pending between the setter and the seam, and a read in between must not take the target for clean.)
    static overlaidFamilies: Set<Obj<StoreFamily>> = Set::new();
}
fn carriersMap() -> WeakMap<Obj<StoreTarget>, Array<N>> { carriers.with(|m| m.clone()) }
fn optStagedMap() -> Map<Obj<StoreTarget>, Object> { optStaged.with(|m| m.clone()) }
fn placedMap() -> WeakMap<Object, Placed> { placed.with(|m| m.clone()) }
fn overlaid() -> Set<Obj<StoreFamily>> { overlaidFamilies.with(|s| s.clone()) }

// ---- JS operations the TypeScript writes inline

/// `a === b` on JS values: objects by identity (a JS object may come back as a value from JS or as an `Object` made
/// here), anything else as `===`
pub(crate) fn sameValue(a: &Value, b: &Value) -> bool {
    match (Object::from_value(a), Object::from_value(b)) {
        (Some(x), Some(y)) => x.same(&y),
        (None, None) => a.strict_eq(b),
        _ => false,
    }
}
/// `a === b` on property keys (symbols by identity, strings by text)
pub(crate) fn keyEq(a: &PropertyKey, b: &PropertyKey) -> bool {
    match (a.symbol(), b.symbol()) {
        (Some(x), Some(y)) => x.same(&y),
        (None, None) => a.as_str() == b.as_str(),
        _ => false,
    }
}
/// `Array.isArray(v)`
fn isArray(v: &Value) -> bool { Object::from_value(v).is_some_and(|o| o.is_array()) }
/// `o.length`
fn lengthOf(o: &Object) -> R<usize> { Ok(o.get(&PropertyKey::str("length"))?.to_number() as usize) }
/// `o[i]`
fn at(o: &Object, i: usize) -> R<Value> { o.get(&PropertyKey::index(i as u32)) }
/// `a.push(v)`
fn push(a: &Object, v: Value) -> R<()> { let n = lengthOf(a)?; a.set(&PropertyKey::index(n as u32), v)?; Ok(()) }
/// `v[k]` for a value that may be an object (`undefined` otherwise)
fn getOf(v: &Value, k: &PropertyKey) -> R<Value> { match Object::from_value(v) { Some(o) => o.get(k), None => Ok(Value::undefined()) } }
/// `k in o` for a value that may be an object
fn inOf(k: &PropertyKey, v: &Value) -> R<bool> { match Object::from_value(v) { Some(o) => o.has(k), None => Ok(false) } }
/// `{ ...v }`: own enumerable keys, strings then symbols, in order
fn spread(v: &Object) -> R<Object> {
    let out = Object::new();
    for k in v.own_keys()? {
        let Some(d) = v.get_own_property_descriptor(&k)? else { continue };
        if d.enumerable == Some(false) { continue }
        out.set(&k, v.get(&k)?)?;
    }
    Ok(out)
}
/// `a.slice()`
fn slice(a: &Object) -> R<Object> {
    let out = Object::new_array();
    let n = lengthOf(a)?;
    for i in 0..n { let k = PropertyKey::index(i as u32); if a.has(&k)? { out.set(&k, a.get(&k)?)?; } }
    out.set(&PropertyKey::str("length"), Value::with_eq(n as f64))?;
    Ok(out)
}
/// `[...set]`
fn setVec<T: Key + Clone>(s: &Set<T>) -> Vec<T> { let mut v = Vec::new(); s.for_each(|x| v.push(x)); v }
/// `v?.[$TARGET]`: the target a store proxy answers
fn targetOf(v: &Value) -> R<Option<Obj<StoreTarget>>> {
    match Object::from_value(v) { Some(o) => Ok(asTarget(&o.get(&TARGET_KEY())?)), None => Ok(None) }
}
/// `lookupTarget(v, fam)` for a value that may not be an object (a primitive wraps nothing)
fn lookup(v: &Value, fam: &Obj<StoreFamily>) -> R<Option<Obj<StoreTarget>>> {
    match Object::from_value(v) { Some(o) => lookupTarget(&o, Some(fam)), None => Ok(None) }
}
/// `fam.key` (`undefined` and `null` both `None`)
fn famKey(fam: &Obj<StoreFamily>) -> Option<KeyFn> { fam.key.get().flatten() }
/// a row key as reconcile takes it: the function, or `null` (positional)
fn projKey(k: Option<&KeyFn>) -> ProjectionKey { match k { Some(f) => ProjectionKey::Fn(f.clone()), None => ProjectionKey::Null } }
/// `keyFn(row)`, `undefined` as `None`
fn keyOf(f: &KeyFn, row: &Value) -> R<Option<Value>> { let k = f(row)?; Ok(if k.is_undefined() { None } else { Some(k) }) }
/// `n._x?._transaction`
fn xTx(n: &N) -> Option<Tx> { n._x.get().and_then(|x| x._transaction.get()) }
/// `a === b` on `Option<N>` (`null`/`undefined` alike)
fn sameNode(a: &Option<N>, b: &Option<N>) -> bool {
    match (a, b) { (Some(x), Some(y)) => x.same(y), (None, None) => true, _ => false }
}
/// `n._key === $PATCH`
fn isPatch(n: &N) -> bool { n._key.get().and_then(|k| PropertyKey::from_value(&k)).is_some_and(|k| keyEq(&k, &PATCH_KEY())) }
/// `n._host` as a target
fn hostTarget(n: &N) -> Option<Obj<StoreTarget>> { n._host.get().and_then(|h| asTarget(&h)) }
/// The carrier's record; every node in a target's `kg` has one
fn rec(g: &N) -> Obj<CarrierRecord> { recordOf(g).expect("optimistic.ts: a guess carrier has its record") }
/// `l._parent ?? l`
fn parentOr(l: &Tx) -> Tx { l._parent.get().unwrap_or_else(|| l.clone()) }

/// `hasOwn.call(o, key)` (`Object.prototype.hasOwnProperty`)
fn hasOwn(o: &Object, key: &PropertyKey) -> R<bool> { o.has_own(key) }

/// `INDEX.test(s)`, `INDEX = /^(0|[1-9]\d*)$/`
fn INDEX(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty() && b.iter().all(|c| c.is_ascii_digit()) && (b[0] != b'0' || b.len() == 1)
}
/// `key === "length" || (typeof key === "string" && INDEX.test(key))`
fn indexOrLength(key: &PropertyKey) -> bool { key.as_str().is_some_and(|s| s == "length" || INDEX(&s)) }

/// A carrier's record (`None`: not a guess carrier)
pub fn recordOf(g: &N) -> Option<Obj<CarrierRecord>> { records.with(|m| m.get(g)) }

/// `carriers.get(t) ?? null`
fn kgOf(t: &Obj<StoreTarget>) -> Option<Array<N>> { carriersMap().get(t) }

/// The newest live guess carrier for `key`, if any: a lane's guess, or one a correction re-homed into its hold (HELD)
/// — the screen keeps what it showed until that hold lands (A18 (c)), a member reads the truth beneath; `read()` of
/// the carrier decides. Its record (`wk`, `del`) has the key — or, for a read (`reads`), the key is an index or the
/// length of a keyed list's arrangement guess (`g`): a list reader enters the lane through them. An arrangement guess
/// does not claim a key it only carried over from another live guess's carrier (`borrowed`, #4784). A landing asks
/// without `reads`: a key the guess only carried over is the truth's. (`shape = false`, `reads = true` by default.)
fn guessFor(t: &Obj<StoreTarget>, key: &PropertyKey, shape: bool, reads: bool) -> Option<N> {
    let kg = kgOf(t)?;
    for i in (0..kg.len()).rev() {
        let g = kg.get(i).unwrap();
        if g._config.get() & (CONFIG_OVERRIDE | CONFIG_HELD) == 0 { continue }
        let r = rec(&g);
        if r.wk.with(|w| w.as_ref().is_some_and(|w| w.has(key)))
            || r.del.with(|d| d.as_ref().is_some_and(|d| d.has(key)))
            || (reads
                && !matches!(r.g.get(), Arrangement::Undefined)
                && !r.borrowed.with(|b| b.as_ref().is_some_and(|b| b.has(key)))
                && indexOrLength(key))
        {
            return Some(g);
        }
    }
    None
}
/// The newest live guess carrier (the frame a structural read sees).
fn newestGuess(t: &Obj<StoreTarget>) -> Option<N> {
    let kg = kgOf(t)?;
    for i in (0..kg.len()).rev() {
        let g = kg.get(i).unwrap();
        if g._config.get() & (CONFIG_OVERRIDE | CONFIG_HELD) != 0 { return Some(g) }
    }
    None
}
/// The hold's carrier of a truth staged beneath the screen: the container node while a transaction holds its staging
/// (a landing adopted under an action), else null. A guess made over it carries that truth beneath.
fn heldCarrier(t: &Obj<StoreTarget>) -> Option<N> {
    let k = t.k.get()?;
    if k._config.get() & CONFIG_HELD != 0 && k._pendingValue.with(|p| p.is_some()) { Some(k) } else { None }
}
/// A guessed key's value from the carrier's frame.
fn carrierValue(frame: &Object, key: &PropertyKey) -> R<Value> {
    if hasOwn(frame, key)? || key.as_str().as_deref() != Some("__proto__") { frame.get(key) } else { Ok(Value::undefined()) }
}

/// The view the setter composes on (`writer`): the committed frame — a chained backing resolved through the inner
/// store's — with the lane's value and the tick's own guess over it; `plain`: the committed frame alone (the
/// comparator's world).
fn writerBacking(t: &Obj<StoreTarget>, plain: bool) -> R<Object> {
    let base = committed(t);
    let inner = asTarget(&base.get(&TARGET_KEY())?);
    let src = match inner { None => base, Some(inner) => writerBacking(&inner, plain)? };
    if plain { Ok(src) } else { guessView(t, &src, true) }
}
/// `src` with the target's guess over it: the carrier's unflushed guess or lane value when it carries one, else `src`
/// itself.
pub fn guessView(t: &Obj<StoreTarget>, src: &Object, writer: bool) -> R<Object> {
    if let Some(kg) = kgOf(t) {
        for i in (0..kg.len()).rev() {
            let g = kg.get(i).unwrap();
            if writer {
                // The writer composes on the screen with the tick's own guesses: the unflushed guess, the lane's
                // value, a corrected guess's screen until its hold lands (D-34, D-37 — never the truth beneath it).
                if let Some(v) = writerFrame(&g) {
                    if let Some(v) = Object::from_value(&v) { return ownedKeys(t, &g, &kg, &v) }
                }
            } else if g._config.get() & (CONFIG_OVERRIDE | CONFIG_HELD) != 0 {
                // A snapshot, `deep()`, a reconcile's key matching: the carrier as core reads it for this reader (the
                // lane's world, the screen, the truth beneath — the same frame the per-key reads compose).
                let v = untrack(|| readNode(&g), None)?;
                if let Some(v) = Object::from_value(&v) { return Ok(v) }
            }
        }
    }
    Ok(src.clone())
}

/// A carrier's frame as the writer sees it: the unflushed guess or the lane's value, a corrected guess's screen until
/// its hold lands (D-34). `None`: NOT_PENDING.
fn writerFrame(g: &N) -> Option<Value> {
    if g._config.get() & CONFIG_OVERRIDE != 0 || pendingGuessOf(g).is_some() {
        return Some(guessedValueOf(g));
    }
    if g._config.get() & CONFIG_HELD != 0 { Some(g._value.get()) } else { None }
}
/// The newest carrier's frame with each key another carrier owns taken from that carrier, as a read of the key finds
/// it (`guessFor`): the newest frame only copied those keys when it was written, and an older carrier a later guess
/// on the same key went to has moved on since (#4988). A list's frame is its arrangement, taken whole.
fn ownedKeys(t: &Obj<StoreTarget>, g: &N, kg: &Array<N>, v: &Object) -> R<Object> {
    let mut out = v.clone();
    if !v.is_array() {
        for j in 0..kg.len() {
            let o = kg.get(j).unwrap();
            if o.same(g) { continue }
            let Some(wk) = rec(&o).wk.get() else { continue };
            for key in setVec(&wk) {
                if !guessFor(t, &key, false, false).is_some_and(|c| c.same(&o)) { continue }
                let Some(f) = writerFrame(&o) else { continue };
                let fk = getOf(&f, &key)?;
                if !sameValue(&fk, &out.get(&key)?) {
                    if out.same(v) { out = spread(v)? }
                    out.set(&key, fk)?;
                }
            }
        }
    }
    Ok(out)
}

/// The user's draft on an optimistic family: a clone of the view the user saw (#3665). A staging already on the target
/// (a landing adopted this flush) is set aside for the setter's duration: the guess goes over it, it stays the truth
/// beneath.
fn optimisticDraft(t: &Obj<StoreTarget>) -> R<Object> {
    if let Some(pb) = t.pb.get() { optStagedMap().set(t.clone(), pb) }
    cloneRaw(&writerBacking(t, false)?, t)
}

/// The target's guess carrier, made at the first guess: its committed value the frame the guess is shown over. Its
/// comparator judges a truth against the guess over the keys the guess changed (`echoes`: the server's echo of a
/// guessed row is a new object with the same contents, #3898).
fn guessCarrier(t: &Obj<StoreTarget>, keys: Option<&Set<PropertyKey>>) -> R<N> {
    let kg = match kgOf(t) { Some(kg) => kg, None => { let kg = Array::new(); carriersMap().set(t.clone(), kg.clone()); kg } };
    // The carrier a guess goes on: one with a guess still unflushed (this flush's: one lane), or a live one whose
    // record shares a key (two suggestions for one slot entangle their frames, A34 (1) — as the one leaf node did);
    // else a new one — another action's guess of other keys is its own lane's. A corrected guess whose screen stays
    // until its hold lands (D-34) counts for its keys: the setter composed on that screen, and the guess over it ends
    // with that hold (#4869) — a new carrier over the committed frame would drop a write back to it as no change.
    for i in (0..kg.len()).rev() {
        let g = kg.get(i).unwrap();
        let live = g._config.get() & (CONFIG_OVERRIDE | CONFIG_GUESS) != 0;
        if !live && pendingGuessOf(&g).is_none() && !(g._config.get() & CONFIG_HELD != 0 && keys.is_some()) { continue }
        if pendingGuessOf(&g).is_some() || (live && keys.is_none()) { return Ok(entangle(t, &g, keys)) }
        let r = rec(&g);
        if let (Some(wk), Some(keys)) = (r.wk.get(), keys) {
            let del = r.del.get();
            for key in setVec(keys) {
                if wk.has(&key) || del.as_ref().is_some_and(|d| d.has(&key)) { return Ok(g) }
            }
        }
    }
    let record = Obj::new(CarrierRecord::default());
    // traced: the target it carries holds the carrier (natively the collector must see the edge)
    let equals: EqualsFn = Func::traced((record.clone(), t.clone()), |(r, t): &(Obj<CarrierRecord>, Obj<StoreTarget>), a: &Value, b: &Value| patchEquals(r, t, a, b));
    let g = slotSignal(committed(t).to_value(), equals, Value::keyed(t.clone()), PATCH_KEY().to_value(), false);
    records.with(|m| m.set(g.clone(), record.clone()));
    // OBSERVE: nameCarrier(g, t) (the carrier's attribution name and location)
    // Written over a held truth (a landing the target's hold keeps beneath the screen): that truth is the one beneath
    // the guess, judged at the body's end (A18, #3330) — as it was the leaf's staging.
    if let Some(p) = heldCarrier(t) {
        g._pendingValue.set(p._pendingValue.get());
        holdNode(&g, &txOf(&p));
    }
    record.guess.set(true);
    record.wk.set(None);
    record.del.set(None);
    record.removed.set(None);
    record.borrowed.set(None);
    record.g.set(Arrangement::Undefined);
    kg.push(g.clone());
    Ok(g)
}
/// This flush's carrier writes a key another action's live guess holds: two suggestions for one slot, and their frames
/// entangle (A34 (1)) — as the one leaf node's lanes merged at the seam (`applyGuesses`): an unapplied carrier is held
/// on that guess's frame, so its lane is born under it; an applied one's frame merges now.
fn entangle(t: &Obj<StoreTarget>, g: &N, keys: Option<&Set<PropertyKey>>) -> N {
    if let Some(keys) = keys {
        let kg = kgOf(t).unwrap();
        let keys = setVec(keys);
        for j in 0..kg.len() {
            let o = kg.get(j).unwrap();
            if o.same(g) || o._config.get() & CONFIG_OVERRIDE == 0 { continue }
            let r = rec(&o);
            let Some(wk) = r.wk.get() else { continue };
            let del = r.del.get();
            for key in &keys {
                if wk.has(key) || del.as_ref().is_some_and(|d| d.has(key)) {
                    let holder = resolveTx(&txOf(&o)._parent.get().unwrap());
                    if g._config.get() & CONFIG_OVERRIDE != 0 { merge(&resolveTx(&txOf(g)._parent.get().unwrap()), &holder) }
                    else if g._config.get() & CONFIG_HELD == 0 { holdNode(g, &holder) }
                    break;
                }
            }
        }
    }
    g.clone()
}
/// The derive's open question is a re-ask of the same one (D-34 ¶3): its own `refresh()`, or every source it waits on
/// re-asked (`refresh(list)` ahead of a sync derive over `list`, #4724) — an input re-asked is not an input changed. A
/// guess written over it stands in for the flight (A17).
fn reasked(d: &N) -> bool {
    let reask = |n: &N| n._flags.get() & REACTIVE_REASK != 0 || n._x.get().is_some_and(|x| x._reask.get());
    if reask(d) { return true }
    let Some(ps) = d._x.get().and_then(|x| x._pendingSources.get()) else { return false };
    if ps.size() == 0 { return false }
    for s in setVec(&ps) { if s.same(d) || !reask(&s) { return false } }
    true
}
/// A carrier's comparator (`this`: the carrier, here its record and target).
fn patchEquals(this: &Obj<CarrierRecord>, host: &Obj<StoreTarget>, a: &Value, b: &Value) -> R<bool> {
    if sameValue(a, b) { return Ok(true) }
    let (Some(mut a), Some(mut b)) = (Object::from_value(a), Object::from_value(b)) else { return Ok(false) };
    // A chained backing (a proxy) is judged as the inner store's committed frame: the proxy would serve the inner's
    // staging, and a guess equal to that staging is still a guess over the committed world.
    if let Some(at) = asTarget(&a.get(&TARGET_KEY())?) { a = writerBacking(&at, true)? }
    if let Some(bt) = asTarget(&b.get(&TARGET_KEY())?) { b = writerBacking(&bt, true)? }
    let fam = host._fam.get().expect("optimistic.ts: an optimistic target has a family");
    // A structural guess (a list's, the only kind that records `g`): the arrangement, rows by identity or key, as the
    // container judged it.
    if !matches!(this.g.get(), Arrangement::Undefined) {
        let n = lengthOf(&a)?;
        if n != lengthOf(&b)? { return Ok(false) }
        for i in 0..n {
            let k = PropertyKey::index(i as u32);
            if !a.has_own(&k)? { continue }
            if !rowSame(&a.get(&k)?, &b.get(&k)?, &fam)? { return Ok(false) }
        }
    }
    // Each key the guess changed, by content: the same object, or the server's echo of a guessed one — a new object
    // with the same contents (#3898). A row the adoption paired by key with a guessed one is not thereby its equal:
    // the leaves judged the content, so does the carrier.
    if let Some(wk) = this.wk.get() {
        for key in setVec(&wk) {
            if a.has(&key)? != b.has(&key)? { return Ok(false) }
            if !GlobalQueue_echoes(&a.get(&key)?, &b.get(&key)?)? { return Ok(false) }
        }
    }
    if let Some(del) = this.del.get() {
        for key in setVec(&del) { if a.has(&key)? != b.has(&key)? { return Ok(false) } }
    }
    Ok(true)
}

/// A keyed arrangement guess carries another guess's row verbatim when the setter returned the view's row unchanged:
/// the frame holds the view's row object (the `echoes` normalization), and the row target — not the frame copy —
/// decides the row's contents, so the arrangement read serves this frame's copy instead of falling through to the
/// lender. Falling through re-links the reader to the lender's carrier, which loses the notification that carries the
/// new arrangement to the DOM (#4724). Primitives always borrow: the lender may rewrite the value, and this frame's
/// copy would go stale (#4784).
fn carriedVerbatim(t: &Obj<StoreTarget>, old: &Object, pb: &Object, key: &PropertyKey) -> R<bool> {
    if !key.as_str().is_some_and(|s| INDEX(&s)) { return Ok(false) }
    if t._fam.get().and_then(|f| famKey(&f)).is_none() { return Ok(false) }
    let row = unwrapValue(&pb.get(key)?)?;
    Ok(isWrappable(&row)? && sameValue(&row, &old.get(key)?))
}

/// The setter's exit on an optimistic family: the draft `pb` becomes the target's guess (its changed, deleted and
/// borrowed keys recorded on the carrier); returns the staging the draft set aside (`null`: `None`).
pub fn notifyOptimisticWrites(t: &Obj<StoreTarget>, pb: &Object) -> R<Option<Object>> {
    // The view the user saw: the committed frame (a staging adopted eagerly is not it) with the lane's value and the
    // tick's own guess over it.
    let old = writerBacking(t, false)?;
    let isArr = pb.is_array();
    let inner: Option<Object> = if t.ch.get() { Some(t.v.get()) } else { None };
    let changed: Set<PropertyKey> = Set::new();
    let mut del: Option<Set<PropertyKey>> = None;
    let (mut structural, mut shape) = (false, false);
    let owner = OWNER_KEY();
    for key in pb.own_keys()? {
        if keyEq(&key, &owner) { continue }
        let nv = unwrapValue(&pb.get(&key)?)?;
        if !old.has(&key)? {
            changed.add(key.clone());
            structural = true;
            shape = true;
        } else {
            let previous = old.get(&key)?;
            // A chained draft holds the inner store's raws: the inner's own frame.
            let ov = unwrapValue(if inner.is_some() && previous.truthy() { &previous } else { &previous })?;
            // A row the setter carried over is not a write (#4724, the point of write): the draft's rows are clones
            // of the view's, so a carried row is a new object with the view's contents — the same row, as the server's
            // echo of a guessed one is (`echoes`, #3898).
            if !sameValue(&ov, &nv) && !targetsEqual(&ov, &nv)? {
                if isArr && echoes(&ov, &nv)? {
                    // The frame carries the row the view showed, not the draft's clone of it: the same object wraps
                    // as the same proxy (a list keeps its row identities across a structural guess,
                    // deep-chained-view).
                    pb.set(&key, previous)?;
                } else {
                    changed.add(key.clone());
                    if isArr { structural = true }
                }
            }
        }
    }
    for key in old.own_keys()? {
        if keyEq(&key, &owner) || pb.has(&key)? { continue }
        del.get_or_insert_with(Set::new).add(key);
        structural = true;
        shape = true;
    }
    let staged = optStagedMap().get(t);
    if staged.is_some() { optStagedMap().delete(t); }
    if changed.size() == 0 && del.is_none() { return Ok(staged) }
    let keys = match &del {
        None => changed.clone(),
        Some(d) => { let all = Set::new(); for k in setVec(&changed) { all.add(k) } for k in setVec(d) { all.add(k) } all }
    };
    let g = guessCarrier(t, Some(&keys))?;
    let r = rec(&g);
    // The questions of every action that guessed on this carrier: same-slot guesses share it (D-33), and its `_q` is
    // only the newest's (#4874).
    match r.qs.get() { Some(qs) => qs.add(question.get()), None => { let qs = Set::new(); qs.add(question.get()); r.qs.set(Some(qs)) } }
    // The record accumulates across a lane's writes to the same target.
    match r.wk.get() { None => r.wk.set(Some(changed.clone())), Some(wk) => for key in setVec(&changed) { wk.add(key) } }
    if let Some(del) = &del {
        match r.del.get() { None => r.del.set(Some(del.clone())), Some(d) => for key in setVec(del) { d.add(key) } }
    }
    // The keys this guess's frame only carries over from another live guess's carrier (#4784): the draft was composed
    // on the view, so its frame holds the other guess's values at keys this guess did not itself write. The
    // arrangement read falls through on those keys — to the lender's carrier while it lives, to the truth once it
    // dissolves — instead of serving this frame's copy of the expired guess. A row the setter carried over verbatim
    // is not borrowed (`carriedVerbatim`): the row target decides its contents, and falling through would lose the
    // DOM notification (#4724). The record accumulates across a lane's writes, like `wk`. Not a guess that changed
    // the keys or the length: it writes the list itself, the slot the other structural guesses write, so they
    // entangle and its frame holds until they all settle (D-33).
    let kg = kgOf(t);
    if let Some(kg) = &kg {
        if kg.len() > 1 && !shape && !changed.has(&PropertyKey::str("length")) {
            for j in 0..kg.len() {
                let o = kg.get(j).unwrap();
                if o.same(&g) { continue }
                let live = o._config.get() & (CONFIG_OVERRIDE | CONFIG_GUESS | CONFIG_HELD) != 0 || pendingGuessOf(&o).is_some();
                if !live { continue }
                let ro = rec(&o);
                for set in [ro.wk.get(), ro.del.get()].into_iter().flatten() {
                    for key in setVec(&set) {
                        if !changed.has(&key) && !del.as_ref().is_some_and(|d| d.has(&key)) && !carriedVerbatim(t, &old, pb, &key)? {
                            match r.borrowed.get() { Some(b) => b.add(key), None => { let b = Set::new(); b.add(key); r.borrowed.set(Some(b)) } }
                        }
                    }
                }
            }
        }
    }
    if structural && isArr {
        let fam = t._fam.get().unwrap();
        let rows = Object::new_array();
        let n = lengthOf(pb)?;
        for i in 0..n {
            let k = PropertyKey::index(i as u32);
            if pb.has_own(&k)? { rows.set(&k, arrangementRow(&fam, &pb.get(&k)?)?)?; }
        }
        rows.set(&PropertyKey::str("length"), Value::with_eq(n as f64))?;
        // The keys of the view the setter saw that are not the guess's own rows, which a re-base over another truth
        // takes from that truth (`_laneRebase`): the rows the setter removed, which it never brings back, and the rows
        // it only carried over from the truth beneath (the committed row itself), which the new truth decides. Rows it
        // added, or carried from another action's guess, are the guesses' own: their landings judge them. A set
        // (empty or not) marks a keyed arrangement guess (`fold`).
        let mut removed: Option<Set<Value>> = None;
        if let Some(keyFn) = famKey(&fam) {
            let rm: Set<Value> = Set::new();
            let kept: Set<Value> = Set::new();
            let base = committed(t);
            let truth: Set<Object> = Set::new();
            let bn = lengthOf(&base)?;
            for i in 0..bn { if let Some(o) = Object::from_value(&at(&base, i)?) { truth.add(o) } }
            for i in 0..n {
                let row = at(&rows, i)?;
                let k = if isWrappable(&row)? { keyOf(&keyFn, &row)? } else { None };
                if let Some(k) = k { kept.add(k) }
            }
            // The view's rows, then the truth's: a truth row the view lacked was removed by another action's guess,
            // whose landing judges it — a re-base never brings it back beside that guess (F-11, #4656).
            let on = lengthOf(&old)?;
            for i in 0..on + bn {
                let raw = if i < on { at(&old, i)? } else { at(&base, i - on)? };
                let r = unwrapValue(&raw)?;
                let k = if isWrappable(&r)? { keyOf(&keyFn, &r)? } else { None };
                if let Some(k) = k {
                    let inTruth = Object::from_value(&r).is_some_and(|o| truth.has(&o));
                    if !kept.has(&k) || (i < on && inTruth) { rm.add(k) }
                }
            }
            removed = Some(rm);
        }
        r.removed.set(removed.clone());
        r.g.set(Arrangement::Rows(rows));
        // Written while the derive asks a new question (an input changed, not a `refresh()`): the guess's base answers
        // the old one, so the rows it only carried over are that answer's — the new answer re-bases it like an older
        // truth instead of folding beneath it (`_laneRebase`, F-1, #4525). A refresh's flight already up (`_reask`,
        // the pass consumed the flag) asks nothing new either (D-34 ¶3, #4656).
        if let Some(d) = fam.node.get() {
            if removed.is_some() && d._statusFlags.get() & STATUS_PENDING != 0 && !reasked(&d) { r.g.set(Arrangement::Null) }
        }
    }
    // By value: the draft is the guess as written (a function leaf is a value, not an updater, #3017).
    optimisticWrite(&g, WriteArg::Value(pb.to_value()))?;
    if let Some(dk) = t.dk.get() { optimisticWrite(&dk, WriteArg::Value(Object::new().to_value()))?; }
    markOverlaid(t);
    Ok(staged)
}

/// A row of an arrangement (`this`: the family, as `rows.map(arrangementRow, fam)`). A borrowed row must keep
/// following its source through a re-base: unwrapping a foreign proxy here would retain its old backing after that
/// source adopts a new answer (#4931). Local rows still use the family's raw identity.
fn arrangementRow(fam: &Obj<StoreFamily>, row: &Value) -> R<Value> {
    let own = targetOf(row)?.is_some_and(|t| t._fam.get().is_some_and(|f| f.same(fam)));
    if !own { Ok(row.clone()) } else { unwrapValue(row) }
}

/// Two rows of a keyed list's arrangement, by identity — by key when the family has one.
fn rowSame(a: &Value, b: &Value, fam: &Obj<StoreFamily>) -> R<bool> {
    if sameValue(a, b) || targetsEqual(a, b)? { return Ok(true) }
    let Some(keyFn) = famKey(fam) else { return Ok(false) };
    if !isWrappable(a)? || !isWrappable(b)? { return Ok(false) }
    // A row the store already serves is its proxy's row: a reader (a list) holds that proxy, so another object at the
    // index is another row, by key or contents alike — a guess's fresh object wraps a new proxy. A landing's object
    // has been adopted by the row it pairs with, so it serves that row's proxy. Only rows no proxy serves yet pair by
    // key, keyless rows by position — reconcile's fallback (#3898).
    let a = unwrapValue(a)?;
    let b = unwrapValue(b)?;
    let ta = lookup(&a, fam)?;
    let tb = lookup(&b, fam)?;
    if ta.is_some() || tb.is_some() { return Ok(matches!((&ta, &tb), (Some(x), Some(y)) if x.same(y))) }
    // (Two keyless rows: `undefined` is the same key.)
    Ok(sameKey(&keyFn(&a)?, &keyFn(&b)?))
}

/// Whether reconcile would write anything into `a` from `b`: wrappable pairs descend, leaves compare as its writes do.
/// A key mismatch is a replacement, which a content difference already says. Plain data — the server's echo of a
/// guessed row is a new object with the same contents.
fn echoes(a: &Value, b: &Value) -> R<bool> { echoesAt(a, b, 0) }
/// `echoes`' recursion. A cycle overflows JS's stack (a `RangeError` that `GlobalQueue._echoes` catches); a native
/// stack overflow aborts instead, so the depth is bounded and its excess thrown, as JS would.
fn echoesAt(a: &Value, b: &Value, depth: u32) -> R<bool> {
    if depth > 2000 { return Err(Thrown::new(JsError("Maximum call stack size exceeded".into()))) }
    if sameValue(a, b) { return Ok(true) }
    if !isWrappable(a)? || !isWrappable(b)? { return Ok(false) }
    let a = Object::from_value(&unwrapValue(a)?).unwrap();
    let b = Object::from_value(&unwrapValue(b)?).unwrap();
    let ak = a.keys()?;
    if a.is_array() != b.is_array() || ak.len() != b.keys()?.len() { return Ok(false) }
    for k in ak {
        if !hasOwn(&b, &k)? || !echoesAt(&a.get(&k)?, &b.get(&k)?, depth + 1)? { return Ok(false) }
    }
    Ok(true)
}
/// `GlobalQueue._echoes`: a cycle (a row that references itself) is not plain data: no match, so the landing stays a
/// correction.
fn GlobalQueue_echoes(a: &Value, b: &Value) -> R<bool> {
    match echoes(a, b) { Ok(v) => Ok(v), Err(_) => Ok(false) }
}

/// Write `incoming` into the draft `draft` (a store proxy inside a user's setter): arrays match rows by key (position
/// when unkeyed) and recurse into the matched row's draft; objects recurse into a wrappable pair, assign otherwise; keys
/// `incoming` lacks are deleted.
fn reconcileDraft(draft: &Object, incoming: &Object, keyFn: Option<&KeyFn>) -> R<()> {
    let length = PropertyKey::str("length");
    if incoming.is_array() {
        let n = lengthOf(draft)?;
        let prev: Vec<Value> = (0..n).map(|i| at(draft, i)).collect::<R<_>>()?;
        let mut byKey: Option<Map<Value, Value>> = None;
        if let Some(keyFn) = keyFn {
            let m = Map::new();
            for p in &prev {
                let raw = unwrapValue(p)?;
                if !isWrappable(&raw)? { continue }
                if let Some(k) = keyOf(keyFn, &raw)? { if !m.has(&k) { m.set(k, p.clone()) } }
            }
            byKey = Some(m);
        }
        let inLen = lengthOf(incoming)?;
        for i in 0..inLen {
            let nv = at(incoming, i)?;
            let mut matched: Option<Value> = None;
            if isWrappable(&nv)? {
                if let Some(byKey) = &byKey {
                    if let Some(k) = keyOf(keyFn.unwrap(), &nv)? { matched = byKey.get(&k) }
                } else if i < n && isWrappable(&unwrapValue(&prev[i])?)? { matched = Some(prev[i].clone()) }
            }
            let ik = PropertyKey::index(i as u32);
            match matched.filter(|m| !m.is_undefined()) {
                Some(m) => {
                    if !sameValue(&unwrapValue(&m)?, &nv) {
                        reconcileDraft(&Object::from_value(&m).unwrap(), &Object::from_value(&nv).unwrap(), keyFn)?;
                    }
                    if !sameValue(&draft.get(&ik)?, &m) { draft.set(&ik, m)?; }
                }
                None => if !sameValue(&unwrapValue(&draft.get(&ik)?)?, &nv) { draft.set(&ik, nv)?; },
            }
        }
        if lengthOf(draft)? != inLen { draft.set(&length, Value::with_eq(inLen as f64))?; }
        return Ok(());
    }
    for k in incoming.keys()? {
        let nv = incoming.get(&k)?;
        let cur = draft.get(&k)?;
        let curRaw = unwrapValue(&cur)?;
        let pair = isWrappable(&nv)? && isWrappable(&curRaw)? && isArray(&nv) == isArray(&curRaw) && match keyFn {
            None => true,
            Some(f) => isArray(&nv) || sameKey(&f(&nv)?, &f(&curRaw)?),
        };
        if pair {
            if !sameValue(&curRaw, &nv) {
                reconcileDraft(&Object::from_value(&cur).unwrap(), &Object::from_value(&nv).unwrap(), keyFn)?;
            }
        } else if !sameValue(&curRaw, &nv) { draft.set(&k, nv)?; }
    }
    for k in draft.keys()? { if !incoming.has(&k)? { draft.delete(&k)?; } }
    Ok(())
}

/// The nodes the readers of a guess carrier's keys link: the leaves and presence nodes of the keys it changed, and the
/// container. (Core asks, scheduler `laneDirty`: the lane dirtied the target's guess carrier — its readers are the
/// readers of the leaves of the keys the guess changed — dirtied as the lane's work, with the presence nodes and the
/// container, for a structural guess.)
fn readersOf(n: &N, f: &dyn Fn(&N)) {
    if !isPatch(n) { return }
    let Some(r) = recordOf(n).filter(|r| r.guess.get()) else { return };
    let t = hostTarget(n).unwrap();
    let each = |keys: &Set<PropertyKey>| {
        for key in setVec(keys) {
            if let Some(leaf) = t.n.get().and_then(|m| m.get(&key)) { if leaf._subs.with(|s| s.is_some()) { f(&leaf) } }
            if let Some(has) = t.h.get().and_then(|m| m.get(&key)) { if has._subs.with(|s| s.is_some()) { f(&has) } }
        }
    };
    if let Some(wk) = r.wk.get() { each(&wk) }
    if let Some(del) = r.del.get() { each(&del) }
    if let Some(k) = t.k.get() { if k._subs.with(|s| s.is_some()) { f(&k) } }
}
/// `GlobalQueue._slotDirty`: the lane dirtied the target's guess carrier — its keys' readers are dirtied as the lane's
/// work (`laneDirty`).
fn GlobalQueue_slotDirty(n: &N, l: &Tx) { readersOf(n, &|node| laneDirty(node, l)) }
/// `GlobalQueue._slotRerun` (lanes `rerun`): a guess coming back at a landing re-derives the carrier's readers there —
/// the readers of its keys' leaves.
fn GlobalQueue_slotRerun(n: &N, t: &Tx) {
    readersOf(n, &|node| {
        let mut s = node._subs.get();
        while let Some(l) = s { staleReader(&l._sub, t); s = l._nextSub.get() }
    })
}
/// `GlobalQueue._slotMerge` (guesses.rs `guessWrite`): the family's derive, re-asking in a lane of another hold than
/// the one that guessed this target, writes it. The two holds merge: the re-ask is their question, and its lane
/// reveals with them (D-33, D-34).
fn GlobalQueue_slotMerge(n: &N) {
    let d = hostTarget(n).and_then(|t| t._fam.get()).and_then(|f| f.node.get()).and_then(|d| xTx(&d));
    let g = txOf(n);
    let Some(d) = d.filter(|d| d._lane.get()) else { return };
    if sameAction(&d, &g) { return }
    let h = resolveTx(&g._parent.get().unwrap());
    merge(&resolveTx(&d._parent.get().unwrap()), &h);
    d.over.set(Some(resolveTx(&h)));
    d._held.set(true);
}
/// `GlobalQueue._laneRebase` (Q-D, plan sec. 39): an OLDER question's truth landed beneath a guess (`laneWrite` held it
/// — another action's landing is not this guess's answer). The guess's edit is re-based over it: the truth frame with
/// the guess's own keys over it; a keyed list's order from the guess, rows from the truth by key (a guessed row the
/// truth has is the truth's object — the row target adopted it, its proxy survives), rows the guess added — or carried
/// from another action's guess — kept (their landings judge them), truth rows the guess lacks appended unless it
/// removed them. A row the guess only carried over from the truth it was written on is that truth's, not the guess's:
/// the new truth decides it (F-1, D-35, #4482; `removed`). Unkeyed lists compose positionally — the guess stands as
/// written (the documented residue). A current truth re-bases, the same way, a guess written while its question was
/// being asked (`g` null, #4525). True: the lane holds the landing (`laneWrite`).
fn GlobalQueue_laneRebase(el: &N, truth: &Value, older: bool) -> R<bool> {
    // Not a store's: the lane judges the write (`supersede`).
    let Some(t) = hostTarget(el) else { return Ok(false) };
    if !isPatch(el) {
        // The deep witness's guess: a bump beneath a shown keyed arrangement guess folds that lane (D-34), else the
        // lane judges it.
        if older { return Ok(true) }
        let mut found: Option<N> = None;
        if let Some(kg) = kgOf(&t) {
            for j in 0..kg.len() {
                let c = kg.get(j).unwrap();
                if c._config.get() & CONFIG_OVERRIDE != 0 && rec(&c).removed.with(|r| r.is_some()) { found = Some(c); break }
            }
        }
        return match found { Some(g) if !matches!(rec(&g).g.get(), Arrangement::Null) => fold(&g, truth), _ => Ok(false) };
    }
    let guess = latestOf(el).unwrap_or_default();
    let r = rec(el);
    // A current truth: folded beneath a shown keyed arrangement guess (D-34). Not folded (an object's guess, a lane
    // that has not shown): held beneath the guess for the hold's end, as a leaf's landing was — the screen keeps the
    // guess until the commit (D-34; #4690, the outside re-ask).
    if !older && !matches!(r.g.get(), Arrangement::Null) { return fold(el, truth) }
    // The truth of an action whose own guess is on this carrier, entangled with a later one's (same slot, D-33): the
    // hold's own staging, beneath the guess until the hold commits — none of it shows before (#4874).
    if older && r.qs.with(|q| q.as_ref().is_some_and(|q| q.has(&question.get()))) { return Ok(true) }
    // The truth answers another carrier's guess (`by`, its rows): the rows this guess carried over from that guess are
    // judged by it — its own landing — so a placeholder it added never shows beside the row its answer wrote (#4897).
    // Entangled with this guess's hold (an action that read that guess, D-33, #4788), that truth is the hold's own
    // staging, as a same-carrier one above: none of it shows before the hold commits.
    let mut by: Option<Arrangement> = None;
    if older {
        let kg = kgOf(&t).unwrap();
        for j in 0..kg.len() {
            let o = kg.get(j).unwrap();
            if o.same(el) || !rec(&o).qs.with(|q| q.as_ref().is_some_and(|q| q.has(&question.get()))) { continue }
            if sameAction(&txOf(&o), &txOf(el)) { return Ok(true) }
            by = Some(rec(&o).g.get());
        }
    }
    // An older question's truth, or the #4525 re-base: the guess's edit over it.
    let (Some(truth), Some(guess)) = (Object::from_value(truth).filter(|o| o.is_array()), Object::from_value(&guess).filter(|o| o.is_array())) else {
        return Ok(true);
    };
    let fam = t._fam.get();
    let Some(keyFn) = fam.as_ref().and_then(famKey) else { return Ok(false) };
    let fam = fam.unwrap();
    let byKey: Map<Value, Value> = Map::new();
    let tn = lengthOf(&truth)?;
    for i in 0..tn {
        let row = at(&truth, i)?;
        let k = if isWrappable(&row)? { keyOf(&keyFn, &row)? } else { None };
        if let Some(k) = k { if !byKey.has(&k) { byKey.set(k, row) } }
    }
    let used: Set<Value> = Set::new();
    let removed: Set<Value> = r.removed.get().unwrap_or_default();
    let rows = Object::new_array();
    // From the guess as written, not an earlier re-base's composition: a derive's landing writes key by key, and a
    // truth row one partial write showed must not stay appended once the landing drops it (#4441). The #4525 re-base
    // (`g` null): the lane's rows are the new question's answer now; its work reads that question's hold as the
    // hold's own flush does (core.rs `frameRead`, F-1, #4536).
    if matches!(r.g.get(), Arrangement::Null) {
        // (`_x!._transaction!` are type assertions: an unheld derive's `_transaction` assigns `undefined`)
        txOf(el).over.set(fam.node.get().and_then(|d| xTx(&d)));
    }
    let guessed = match r.g.get() {
        Arrangement::Rows(g) => g,
        _ => {
            let g = Object::new_array();
            let gn = lengthOf(&guess)?;
            for i in 0..gn {
                let k = PropertyKey::index(i as u32);
                if guess.has_own(&k)? { g.set(&k, arrangementRow(&fam, &guess.get(&k)?)?)?; }
            }
            g.set(&PropertyKey::str("length"), Value::with_eq(gn as f64))?;
            r.g.set(Arrangement::Rows(g.clone()));
            g
        }
    };
    let byRows: Option<Object> = match &by { Some(Arrangement::Rows(o)) => Some(o.clone()), _ => None };
    let inBy = |g: &Value| -> R<bool> {
        let Some(b) = &byRows else { return Ok(false) };
        for i in 0..lengthOf(b)? { if sameValue(&at(b, i)?, g) { return Ok(true) } }
        Ok(false)
    };
    for i in 0..lengthOf(&guessed)? {
        let g = at(&guessed, i)?;
        let k = if isWrappable(&g)? { keyOf(&keyFn, &g)? } else { None };
        let tr = match &k { Some(k) => byKey.get(k), None => None };
        if let Some(tr) = tr {
            // The truth's row under the guessed one's key: the guessed row's target adopts it (the same proxy from
            // here; its leaves tell its readers what changed), as the derive's draft pairs new rows under guessed ones
            // (`pairRows`).
            let gt = if isWrappable(&g)? { lookup(&unwrapValue(&g)?, &fam)? } else { None };
            if let Some(gt) = gt {
                if lookup(&tr, &fam)?.is_none() {
                    reconcileState(&tr, &gt.px.get().unwrap().to_value(), &ProjectionKey::Fn(keyFn.clone()), true)?;
                }
            }
            push(&rows, tr)?;
            used.add(k.unwrap());
        } else if !removed.has(&k.clone().unwrap_or_default()) && !inBy(&g)? {
            push(&rows, g)?;
        }
    }
    for i in 0..tn {
        let row = at(&truth, i)?;
        let k = if isWrappable(&row)? { keyOf(&keyFn, &row)? } else { None };
        if let Some(k) = k { if !used.has(&k) && !removed.has(&k) { push(&rows, row)? } }
    }
    // Every index of the composition is the guess's from here (a new row at an index, the length): the record covers
    // the frame.
    let wk = match r.wk.get() { Some(w) => w, None => { let w = Set::new(); r.wk.set(Some(w.clone())); w } };
    let n = lengthOf(&rows)?.max(lengthOf(&guess)?).max(lengthOf(&committed(&t))?);
    for i in 0..n { wk.add(PropertyKey::index(i as u32)) }
    wk.add(PropertyKey::str("length"));
    let l = txOf(el);
    setLaneValue(el, &l, rows.to_value(), false);
    // The composition changed what the lane shows (a truth row's content under a guessed key, a row appended): the
    // carrier's readers re-derive as the lane's work (`laneDirty`; the leaf's `laneSet` did).
    if !sameRows(&guess, &rows, &fam)? { laneDirty(el, &l) }
    Ok(true)
}
/// Two row lists show the same through the proxies: each slot the same target (a row the guessed one's target adopted
/// is the same proxy) or the same primitive.
fn sameRows(a: &Object, b: &Object, fam: &Obj<StoreFamily>) -> R<bool> {
    let n = lengthOf(a)?;
    if n != lengthOf(b)? { return Ok(false) }
    for i in 0..n {
        let x = unwrapValue(&at(a, i)?)?;
        let y = unwrapValue(&at(b, i)?)?;
        if isWrappable(&x)? {
            let xt = lookup(&x, fam)?;
            let yt = lookup(&y, fam)?;
            if !matches!((&xt, &yt), (Some(p), Some(q)) if p.same(q)) { return Ok(false) }
        } else if !sameValue(&x, &y) { return Ok(false) }
    }
    Ok(true)
}

/// D-34 for a keyed arrangement guess: rows by key, not positions. A current truth that differs folds into the hold
/// beneath it instead of voiding the lane: the guess stays the lane's value and the screen's until the hold commits,
/// where rows match by key, and the graph outside the lane re-derives from the truth now (`foldedRead`). A
/// confirmation is silent (A17): only truth readers are told. True: the lane stages the truth beneath (`laneWrite`).
fn fold(el: &N, truth: &Value) -> R<bool> {
    let l = txOf(el);
    // A guess the screen never showed is void at the correction (D-34); a keyed arrangement guess's carrier carries
    // its removed-keys set.
    if !l._shown.get() || recordOf(el).is_none_or(|r| r.removed.with(|r| r.is_none())) { return Ok(false) }
    let guess = latestOf(el).unwrap_or_default();
    let equal = match el._equals.get() { None => false, Some(eq) => eq(&guess, truth)? };
    if !equal && !GlobalQueue_echoes(&guess, truth)? {
        l.folded.set(Some(Func::from_rc(Rc::new(foldedRead) as Rc<dyn Fn(Option<&N>, &N) -> R<Option<Value>>>)));
    } else if let Some(confirmed) = GlobalQueue__confirmed.get() { confirmed(&l) }
    // A folded lane's `latest()` serves the truth beneath the guess (`foldedRead`): every truth landing there is news
    // to its readers, a confirming one too — they re-derive from it (D-34, F-6).
    if l.folded.with(|f| f.is_some()) { insertSubs(el) }
    joinFuture(Some(&resolveTx(&parentOr(&l))));
    Ok(true)
}

/// A folded lane's guess read by a deriving pass outside the lane, tracked or not (`untrack` is about dependencies,
/// not about which world a pass derives from), or by `latest()` (`c` null): the hold's world — the truth staged
/// beneath the guess, else the value it covered — and the pass joins the hold. Lane passes and the screen keep the
/// guess: held truth is masked from lane passes only (#3164). The store's own derive reconciles its landings against
/// the arrangement the guesses made: it is the author, not a reader.
fn foldedRead(c: Option<&N>, el: &N) -> R<Option<Value>> {
    if let Some(c) = c {
        let derive = hostTarget(el).and_then(|t| t._fam.get()).and_then(|f| f.node.get());
        if el._config.get() & CONFIG_GUESS == 0
            || passLane.get().is_some()
            || c._type.get() == EFFECT_RENDER
            || c._config.get() & CONFIG_CHILDREN_FORBIDDEN != 0
            || derive.is_some_and(|d| d.same(c))
        {
            return Ok(None);
        }
        let l = txOf(el);
        joinPassAt(c, &resolveTx(&parentOr(&l)))?;
    }
    if let Some(p) = el._pendingValue.get() { return Ok(Some(p)) }
    Ok(covered(el))
}

/// D-34 for a per-key guess (#4329): the derive's draft wrote new objects over a target holding guessed rows
/// (`d.length = 0; d.push(...rows)`, or `d.issues = rows`). The container on the way down to each guessed row
/// reconciles the new object at its slot — in a keyed list, the one with the row's key — exactly as a returned landing
/// would: rows match by key, a guessed row keeps its target, and its leaves are judged against their guesses. With no
/// guess out, rows nothing guessed are left as the draft wrote them.
fn pairRows(t: &Obj<StoreTarget>, pb: &Object, viewed: bool) -> R<()> {
    let fam = t._fam.get().unwrap();
    let keyFn = famKey(&fam);
    let list = pb.is_array();
    // One rule (Q-D, plan sec. 31.7): a row with a target keeps it under the landing's new object at its slot — in a
    // keyed list, the one with its key (an unkeyed list pairs nothing). The target adopts the object; a row another
    // store lent keeps its proxy in the slot.
    let at_: Slot<Option<Map<Value, usize>>> = Slot::new(None);
    let pair = |k: Value, px: Object, lent: bool| -> R<()> {
        if list && at_.with(|a| a.is_none()) {
            let m = Map::new();
            for i in 0..lengthOf(pb)? {
                let r = at(pb, i)?;
                let rk = match &keyFn { Some(f) if isWrappable(&r)? => keyOf(f, &r)?, _ => None };
                if let Some(rk) = rk { if !m.has(&rk) { m.set(rk, i) } }
            }
            at_.set(Some(m));
        }
        // A returned landing leaves a row another store lent alone (its target here is chained over that store's
        // proxy, §7b): the diff against the view keeps it by key, and reconciling the answer into it ties the lender's
        // row to this landing, so two stores that lent each other rows waited on each other's flight forever (#4928).
        if viewed && asTarget(&px.get(&TARGET_KEY())?).is_some_and(|pt| pt.ch.get()) { return Ok(()) }
        let i: Option<PropertyKey> = if list {
            at_.with(|a| a.as_ref().unwrap().get(&k)).map(|i| PropertyKey::index(i as u32))
        } else { PropertyKey::from_value(&k) };
        let nv = match &i { None => Value::undefined(), Some(i) => pb.get(i)? };
        // A new object only: not the row's own, nor one another row serves (pairing it would alias the two).
        if isWrappable(&nv)? && lookup(&nv, &fam)?.is_none() {
            reconcileState(&nv, &px.to_value(), &projKey(keyFn.as_ref()), true)?;
            if lent { pb.set(i.as_ref().unwrap(), px.to_value())?; }
        }
        Ok(())
    };
    // A guessed row, or its ancestor directly under `t`.
    if let Some(ov) = fam._overlaid.get() {
        for c in setVec(&ov) {
            let mut c = Some(c);
            while let Some(cc) = c.clone() {
                if cc.u.get().is_some_and(|u| u.same(t)) { break }
                c = cc.u.get();
            }
            if let Some(c) = c {
                let k = if list {
                    match &keyFn { Some(f) => f(&c.v.get().to_value())?, None => Value::undefined() }
                } else { c.pk.get().map(|k| k.to_value()).unwrap_or_default() };
                pair(k, c.px.get().unwrap(), false)?;
            }
        }
    }
    let Some(keyFn) = keyFn.clone() else { return Ok(()) };
    if !list { return Ok(()) }
    // While guesses are out, every committed row, not only a guessed one (#4738): a row whose guess settled can be
    // guessed again, and the setter writes the committed row's target.
    if fam._overlaid.get().is_some_and(|o| o.size() != 0) {
        let base = committed(t);
        for i in 0..lengthOf(&base)? {
            let ov = at(&base, i)?;
            let rt = if isWrappable(&ov)? { lookup(&ov, &fam)? } else { None };
            if let Some(rt) = rt { pair(keyFn(&ov)?, rt.px.get().unwrap(), false)?; }
        }
    }
    // A row another store's guess added as it is (that store's proxy, not a copy): a guess of that store's still out
    // on the row shows on through its own carrier until its action ends (F-11, #4902). A returned landing (`viewed`)
    // is diffed against the view, which already holds the lent row by key: its slot stays this store's row (#4918).
    if !viewed {
        if let Some(kg) = kgOf(t) {
            for j in 0..kg.len() {
                let c = kg.get(j).unwrap();
                let Some(f) = Object::from_value(&guessedValueOf(&c)).filter(|f| f.is_array()) else { continue };
                for i in 0..lengthOf(&f)? {
                    let r = at(&f, i)?;
                    let Some(ft) = targetOf(&r)? else { continue };
                    let ro = Object::from_value(&r).unwrap();
                    if ft.px.get().is_some_and(|p| p.same(&ro)) && !ft._fam.get().is_some_and(|ff| ff.same(&fam)) {
                        pair(keyFn(&r)?, ro, true)?;
                    }
                }
            }
        }
    }
    Ok(())
}

/// #4788 (D-33): an action read `key` of `t` (`v`, else the writer's view of it): when a live guess wrote that key, a
/// guess the action writes next derives from it (core lanes.rs `readGuesses`). A row reached through a guessed index,
/// or the length of a guessed arrangement, is navigation, not a value the write is computed from: the row's own keys
/// say what was read of it. Nor is the keyed diff a returned array is written by (`diffing`): the user's own reads are
/// the setter's. #4812: a record a live guess put in place (`placed`): what the setter reads under it derives from
/// that guess, however deep — where it differs from what the replaced record holds.
fn noteRead(t: &Obj<StoreTarget>, key: &PropertyKey, v: Option<&Value>) -> R<()> {
    if actionDepth.get() == 0 || diffing.get() { return Ok(()) }
    let g = guessFor(t, key, false, false);
    let gOverride = g.as_ref().is_some_and(|g| g._config.get() & CONFIG_OVERRIDE != 0);
    let p = if gOverride { None } else { placedMap().get(&t.v.get()) };
    if p.is_none() && !gOverride { return Ok(()) }
    let l = match &p { Some(p) => p.0.clone(), None => txOf(g.as_ref().unwrap()) };
    let old = unwrapValue(&match &p { Some(p) => getOf(&p.1, key)?, None => t.v.get().get(key)? })?;
    let v = v.filter(|v| !v.is_undefined() && !v.is_null()).cloned();
    let r = unwrapValue(&match v {
        Some(v) => v,
        None => match &g {
            Some(g) => match Object::from_value(&guessedValueOf(g)) { Some(f) => carrierValue(&f, key)?, None => Value::undefined() },
            None => t.v.get().get(key)?,
        },
    })?;
    if isWrappable(&r)? {
        if !sameValue(&r, &old) { placedMap().set(Object::from_value(&r).unwrap(), Placed(l, old)) }
    } else if p.is_none() || !sameValue(&r, &old) {
        let rg = arr(&readGuesses);
        rg.push(Mixed::Tx(l));
        rg.push(Mixed::Num(question.get()));
    }
    Ok(())
}
/// #4812: presence (`in`) and enumeration in a setter's draft read the key set a live guess changed — a key it added or
/// deleted.
fn noteShape(t: &Obj<StoreTarget>, key: Option<&PropertyKey>) -> R<()> {
    let kg = if actionDepth.get() != 0 && !diffing.get() { kgOf(t) } else { None };
    let Some(kg) = kg else { return Ok(()) };
    let v = t.v.get();
    for i in (0..kg.len()).rev() {
        let g = kg.get(i).unwrap();
        if g._config.get() & CONFIG_OVERRIDE == 0 { continue }
        let r = rec(&g);
        let hit = match key {
            Some(key) => {
                r.del.with(|d| d.as_ref().is_some_and(|d| d.has(key)))
                    || (r.wk.with(|w| w.as_ref().is_some_and(|w| w.has(key))) && !v.has(key)?)
            }
            None => {
                let mut any = r.del.with(|d| d.as_ref().is_some_and(|d| d.size() != 0));
                if !any { if let Some(wk) = r.wk.get() { for k in setVec(&wk) { if !v.has(&k)? { any = true; break } } } }
                any
            }
        };
        if hit {
            let rg = arr(&readGuesses);
            rg.push(Mixed::Tx(txOf(&g)));
            rg.push(Mixed::Num(question.get()));
        }
    }
    Ok(())
}

// ---- the hooks `installOptHooks({..})` installs (the object literal's methods)

/// `reconcile`: a user's `reconcile` on an optimistic family, the keyed diff written into the draft (`diffing` set).
fn optHooks_reconcile(d: &Object, v: &Object, k: Option<KeyFn>) -> R<()> {
    diffing.set(true);
    reconcileDraft(d, v, k.as_ref())?;
    diffing.set(false);
    Ok(())
}

/// `read`: the carrier arms (store.rs calls them for an optimistic family's target outside a draft and the write
/// override): a key a live guess changed reads through the carrier, tracked — the lane's seat, a verdict window's
/// judgment of the guess (A17/A24) — and the key's leaf stays the reader's subscription point (silent while the guess
/// covers it: the next guess on the key, on a carrier of its own, reaches the reader through it, `readersOf`).
/// `None`: NOT_PENDING (no guess of the key).
fn optHooks_read(t: &Obj<StoreTarget>, key: &PropertyKey) -> R<Option<Value>> {
    let g = guessFor(t, key, false, true);
    let obs = getObserver();
    let Some(g) = g else {
        // A key an arrangement guess only borrowed, its lender gone, reads the truth (#4784), but that guess still
        // orders the rows read beside it: its end must reach this reader, as when it served the key (#4897).
        if let (Some(obs), Some(kg)) = (&obs, kgOf(t)) {
            for j in 0..kg.len() {
                let c = kg.get(j).unwrap();
                if rec(&c).borrowed.with(|b| b.as_ref().is_some_and(|b| b.has(key))) { link(&c, obs); }
            }
        }
        return Ok(None);
    };
    let frame = Object::from_value(&readNode(&g)?).expect("optimistic.ts: a carrier's frame is an object");
    let node = match &obs { Some(_) => Some(getNode(t, key, -1)?), None => t.n.get().and_then(|m| m.get(key)) };
    if let Some(obs) = &obs { link(node.as_ref().unwrap(), obs); }
    let v = carrierValue(&frame, key)?;
    if obs.is_none() { noteRead(t, key, Some(&v))? }
    Ok(Some(serveKeyValue(t, key, v, false, node.as_ref())?))
}

/// `drafted`: a setter's draft read `key` (`shape`: a presence read of `key`, or enumeration with no key).
fn optHooks_drafted(t: &Obj<StoreTarget>, key: Option<&PropertyKey>, shape: bool) -> R<()> {
    if shape { noteShape(t, key) } else { noteRead(t, key.unwrap(), None) }
}

/// `has`: presence from the carrier frame (`None`: `undefined`, no guess of the key).
fn optHooks_has(t: &Obj<StoreTarget>, key: &PropertyKey) -> R<Option<bool>> {
    let Some(g) = guessFor(t, key, true, true) else { return Ok(None) };
    if let Some(obs) = getObserver() { link(&getHasNode(t, key)?, &obs); }
    Ok(Some(inOf(key, &readNode(&g)?)?))
}

/// `descriptor`: the key's descriptor in the carrier frame. `None`: `undefined` (no guess); `Some(None)`: `null` (the
/// key is absent in the guess).
fn optHooks_descriptor(t: &Obj<StoreTarget>, key: &PropertyKey, array: bool) -> R<Option<Option<Descriptor>>> {
    let Some(g) = guessFor(t, key, true, true) else { return Ok(None) };
    if let Some(obs) = getObserver() { link(&getHasNode(t, key)?, &obs); }
    let frame = Object::from_value(&readNode(&g)?).expect("optimistic.ts: a carrier's frame is an object");
    if !frame.has(key)? { return Ok(Some(None)) }
    let value = frame.get(key)?;
    let length = key.as_str().as_deref() == Some("length") && frame.is_array();
    Ok(Some(Some(Descriptor {
        value: Some(value),
        writable: Some(true),
        enumerable: Some(!length),
        configurable: Some(!(length && array)),
        ..Default::default()
    })))
}

/// `frame`: the newest carrier's frame an enumeration reads, tracked (`None`: NOT_PENDING).
fn optHooks_frame(t: &Obj<StoreTarget>) -> R<Option<Object>> {
    match newestGuess(t) { None => Ok(None), Some(g) => Ok(Object::from_value(&readNode(&g)?)) }
}

/// `covers`: a key a live guess changed — its leaf is silent at a landing: its readers read the carrier, whose
/// judgement of the landing tells them (a correction through the carrier, a confirmation silently, A17).
fn optHooks_covers(t: &Obj<StoreTarget>, key: &PropertyKey, shape: bool) -> bool { guessFor(t, key, shape, false).is_some() }

/// `judge`: a landing reaches each live carrier as the truth it is judged against (`laneWrite`: confirmed beneath,
/// re-based, folded, or a correction) — the frame as landed, not the backing by reference: a later batch writes the
/// backing in place, and a truth staged beneath a guess (a correction held for the hold's end) must stay the answer it
/// was.
fn optHooks_judge(t: &Obj<StoreTarget>, truth: &Object) -> R<()> {
    let Some(kg) = kgOf(t) else { return Ok(()) };
    let frame = if truth.is_array() { slice(truth)? } else { spread(truth)? };
    for i in 0..kg.len() {
        let g = kg.get(i).unwrap();
        if g._config.get() & (CONFIG_OVERRIDE | CONFIG_HELD) != 0 { setSignal(&g, WriteArg::Value(frame.to_value()))?; }
    }
    Ok(())
}

/// `ask`: a new question (not a `refresh()`) asked over guesses an earlier frame opened, which answer the old one
/// (D-34, #4336). Stamped on `fam._asked` with this flush's `clock`, so it lapses when the flush ends: `clock + 1` from
/// mainline over a live guess — a frame still reading a guess at the seam shows it beside the new input, so the flush
/// holds with the guess's action (`park`); `~clock` from a lane with no guess of its own, or with no live guess left —
/// the lane waits for its answer (F-6). The guess's own lane asks nothing new and stamps nothing. A `refresh()` re-asks
/// the guesses' own question (D-34 ¶3, `reasked`, #4801): a guess stands in for its flight (A17), so a leaf lane work
/// reads is kept off the wake (F-11, #4656).
fn optHooks_ask(fam: &Obj<StoreFamily>) -> Option<NodePredicate> {
    let o = fam._overlaid.get()?;
    if o.size() == 0 { return None }
    if reasked(&fam.node.get().unwrap()) {
        return Some(Func::from_rc(Rc::new(|n: &N| {
            n._subs.get().and_then(|s| xTx(&s._sub)).is_some_and(|t| t._lane.get())
        }) as Rc<dyn Fn(&N) -> bool>));
    }
    // Stamped with the flush (`clock`): it lapses when the flush ends.
    let mut a: i32 = !(clock.get() as i32);
    for g in setVec(&o) {
        if let Some(n) = laneNodeOf(&g, false) {
            match passLane.get() {
                None => a = clock.get() as i32 + 1,
                Some(pl) => if sameAction(&txOf(&n), &pl) { return None },
            }
        }
    }
    fam._asked.set(Some(a));
    if a > 0 { joinFuture(None) }
    None
}

/// `stands`: over a new question the guesses do not answer (`_asked`): from mainline only a target carrying a guess
/// stands in — a read of one with none is an ordinary pending read (F-2); in a lane with no guess of its own, or with
/// no live guess left, none does (F-6, #4929). A reader already observing the flight (linked) keeps observing it
/// (F-1, #4536). So does a reader in the frame's hold pending on a flight a list guess was written over (`g` null, the
/// #4525 mark): a render effect is read here, as `pullFamily`'s own read would. A derivation a pending render effect
/// reads (#4561, `held`) keeps observing a held flight as a stale reader of its hold and is served the guess like lane
/// work (D-34 ¶3); a flight no transaction holds (a `Loading on` fallback) it reads plainly. #4786: guesses of one
/// action standing in (A17) for a `refresh()` another action holds still leave the pass derived from that refetch.
fn optHooks_stands(t: &Obj<StoreTarget>) -> R<bool> {
    let f = t._fam.get().unwrap();
    let o = f._overlaid.get();
    let a = f._asked.get();
    let d = f.node.get().unwrap();
    let c: Option<N> = context.get();
    let ck = clock.get() as i32;
    let Some(o) = o.filter(|o| o.size() != 0) else { return Ok(false) };
    if a == Some(ck + 1) {
        let stands = match passLane.get() {
            None => o.has(t),
            Some(pl) => setVec(&o).iter().any(|g| laneNodeOf(g, false).is_some_and(|n| sameAction(&txOf(&n), &pl))),
        };
        if !stands { return Ok(false) }
    }
    if a == Some(!ck) { return Ok(false) }
    // Linked by this pass's hold (below): its other reads keep the guess.
    let j = sameNode(&heldC.get(), &c) && heldAt.get() == Some(clock.get());
    if c.as_ref().is_some_and(|c| linkedTo(c, &d)) { return Ok(j && heldV.get() > 1) }
    let nullMark = kgOf(t).is_some_and(|kg| (0..kg.len()).any(|i| matches!(rec(&kg.get(i).unwrap()).g.get(), Arrangement::Null)));
    if nullMark && c.as_ref().is_some_and(|c| c._statusFlags.get() & STATUS_PENDING != 0) {
        let c = c.unwrap();
        if c._type.get() == EFFECT_RENDER { readNode(&d)?; }
        else {
            let v = if j { heldV.get() } else {
                heldC.set(Some(c.clone()));
                heldAt.set(Some(clock.get()));
                heldV.set(if held(&c, None) { 1 } else { 0 });
                heldV.get()
            };
            if v != 0 {
                if xTx(&d).is_some() { link(&d, &c); staleReader(&c, &txOf(&d)); heldV.set(2) }
                else { readNode(&d)?; }
            }
        }
    } else if let Some(c) = c.as_ref().filter(|c| c.is_computed() && c._type.get() != EFFECT_RENDER) {
        let x = d._x.get();
        if x.as_ref().is_some_and(|x| x._reask.get() && x._transaction.with(|t| t.is_some())) && !ownFlight(&o, &txOf(&d)) {
            link(&d, c);
            staleReader(c, &txOf(&d));
        }
    }
    Ok(true)
}

/// `park`: mainline hold (`clock + 1`): the flush joins the action of each guess a reader still reads at the seam; a
/// reader that moved off it (a keyed store's other key) holds nothing.
fn optHooks_park(t: &Tx) {
    let ck = clock.get() as i32;
    for fam in setVec(&overlaid()) {
        if fam._asked.get() != Some(ck + 1) { continue }
        for g in setVec(&fam._overlaid.get().unwrap()) {
            if let Some(n) = laneNodeOf(&g, true) { merge(&txOf(&n)._parent.get().unwrap(), t) }
        }
    }
}

/// A derivation in the frame's hold (scheduler.rs `blockedBy`): one a pending render effect reads, through any chain
/// of pending derivations (#4561: memo -> memo -> binding, `mapArray` -> memo -> binding). Each derivation is walked
/// once (`seen`): a diamond graph stays linear. (`true | undefined`; `seen = new Set()` when `None`.)
fn held(c: &N, seen: Option<&Set<N>>) -> bool {
    let own;
    let seen = match seen { Some(s) => s, None => { own = Set::new(); &own } };
    let mut s = c._subs.get();
    while let Some(l) = s {
        let r = l._sub.clone();
        s = l._nextSub.get();
        if r._statusFlags.get() & STATUS_PENDING != 0
            && (r._type.get() == EFFECT_RENDER || (r._type.get() == 0 && !seen.has(&r) && { seen.add(r.clone()); held(&r, Some(seen)) }))
        {
            return true;
        }
    }
    false
}

/// A guess in `o` (live or held) belongs to the transaction `f` that holds the flight it stands in for.
fn ownFlight(o: &Set<Obj<StoreTarget>>, f: &Tx) -> bool {
    for t in setVec(o) {
        let mut nodes: Vec<N> = Vec::new();
        if let Some(kg) = kgOf(&t) { for i in 0..kg.len() { nodes.push(kg.get(i).unwrap()) } }
        if let Some(dk) = t.dk.get() { nodes.push(dk) }
        for n in nodes {
            if xTx(&n).is_some() {
                let l = txOf(&n);
                if resolveTx(&parentOr(&l)).same(f) { return true }
            }
        }
    }
    false
}

/// Two transactions are one action's: the same resolved parent.
fn sameAction(a: &Tx, b: &Tx) -> bool { resolveTx(&parentOr(a)).same(&resolveTx(&parentOr(b))) }

/// `t` carries a lane value: into its family's `_overlaid` and `overlaidFamilies`.
fn markOverlaid(t: &Obj<StoreTarget>) {
    let fam = t._fam.get().unwrap();
    let set = match fam._overlaid.get() { Some(s) => s, None => { let s = Set::new(); fam._overlaid.set(Some(s.clone())); s } };
    set.add(t.clone());
    overlaid().add(fam);
}

/// The flush's commit: a target whose carrier is no lane's any more leaves its family's `_overlaid` and drops the
/// carriers that are done.
pub fn sweepOverlaid() {
    let families = overlaid();
    if families.size() == 0 { return }
    for fam in setVec(&families) {
        let set = fam._overlaid.get().unwrap();
        for t in setVec(&set) {
            if laneNodeOf(&t, false).is_none() {
                set.delete(&t);
                let live = kgOf(&t).map(|kg| filter(&kg, |g| g._config.get() & CONFIG_HELD != 0 || g._pendingValue.with(|p| p.is_some())));
                match live { Some(live) if live.len() != 0 => carriersMap().set(t.clone(), live), _ => { carriersMap().delete(&t); } }
            } else if let Some(kg) = kgOf(&t) {
                // A carrier that is no lane's and no hold's (a corrected guess waits for its hold's landing, A18 (c)) is
                // done.
                let live = filter(&kg, |g| {
                    g._config.get() & (CONFIG_OVERRIDE | CONFIG_GUESS | CONFIG_HELD) != 0 || g._pendingValue.with(|p| p.is_some())
                });
                if live.len() == 0 { carriersMap().delete(&t); } else { carriersMap().set(t.clone(), live) }
            }
        }
        if set.size() == 0 { families.delete(&fam); }
    }
}
/// `a.filter(f)`
fn filter(a: &Array<N>, f: impl Fn(&N) -> bool) -> Array<N> {
    let out = Array::new();
    for i in 0..a.len() { if let Some(x) = a.get(i) { if f(&x) { out.push(x) } } }
    out
}

/// The node of `t` carrying a lane value, if any — the guess carrier or the deep witness (`read`: one a reader's last
/// pass read).
fn laneNodeOf(t: &Obj<StoreTarget>, read: bool) -> Option<N> {
    let mut nodes: Vec<N> = Vec::new();
    if let Some(kg) = kgOf(t) { for i in 0..kg.len() { nodes.push(kg.get(i).unwrap()) } }
    if let Some(dk) = t.dk.get() { nodes.push(dk) }
    for n in nodes {
        if n._config.get() & CONFIG_OVERRIDE == 0 { continue }
        if !read { return Some(n) }
        let mut s = n._subs.get();
        while let Some(l) = s {
            if l._gen.get() == l._sub._depGen.get() { return Some(n) }
            s = l._nextSub.get();
        }
    }
    None
}

/// `createOptimisticStore`'s implementation (`derived`: the function forms): a derived store's family (projection.rs)
/// — the derive's status reaches its leaves' readers as for `createStore(fn)` (F-12, #4437) — and its setter.
fn createOptimisticStoreImpl(f: Option<ProjectionFn>, seed: Option<Object>, options: Option<&ProjectionOptions>) -> R<(Object, StoreSetter)> {
    let derived = f.is_some();
    let store = createProjectionInternal(f, seed, options, true)?;
    let s2 = store.clone();
    let set: StoreSetter = Func::from_rc(Rc::new(move |f: DraftFn| -> R<()> {
        if cfg!(feature = "dev") && derived {
            let node = asTarget(&s2.get(&TARGET_KEY())?).and_then(|t| t._fam.get()).and_then(|f| f.node.get());
            devGuardOptimisticBeforeLoad(node.as_ref())?;
            devWarnOptimisticWhileLoading(node.as_ref());
        }
        storeSetter(&s2, &f, true)
    }) as Rc<dyn Fn(DraftFn) -> R<()>>);
    Ok((store, set))
}

/// `createOptimisticStore(initialValue, options?)` (overload 1): an optimistic store over a value (or another store):
/// its setter's writes are guesses, shown under the action's hold until it settles. `[store, setStore]`.
pub fn createOptimisticStore(initialValue: &Object, options: Option<StoreOptions>) -> R<(Object, StoreSetter)> {
    crate::store::store::install();
    install();
    let options = options.map(|o| ProjectionOptions { name: o.name, loc: o.loc, shallow: o.shallow, ..Default::default() });
    createOptimisticStoreImpl(None, Some(initialValue.clone()), options.as_ref())
}

/// `createOptimisticStore(fn, seed?: null, options?)` (overload 2): the derived form, seedless — `fn` takes no draft and
/// every answer is a complete value (plain-object roots); `options` without `seedLoadingValue`. The store is
/// refreshable (`[$REFRESH]`).
pub fn createOptimisticStore_fn(f: Func<dyn Fn() -> R<Value>>, options: Option<ProjectionOptions>) -> R<(Object, StoreSetter)> {
    crate::store::store::install();
    install();
    let derive: ProjectionFn = Func::from_rc(Rc::new(move |_draft: Object| f()) as Rc<dyn Fn(Object) -> R<Value>>);
    createOptimisticStoreImpl(Some(derive), None, options.as_ref())
}

/// `createOptimisticStore(fn, seed, options?)` (overload 3): the derived form, seeded — `fn` drafts against the seed (a
/// value or a store) and returns nothing, a value, a promise or an async iterable. The store is refreshable.
pub fn createOptimisticStore_seeded(f: DraftFn, seed: &Object, options: Option<ProjectionOptions>) -> R<(Object, StoreSetter)> {
    crate::store::store::install();
    install();
    createOptimisticStoreImpl(Some(f), Some(seed.clone()), options.as_ref())
}

/// The module's load: `GlobalQueue._echoes`, `_slotDirty`, `_slotRerun`, `_slotMerge`, `_laneRebase`, and
/// `installOptHooks({..})`, in the TypeScript's order (run once).
pub fn install() {
    port::thread_local! { static INSTALLED: Cell<bool> = const { Cell::new(false) }; }
    if INSTALLED.get() { return }
    INSTALLED.set(true);
    GlobalQueue__echoes.set(Some(Func::from_rc(Rc::new(GlobalQueue_echoes) as Rc<dyn Fn(&Value, &Value) -> R<bool>>)));
    GlobalQueue__slotDirty.set(Some(Func::from_rc(Rc::new(GlobalQueue_slotDirty) as Rc<dyn Fn(&N, &Tx)>)));
    GlobalQueue__slotRerun.set(Some(Func::from_rc(Rc::new(GlobalQueue_slotRerun) as Rc<dyn Fn(&N, &Tx)>)));
    GlobalQueue__slotMerge.set(Some(Func::from_rc(Rc::new(GlobalQueue_slotMerge) as Rc<dyn Fn(&N)>)));
    GlobalQueue__laneRebase.set(Some(Func::from_rc(Rc::new(GlobalQueue_laneRebase) as Rc<dyn Fn(&N, &Value, bool) -> R<bool>>)));
    installOptHooks(OptHooks {
        pair: Func::from_rc(Rc::new(pairRows)),
        draft: Func::from_rc(Rc::new(optimisticDraft)),
        writes: Func::from_rc(Rc::new(notifyOptimisticWrites)),
        view: Func::from_rc(Rc::new(guessView)),
        reconcile: Func::from_rc(Rc::new(optHooks_reconcile)),
        sweep: Func::from_rc(Rc::new(|| { sweepOverlaid(); Ok(()) })),
        read: Func::from_rc(Rc::new(optHooks_read)),
        drafted: Func::from_rc(Rc::new(optHooks_drafted)),
        has: Func::from_rc(Rc::new(optHooks_has)),
        descriptor: Func::from_rc(Rc::new(optHooks_descriptor)),
        frame: Func::from_rc(Rc::new(optHooks_frame)),
        covers: Func::from_rc(Rc::new(|t: &Obj<StoreTarget>, key: &PropertyKey, shape: bool| Ok(optHooks_covers(t, key, shape)))),
        judge: Func::from_rc(Rc::new(optHooks_judge)),
        ask: Func::from_rc(Rc::new(|fam: &Obj<StoreFamily>| Ok(optHooks_ask(fam)))),
        stands: Func::from_rc(Rc::new(optHooks_stands)),
        park: Func::from_rc(Rc::new(|t: &Tx| { optHooks_park(t); Ok(()) })),
    });
}

// ---- what the cycle collector follows (natively)
#[cfg(not(limonite))]
mod trace {
    use super::*;
    use gcmodule::Tracer;
    impl Trace for Arrangement {
        fn trace(&self, t: &mut Tracer) { if let Arrangement::Rows(o) = self { o.trace(t) } }
        fn is_type_tracked() -> bool { true }
    }
    impl Trace for CarrierRecord {
        fn trace(&self, t: &mut Tracer) { self.g.trace(t) }
        fn is_type_tracked() -> bool { true }
    }
    impl Trace for Placed {
        fn trace(&self, t: &mut Tracer) { self.0.trace(t) }
        fn is_type_tracked() -> bool { true }
    }
}
