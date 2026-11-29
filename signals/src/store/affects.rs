//! Port of `src/store/affects.ts`: the store half of `affects()` (plan sec. 29, sec. 37; A24 (4), #2882, #2893,
//! #2904).
//!
//! A mark on a store is a mark on nodes (affects_marks.rs: a count on the node, a dependency walk at probe time):
//! `affects(record, key)` marks the slot's leaf; `affects(record)` marks a carrier (the record's `$AFFECTS` leaf) and
//! every live node in the record's subtree. Coverage is by RAW IDENTITY, not read path (#2882): the identities
//! reachable at the declaration are the mark's `scope`, so a node born inside the window on a covered record inherits
//! the mark (released with the carrier's last), and an untracked probe through a record with no nodes is witnessed
//! into the verdict. A mark declared on a draft or over an optimistic family walks the view the writer sees.
//!
//! Installed by `affects()` on its first store target (#3891, after #3912). It never imports store.rs: the store's
//! nodes and its wrappability test come through `GlobalQueue` (`_storeNode`, `_storeWrappable`), and node birth and
//! the untracked traps reach back through `affectsHooks` (hooks.rs).
#![allow(non_snake_case, dead_code, unused_variables)]
use crate::core::scheduler::{releaseMarksHook, GlobalQueue__mark, GlobalQueue__storeNode, GlobalQueue__storeWrappable, GlobalQueue__witnessMark};
use crate::core::types::N;
use crate::core::{Global, R};
use crate::store::hooks::{installAffectsHooks, optHooks, AffectsHooks};
use crate::store::optimistic::keyEq;
use crate::store::target::{asTarget, lookupTarget, StoreFamily, StoreTarget, OWNER_KEY};
use crate::store::types::TARGET_KEY;
use port::{Array, Func, Map, Obj, Object, PropertyKey, Set, Slot, Symbol, Value};
// (natively: the collector's tracing, implemented below)
#[cfg(not(limonite))]
use port::Trace;
use std::rc::Rc;

/// `Marked = Signal<any> | Computed<any>`
pub type Marked = N;

/// A live mark's scope: the raw identities it covers (keyless: every record reachable at the declaration; keyed: the
/// owning record's), the nodes born inside its window that inherited it, and — keyed — the one key. Dies with the
/// carrier's last registration.
pub struct Scope {
    /// `Set<object>`: raws and (chained) proxies, by identity
    pub _scope: Set<Object>,
    pub _inherited: Array<Marked>,
    /// `PropertyKey | undefined`: `None` for a keyless mark
    pub _key: Slot<Option<PropertyKey>>,
}

port::thread_local! {
    /// `$AFFECTS`: the keyless mark's carrier key, a leaf of the record no read serves (`Symbol(__DEV__ ?
    /// "STORE_AFFECTS" : 0)`).
    static AFFECTS_: Symbol = Symbol::new(Some(if cfg!(feature = "dev") { "STORE_AFFECTS" } else { "0" }));
    /// `scopes`: each live carrier's scope.
    static scopes: Map<Marked, Obj<Scope>> = Map::new();
    /// `hooks`: the store's side, installed by [`installStoreAffects`] — node birth and the untracked traps call it
    /// (store.rs, through `affectsHooks`); with no live mark too: an empty scope map is no work.
    static hooks: AffectsHooks = AffectsHooks {
        _born: Func::from_rc(Rc::new(hooks_born) as Rc<dyn Fn(&Obj<StoreTarget>, &N, &PropertyKey) -> R<()>>),
        _witness: Func::from_rc(Rc::new(hooks_witness) as Rc<dyn Fn(&Obj<StoreTarget>, Option<&PropertyKey>) -> R<()>>),
    };
}
/// `$AFFECTS`
pub fn AFFECTS() -> Symbol { AFFECTS_.with(|s| s.clone()) }
/// `$AFFECTS` as a property key
pub fn AFFECTS_KEY() -> PropertyKey { PropertyKey::sym(&AFFECTS()) }
/// The module's `scopes` map (a handle)
fn scopesMap() -> Map<Marked, Obj<Scope>> { scopes.with(|m| m.clone()) }

