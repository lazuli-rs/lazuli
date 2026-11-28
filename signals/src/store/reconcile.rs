//! Port of `src/store/reconcile.ts`: the immutable-diff adoption channel (INTERNALS §3).
//!
//! Reconcile never merge-writes into backing objects: it adopts `incoming` as the backing at every proxied level (a
//! pointer swap at the fold — no clones, no user-object mutation), value-notifies only where nodes exist, and
//! descends into a changed child pair only where a target with nodes or the sticky descendants flag exists below
//! (§6d: diff the listened path, not every cell). Reference-equal unowned pairs skip outright (an owned backing is
//! setter-diverged and must diff).
//!
//! Keyed arrays: the aligned prefix is walked positionally; from the first misalignment rows match by key (surviving
//! rows keep their proxy identity), unkeyed items fall back to position.
use crate::core::core::isEqual;
use crate::core::error::JsError;
use crate::core::types::N;
use crate::core::{Global, R};
use crate::store::hooks::optHooks;
use crate::store::store::{adoptPB, bumpDeep, deepUsed, hasAccessorFlag, materializePB, notifyFold, notifyFoldTail,
    notifyKeyDiff, notifyKeyValue, sameKey, sameRow, targetsEqual, unwrapValue, userWriting};
use crate::store::target::{asTarget, isOwned, lookupTarget, storeLookup, OWNER, StoreTarget};
use crate::store::types::{isRawValue, isWrappable, markRawIngest, rawValuesUsed, ProjectionKey, TARGET};
use port::{Func, Map, Obj, Object, PropertyKey, Thrown, TypeError, Value};
use std::rc::Rc;

/// `type KeyFn = (item: any) => any`: a row's key (user code: can throw); types.rs's, shared with the families
pub type KeyFn = crate::store::types::KeyFn;

// ---- helpers (no TypeScript counterpart)

/// `throw new Error(__DEV__ ? message : "")`
fn devError(message: &str) -> Thrown { Thrown::new(JsError(if cfg!(feature = "dev") { message.into() } else { String::new() })) }
/// `v !== null && typeof v === "object"`: the object, else `None`
fn isObject(v: &Value) -> Option<Object> { if v.is_function() { None } else { Object::from_value(v) } }
/// The object a value must be here (a backing): a `TypeError` for anything else
fn objectOf(v: &Value) -> R<Object> {
    Object::from_value(v).ok_or_else(|| Thrown::new(TypeError("store: expected an object".into())))
}
/// `o[i]`
fn idx(i: usize) -> PropertyKey { PropertyKey::index(i as u32) }
/// `o.length`
fn length(o: &Object) -> R<usize> { Ok(o.get(&PropertyKey::str("length"))?.to_number() as usize) }
/// `t.pb ?? t.v`
fn pbOrV(t: &Obj<StoreTarget>) -> Object { t.pb.get().unwrap_or_else(|| t.v.get()) }
/// `item?.[key]`
fn optionalGet(item: &Value, key: &PropertyKey) -> R<Value> {
    match Object::from_value(item) { Some(o) => o.get(key), None => Ok(Value::undefined()) }
}
/// `(t._fam?.map ?? storeLookup).delete(raw)`
fn lookupDelete(t: &Obj<StoreTarget>, raw: &Object) {
    match t._fam.get() { Some(fam) => { fam.map.delete(raw); } None => { storeLookup().delete(raw); } }
}

/// `Reflect.ownKeys(nodes)` over a per-key node dictionary (a `Map` here): JS's own-key order — array indices
/// ascending, then strings, then symbols, each in insertion order.
pub(crate) fn nodeKeys(nodes: &Map<PropertyKey, N>) -> Vec<PropertyKey> {
    let (mut ints, mut strs, mut syms) = (vec![], vec![], vec![]);
    nodes.for_each(|k, _| match k.as_index() {
        Some(i) => ints.push((i, k)),
        None => if k.is_symbol() { syms.push(k) } else { strs.push(k) },
    });
    port::sort_by_key(&mut ints, |e| e.0);
    let mut out: Vec<PropertyKey> = ints.into_iter().map(|e| e.1).collect();
    out.extend(strs);
    out.extend(syms);
    out
}