/// The carrier's scope, made on first need (`_key`: the keyed mark's key).
fn scopeOf(carrier: &Marked, key: Option<&PropertyKey>) -> Obj<Scope> {
    let m = scopesMap();
    match m.get(carrier) {
        Some(entry) => entry,
        None => {
            let entry = Obj::new(Scope { _scope: Set::new(), _inherited: Array::new(), _key: Slot::new(key.cloned()) });
            m.set(carrier.clone(), entry.clone());
            entry
        }
    }
}

/// The nodes an `affects(store[, key])` declaration marks (affects.rs registers each).
pub fn storeMarks(t: &Obj<StoreTarget>, key: Option<&PropertyKey>) -> R<Array<Marked>> {
    let key_v = match key { None => AFFECTS_KEY(), Some(k) => k.clone() };
    let storeNode = GlobalQueue__storeNode.get().expect("store/affects.ts: GlobalQueue._storeNode (store.rs install)");
    let node = storeNode(&Value::keyed(t.clone()), &key_v.to_value())?;
    let entry = scopeOf(&node, key);
    if key.is_none() {
        let found: Array<Marked> = Array::new();
        found.push(node);
        let px = t.px.get().map(|p| p.to_value()).unwrap_or_default();
        walk(&px, &entry, &found, t._fam.get(), &Set::new())?;
        return Ok(found);
    }
    entry._scope.add(t.v.get());
    if let Some(pb) = t.pb.get() { entry._scope.add(pb) }
    let found = Array::new();
    found.push(node);
    Ok(found)
}

/// The identities reachable from `value` into the scope (the draft's and the committed backing both, an optimistic
/// family's view), every live node under each record into `found`. Untracked by construction: raws, never traps.
fn walk(value: &Value, entry: &Obj<Scope>, found: &Array<Marked>, fam: Option<Obj<StoreFamily>>, visited: &Set<Object>) -> R<()> {
    let wrappable = GlobalQueue__storeWrappable.get().expect("store/affects.ts: GlobalQueue._storeWrappable (store.rs install)");
    if !wrappable(value) { return Ok(()) }
    let Some(obj) = Object::from_value(value) else { return Ok(()) };
    let mut fam = fam;
    let mut t: Option<Obj<StoreTarget>> = asTarget(&obj.get(&TARGET_KEY())?);
    // Another store's proxy the record holds (§7b): the mark covers this store's view of it — the chained target,
    // keyed by that proxy — and never that store's own records: a derived store's work cannot change its input's
    // data (#4914). Its children are walked as that store's proxies, the identities this store's chained children
    // are keyed by.
    if let (Some(tt), Some(f)) = (&t, &fam) {
        if !tt._fam.get().is_some_and(|tf| tf.same(f)) && tt.px.get().is_some_and(|p| p.same(&obj)) {
            if visited.has(&obj) { return Ok(()) }
            visited.add(obj.clone());
            entry._scope.add(obj.clone());
            if let Some(ct) = lookupTarget(&obj, Some(f))? { nodesOf(&ct, found) }
            let raw = tt.pb.get().unwrap_or_else(|| tt.v.get());
            for k in raw.own_keys()? {
                let v = raw.get_own_property_descriptor(&k)?.and_then(|d| d.value).unwrap_or_default();
                let ot = if wrappable(&v) { lookupTarget(&Object::from_value(&v).unwrap(), tt._fam.get().as_ref())? } else { None };
                if let Some(ot) = ot { walk(&ot.px.get().map(|p| p.to_value()).unwrap_or_default(), entry, found, fam.clone(), visited)? }
            }
            return Ok(());
        }
    }
    if t.is_none() { t = lookupTarget(&obj, fam.as_ref())? }
    let mut raw: Object = match &t { Some(t) => t.pb.get().unwrap_or_else(|| t.v.get()), None => obj.clone() };
    if visited.has(&raw) { return Ok(()) }
    visited.add(raw.clone());
    entry._scope.add(raw.clone());
    if let Some(t) = &t {
        if t.pb.get().is_some() { entry._scope.add(t.v.get()) }
        // The writer's view: the tick's own unflushed guesses are in motion too.
        if t.o.get() { if let Some(h) = optHooks.get() { raw = (h.view)(t, &raw, true)? } }
        nodesOf(t, found);
        fam = t._fam.get().or(fam);
    }
    let owner = OWNER_KEY();
    for k in raw.own_keys()? {
        if keyEq(&k, &owner) { continue }
        let d = raw.get_own_property_descriptor(&k)?.unwrap_or_default();
        if d.get.is_none() { walk(&d.value.unwrap_or_default(), entry, found, fam.clone(), visited)? }
    }
    Ok(())
}