/// `for (const k in o)`: enumerable string keys, own then inherited, each once
fn forInKeys(o: &Object) -> R<Vec<PropertyKey>> {
    let mut out: Vec<PropertyKey> = vec![];
    let mut seen: Vec<PropertyKey> = vec![];
    let mut cur = Some(o.clone());
    while let Some(c) = cur {
        for k in c.own_keys()? {
            if k.is_symbol() || seen.contains(&k) { continue }
            seen.push(k.clone());
            if c.get_own_property_descriptor(&k)?.is_some_and(|d| d.enumerable != Some(false)) { out.push(k) }
        }
        cur = c.get_prototype_of()?;
    }
    Ok(out)
}

/// Reconciles `value` into the store proxy `state` (keyed by `key`); `replace`: a replace-mode root (a projection's
/// commit), where a different entity at the root is adopted whole and another store's proxy is chained to (§7b).
/// Throws on a null state, a non-store, or (not replacing) a root of different identity.
/// (`key: string | KeyFn | null | undefined` is types.rs's `ProjectionKey`, the same union; `undefined` never reaches
/// it: `reconcile`'s default is `"id"`, and every family's key is normalized.)
pub fn reconcileState(value: &Value, state: &Value, key: &ProjectionKey, replace: bool) -> R<()> {
    if state.is_undefined() || state.is_null() { return Err(devError("Cannot reconcile null or undefined state")) }
    let stateObj = Object::from_value(state);
    let t = match &stateObj { Some(s) => asTarget(&s.get(&PropertyKey::sym(&TARGET()))?), None => None };
    let (t, state) = match (t, stateObj) {
        (Some(t), Some(s)) if t.px.get().is_some_and(|px| px.same(&s)) => (t, s),
        _ => return Err(devError("reconcile target is not a store proxy")),
    };
    let keyFn: Option<KeyFn> = match key {
        ProjectionKey::Null => None,
        ProjectionKey::Name(k) => {
            let k = PropertyKey::str(k);
            Some(Func::from_rc(Rc::new(move |item: &Value| optionalGet(item, &k))))
        }
        ProjectionKey::Fn(f) => Some(f.clone()),
    };
    // A user's reconcile on an optimistic family (S4): not an adoption of truth but an optimistic edit — the keyed
    // diff is written into the draft (a matched row keeps its proxy, its changed leaves become its guesses), and the
    // setter's exit turns the draft into guesses like any.
    if let Some(hooks) = optHooks.get() {
        if t.o.get() && userWriting() {
            return (hooks.reconcile)(&state, &objectOf(&unwrapValue(value)?)?, keyFn);
        }
    }
    // Replace-mode root handed another store's proxy: chain to it (§7b).
    if replace && !value.strict_eq(&state.to_value()) {
        if let Some(v) = isObject(value) {
            if !v.get(&PropertyKey::sym(&TARGET()))?.is_undefined() {
                let prev = pbOrV(&t);
                if prev.same(&v) { return Ok(()) } // already chained to this store
                return adoptPB(&t, &v, true);
            }
        }
    }
    let incoming = unwrapValue(value)?;
    if let Some(keyFn) = &keyFn {
        let prev = pbOrV(&t);
        let eq = keyFn(&prev.to_value())?;
        if !eq.is_undefined() && !sameKey(&keyFn(&incoming)?, &eq) {
            if !replace { return Err(devError("Cannot reconcile states with different identity")) }
            // A different entity at the root: the old backing is disowned (wraps fresh if re-handed) and the new one
            // adopted whole.
            if isOwned(&prev)? { prev.delete(&PropertyKey::sym(&OWNER()))?; } else { lookupDelete(&t, &prev) }
            return adoptPB(&t, &objectOf(&incoming)?, true);
        }
    }
    applyAdopt(&t, &objectOf(&incoming)?, keyFn.as_ref(), replace)
}