/// Every live node of `t` into `found` (not another mark's carrier: its own channel).
fn nodesOf(t: &Obj<StoreTarget>, found: &Array<Marked>) {
    let affects = AFFECTS_KEY();
    if let Some(nodes) = t.n.get() {
        // Another mark's carrier is its own channel: counting it here would extend that scope's lifetime to this
        // declaration's.
        nodes.for_each(|k, n| if !keyEq(&k, &affects) { found.push(n) });
    }
    if let Some(has) = t.h.get() { has.for_each(|_, n| found.push(n)) }
    if let Some(k) = t.k.get() { found.push(k) }
    if let Some(dk) = t.dk.get() { found.push(dk) }
}

/// A live scope covering `t`'s identity (keyed: for `key`), checking every identity along a chained backing (§7b);
/// `skip`: a carrier left out.
fn covering(t: &Obj<StoreTarget>, key: Option<&PropertyKey>, skip: Option<&Marked>) -> R<Option<Marked>> {
    let mut entries: Vec<(Marked, Obj<Scope>)> = Vec::new();
    scopesMap().for_each(|c, e| entries.push((c, e)));
    for (carrier, entry) in entries {
        if skip.is_some_and(|s| s.same(&carrier)) { continue }
        if let Some(ek) = entry._key.get() { if !key.is_some_and(|k| keyEq(k, &ek)) { continue } }
        let mut r: Object = t.v.get();
        loop {
            if entry._scope.has(&r) { return Ok(Some(carrier)) }
            let Some(inner) = asTarget(&r.get(&TARGET_KEY())?) else { break };
            let backing = inner.pb.get().unwrap_or_else(|| inner.v.get());
            if backing.same(&r) { break }
            r = backing;
        }
    }
    Ok(None)
}


/// `hooks._born`: a node born on a record a live mark covers inherits it (released with the carrier's last
/// registration).
fn hooks_born(t: &Obj<StoreTarget>, node: &N, key: &PropertyKey) -> R<()> {
    if scopesMap().size() == 0 || keyEq(key, &AFFECTS_KEY()) { return Ok(()) }
    let Some(carrier) = covering(t, Some(key), Some(node))? else { return Ok(()) };
    if let Some(mark) = GlobalQueue__mark.get() { mark(node) }
    scopesMap().get(&carrier).unwrap()._inherited.push(node.clone());
    Ok(())
}

/// `hooks._witness`: an untracked probe reading a record a live mark covers — no node carries the mark for it, so the
/// verdict is told directly (`GlobalQueue._witnessMark`).
fn hooks_witness(t: &Obj<StoreTarget>, key: Option<&PropertyKey>) -> R<()> {
    let carried = t.n.get().and_then(|n| n.get(&AFFECTS_KEY())).and_then(|n| n._x.get()).is_some_and(|x| x._marks.get() != 0);
    if carried || covering(t, key, None)?.is_some() {
        if let Some(w) = GlobalQueue__witnessMark.get() { w() }
    }
    Ok(())
}

/// `affects()` calls it before a store-targeted declaration (idempotent): `installAffectsHooks(hooks)`.
pub fn installStoreAffects() {
    installAffectsHooks(hooks.with(|h| h.clone()));
}

/// The carrier's last mark released (affects.rs): its scope dies, and the nodes that inherited the mark release
/// theirs (`releaseMarksHook`).
pub fn releaseMarkScope(carrier: &Marked) {
    let m = scopesMap();
    let Some(entry) = m.get(carrier) else { return };
    m.delete(carrier);
    if let Some(release) = releaseMarksHook.get() { release(&entry._inherited) }
}

// ---- what the cycle collector follows (natively)
#[cfg(not(limonite))]
mod trace {
    use super::*;
    use gcmodule::Tracer;
    impl Trace for Scope {
        fn trace(&self, t: &mut Tracer) { self._scope.trace(t); self._inherited.trace(t) }
        fn is_type_tracked() -> bool { true }
    }
}