/// Adopt `incoming` at `t` and notify its nodes (one leaf write per changed observed key, the structural nodes
/// once), descending into changed child pairs that are proxied below.
fn applyAdopt(t: &Obj<StoreTarget>, incoming: &Object, keyFn: Option<&KeyFn>, proj: bool) -> R<()> {
    // The diff base is the view the nodes were last told (#3296). A nested overlay draft (`Object.create(v)`,
    // #3044) reads a key the draft deleted as present through its prototype; materialized first, so a deletion the
    // draft made is a deletion here (#3743).
    let old = if t.ovl.get() { materializePB(t)? } else { pbOrV(t) };
    if incoming.same(&old) && !isOwned(&old)? { return Ok(()) }
    // Q-D: a landing on an optimistic family is reconciled against the VIEW (key matching from the arrangement the
    // guesses made, R28). A returned landing pairs its new objects with the row targets first (Q-D, F-11, #4907,
    // #4918).
    let prevView = match optHooks.get() {
        Some(hooks) if t.o.get() => { (hooks.pair)(t, incoming, true)?; (hooks.view)(t, &old, false)? }
        _ => old.clone(),
    };
    let nextArr = incoming.is_array();
    let shallow = t.s.get();
    adoptPB(t, incoming, false)?;
    if shallow { markRawIngest(incoming)? }
    // The deep witness is bumped once per adoption (none to bump: done).
    let mut bumped = t.dk.with(|d| d.is_none());
    // A live chained base (a store proxy, §7b) reads the inner store's current frame, not what the nodes were last
    // told — nothing to diff against: the fold writes every node (#4361).
    if prevView.is_array() != nextArr || old.get(&PropertyKey::sym(&TARGET()))?.truthy() {
        return notifyFold(t, &old, incoming);
    }
    if nextArr {
        let nodes = t.n.get();
        let mut nodesHit: u32 = 0;
        let node = |i: &PropertyKey| nodes.as_ref().and_then(|n| n.get(i));
        match keyFn {
            Some(keyFn) if !shallow => {
                let plen = length(&prevView)?;
                let nlen = length(incoming)?;
                let mut i = 0;
                // Aligned prefix: same row (by reference or key) at the same index.
                let end = plen.min(nlen);
                while i < end {
                    let nv = incoming.get(&idx(i))?;
                    let pvRaw = prevView.get(&idx(i))?;
                    if !pvRaw.strict_eq(&nv) && !sameRow(&pvRaw, &nv, Some(keyFn))? { break } // misaligned: the keyed remainder below
                    let nvObj = isObject(&nv);
                    if let Some(o) = &nvObj {
                        if !pvRaw.strict_eq(&nv) || isOwned(o)? { descend(&unwrapValue(&pvRaw)?, o, Some(keyFn), proj, t, &idx(i), true)? }
                    }
                    if deepUsed.get() && !bumped
                        && !(if nvObj.is_some() { targetsEqual(&pvRaw, &nv)? } else { isEqual(&pvRaw, &nv) })
                    {
                        bumpDeep(t)?;
                        bumped = true;
                    }
                    if let Some(n) = node(&idx(i)) {
                        nodesHit += 1;
                        notifyKeyValue(&n, &idx(i), &old.get(&idx(i))?, &nv, &old, incoming)?;
                    }
                    i += 1;
                }
                if deepUsed.get() && !bumped && i < length(incoming)? { bumpDeep(t)? }
                let structStart = i; // misalignment point (== nlen on aligned ticks)
                // key → the index (or indices, in order) of the previous rows carrying it
                let mut prevByKey: Option<Map<Value, Vec<usize>>> = None;
                while i < length(incoming)? {
                    let nv = incoming.get(&idx(i))?;
                    if let Some(nvObj) = isObject(&nv) {
                        let nk = keyFn(&nv)?;
                        let pv: Value;
                        if !nk.is_undefined() {
                            if prevByKey.is_none() {
                                let m: Map<Value, Vec<usize>> = Map::new();
                                for j in structStart..length(&prevView)? {
                                    let p = unwrapValue(&prevView.get(&idx(j))?)?;
                                    if isObject(&p).is_some() {
                                        let pk = keyFn(&p)?;
                                        if pk.is_undefined() { continue }
                                        let mut existing = m.get(&pk).unwrap_or_default();
                                        existing.push(j);
                                        m.set(pk, existing);
                                    }
                                }
                                prevByKey = Some(m);
                            }
                            let m = prevByKey.as_ref().unwrap();
                            pv = match m.get(&nk) {
                                None => Value::undefined(),
                                Some(mut at) => {
                                    let j = at.remove(0);
                                    if at.is_empty() { m.delete(&nk); } else { m.set(nk.clone(), at) }
                                    unwrapValue(&prevView.get(&idx(j))?)?
                                }
                            };
                        } else {
                            pv = unwrapValue(&prevView.get(&idx(i))?)?; // keyless item: positional fallback
                        }
                        descend(&pv, &nvObj, Some(keyFn), proj, t, &idx(i), true)?;
                    }
                    if let Some(n) = node(&idx(i)) {
                        nodesHit += 1;
                        notifyKeyDiff(&n, &idx(i), &old, incoming, false)?;
                    }
                    i += 1;
                }
            }
            _ => {
                let dlen = length(&prevView)?.min(length(incoming)?);
                let nlen = length(incoming)?;
                for i in 0..nlen {
                    let nvP = incoming.get(&idx(i))?;
                    let nvObj = isObject(&nvP);
                    if !shallow && i < dlen {
                        if let Some(o) = &nvObj { descend(&unwrapValue(&prevView.get(&idx(i))?)?, o, keyFn, proj, t, &idx(i), true)? }
                    }
                    if deepUsed.get() && !bumped && !{
                        let pv = prevView.get(&idx(i))?;
                        if nvObj.is_some() { targetsEqual(&pv, &nvP)? } else { isEqual(&pv, &nvP) }
                    } {
                        bumpDeep(t)?;
                        bumped = true;
                    }
                    if let Some(n) = node(&idx(i)) {
                        nodesHit += 1;
                        notifyKeyDiff(&n, &idx(i), &old, incoming, false)?;
                    }
                }
            }
        }
        // Indices past the new length (and `length` itself) still have nodes.
        if let Some(nodes) = &nodes {
            if nodesHit < t.nc.get() {
                for key in nodeKeys(nodes) {
                    let index = match key.as_str() { Some(s) => Value::with_eq(s).to_number(), None => f64::NAN };
                    if !(index >= 0.0 && index < length(incoming)? as f64) {
                        if let Some(n) = nodes.get(&key) { notifyKeyDiff(&n, &key, &old, incoming, false)? }
                    }
                }
            }
        }
        return notifyFoldTail(t, &old, incoming);
    }
    let nodes = t.n.get();
    let node = |k: &PropertyKey| nodes.as_ref().and_then(|n| n.get(k));
    let mut nodesHit: u32 = 0;
    for k in forInKeys(incoming)? {
        let nv = incoming.get(&k)?;
        let mut ov = old.get(&k)?;
        // A key under a guess is judged against the guess too (D-34): a truth equal to the value the guess covered
        // still answers it.
        if optHooks.get().is_some() && ov.strict_eq(&nv) && !prevView.same(&old) { ov = prevView.get(&k)? }
        let isObj = isObject(&nv);
        if ov.strict_eq(&nv)
            && (match &isObj { None => true, Some(o) => !isOwned(o)? })
            && node(&k).map_or(true, |n| !hasAccessorFlag(&n))
        {
            if node(&k).is_some() { nodesHit += 1 }
            continue;
        }
        if let Some(o) = &isObj { if !shallow { descend(&unwrapValue(&prevView.get(&k)?)?, o, keyFn, proj, t, &k, false)? } }
        if deepUsed.get() && !bumped && !(if isObj.is_some() { targetsEqual(&ov, &nv)? } else { isEqual(&ov, &nv) }) {
            bumpDeep(t)?;
            bumped = true;
        }
        if let Some(n) = node(&k) {
            nodesHit += 1;
            notifyKeyValue(&n, &k, &ov, &nv, &old, incoming)?;
        }
    }
    // `Object.getOwnPropertySymbols(incoming)`
    for k in incoming.own_keys()?.into_iter().filter(|k| k.is_symbol()) {
        if k.symbol().is_some_and(|s| s.same(&OWNER())) { continue }
        let nv = incoming.get(&k)?;
        if !shallow { if let Some(o) = isObject(&nv) { descend(&unwrapValue(&old.get(&k)?)?, &o, keyFn, proj, t, &k, false)? } }
        if let Some(n) = node(&k) {
            nodesHit += 1;
            notifyKeyValue(&n, &k, &old.get(&k)?, &nv, &old, incoming)?;
        }
    }
    // Keys the incoming object no longer has still have nodes.
    if let Some(nodes) = &nodes {
        if nodesHit < t.nc.get() {
            for key in nodeKeys(nodes) {
                // A removed `__proto__` reads absent, not the prototype (core R30, #4672).
                if !incoming.has_own(&key)? {
                    let Some(n) = nodes.get(&key) else { continue };
                    if key.as_str().as_deref() == Some("__proto__") {
                        notifyKeyDiff(&n, &key, &old, &Object::create(None), false)?;
                    } else {
                        notifyKeyDiff(&n, &key, &old, incoming, false)?;
                    }
                }
            }
        }
    }
    notifyFoldTail(t, &old, incoming)
}

// hasOwnP = Object.prototype.hasOwnProperty: `Object::has_own`

/// Descend into a changed child pair, only where something is proxied below (§6d), never into a raw-marked leaf,
/// never across array/object or a key mismatch (that is a replacement, handled by the parent's slot).
///
/// A raw in both frames (the same objects swapped, reordered or shifted, #4001) must not leave two slots on one row:
/// a raw already a live row keeps it at the slot it moved to; a row's `pk` follows the slot it sits at, so a row
/// whose raw is at that slot of the incoming frame is spoken for; a raw still resolving to a row that moved on drops
/// the lookup. (`kIsIndex`: `typeof k === "number"`, an array slot — `k` is a `PropertyKey`, as `StoreTarget.pk` is.)
fn descend(pv: &Value, nv: &Object, keyFn: Option<&KeyFn>, proj: bool, t: &Obj<StoreTarget>, k: &PropertyKey, kIsIndex: bool) -> R<()> {
    // `nv` is an object at every call site.
    let Some(pv) = isObject(pv) else { return Ok(()) };
    let fam = t._fam.get();
    let nv = objectOf(&unwrapValue(&nv.to_value())?)?;
    let mut ct = lookupTarget(&pv, fam.as_ref())?;
    let nt = lookupTarget(&nv, fam.as_ref())?;
    if let Some(c) = ct.clone() {
        let pk = c.pk.get();
        if pk.as_ref() != Some(k) {
            // (`t.v[ct.pk]`: a `null` pk reads the key "null")
            let pkKey = pk.unwrap_or_else(|| PropertyKey::str("null"));
            if t.v.get().get(&pkKey)?.strict_eq(&c.v.get().to_value()) { ct = None }
            else if c.u.get().is_some_and(|u| u.same(t)) { c.pk.set(Some(k.clone())) }
        }
    }
    if let Some(n) = &nt {
        if ct.as_ref().map_or(true, |c| !c.same(n)) {
            if n.v.get().same(&nv) {
                if n.u.get().is_some_and(|u| u.same(t)) { n.pk.set(Some(k.clone())) }
                return Ok(());
            }
            match &fam { Some(f) => { f.map.delete(&nv); } None => { storeLookup().delete(&nv); } }
        }
    }
    let Some(ct) = ct else { return Ok(()) }; // nothing proxied below this pair
    if !isWrappable(&nv.to_value())? { return Ok(()) }
    if rawValuesUsed.get() && isRawValue(&nv.to_value()) { return Ok(()) }
    if pv.is_array() != nv.is_array() { return Ok(()) }
    // An array slot was paired by key already (or both rows are keyless).
    if !kIsIndex {
        if let Some(keyFn) = keyFn {
            let pk = keyFn(&pv.to_value())?;
            let nk = keyFn(&nv.to_value())?;
            if !pk.is_undefined() && !nk.is_undefined() && !sameKey(&pk, &nk) { return Ok(()) }
        }
    }
    if !proj && keyFn.is_some() && !ct.d.get() { return Ok(()) }
    applyAdopt(&ct, &nv, keyFn, proj)
}
