//! Port of `src/store/target.ts`: target & ownership (INTERNALS-STORE-STATE.md §1, §5b; plan sec. 31).
//!
//! The proxy wraps this internal target, never the raw. `v` is the single committed home; the pending backing (`pb`)
//! is the CoW overlay/clone the draft mutates natively — and, on L2, the **container node's staging** (plan sec.
//! 31.3, Q-A): `k` is the `$TRACK` node given a value. Its `_value` is the committed backing, its `_pendingValue` the
//! pending backing, so the scheduler owns the backing's lifetime (park, commit, revert) and the store keeps no fold
//! ledger of its own. The fold at the flush's commit (`_storeCommit`) is the one mutation of owned raw.
//!
//! Creation budget (§5b): one minimal target + one proxy + one lookup entry per read-through object; nodes, presence
//! nodes, the container node and the deep witness are lazy.
#![allow(non_snake_case, dead_code)]
use crate::core::types::N;
use crate::core::R;
use crate::store::types::KeyFn;
use port::{Func, Map, Obj, Object, PropertyKey, Set, Slot, Symbol, Thrown, Value, WeakMap};
#[cfg(not(limonite))]
use port::Trace;
use std::cell::Cell;

/// `st: (status: number, error?: unknown) => void`, called as `fam.st(..)` (`this` is the family, passed first). A
/// source's status reaching the derive by propagation (projection.ts `familyStatus`); can throw.
pub type FamilyStatusFn = Func<dyn Fn(&Obj<StoreFamily>, u32, Option<Thrown>) -> R<()>>;

/// Projection family (§7b): children wrap into the family's own map (writes land in the projection, never the source
/// family), and the family's node is the firewall every read through it pulls first.
#[derive(Default)]
pub struct StoreFamily {
    /// Optimistic family (S4): the setter's writes are guesses. (`opt?: boolean`; left out is `false`.)
    pub opt: Cell<bool>,
    /// Targets carrying a lane value on one of their nodes (reads compose the view over the truth — optimistic.ts);
    /// dropped lazily once none is.
    pub _overlaid: Slot<Option<Set<Obj<StoreTarget>>>>,
    /// The derive asked a new question over the family's guesses, stamped with that flush's clock (#4336,
    /// optimistic.ts `ask`): `clock + 1` from mainline over a live guess, `~clock` otherwise. `None`: never stamped.
    pub _asked: Cell<Option<i32>>,
    /// Normalized row-key fn (`options.key`, "id" default): `None` is left out (`undefined`), `Some(None)` is `null`
    /// (unkeyed).
    pub key: Slot<Option<Option<KeyFn>>>,
    pub map: WeakMap<Object, Obj<StoreTarget>>,
    /// The projection computed — the firewall. Assigned after creation.
    pub node: Slot<Option<N>>,
    /// Targets of the family that carry nodes: the derive's pending wakes their readers (A9); a target leaves it with
    /// its last node.
    pub live: Set<Obj<StoreTarget>>,
    /// A source's status reaching the derive by propagation (`familyStatus`).
    pub st: Slot<Option<FamilyStatusFn>>,
    pub _shallow: Cell<bool>,
    /// Derive run counter (proj R37): the run whose draft is live. (`run?: number`: `0` is left out.)
    pub run: Cell<u32>,
    /// The derive's pending reached the leaves' readers (`wakeFamily`) and no landing has settled them yet: the next
    /// commit walks the family (`settleFamily`).
    pub _woke: Cell<bool>,
    /// A tracked reader of the leaves reads a flight the derive was served the committed value of (store.ts
    /// `pullFamily`, #4491): the derive's next pass reads plainly (projection.ts). (`w?: number`: `0` is left out.)
    pub w: Cell<u32>,
}

/// One setter's written keys (`interface WrittenKeys extends Set<PropertyKey>`); `u` is the batch's earlier setters'
/// (the fold's union), present only once a second setter writes the target. Compared by identity (`WK_ALL`).
#[derive(Default)]
pub struct WrittenKeys {
    /// the set itself
    pub keys: Set<PropertyKey>,
    pub u: Slot<Option<Obj<WrittenKeys>>>,
}

/// `StoreTarget`: the record behind a proxy (`store[$TARGET]`). The proxy's handler is store.rs's `Traps`, which
/// holds the target (Solid makes the target its own handler, `TargetShape.prototype = traps`).
pub struct StoreTarget {
    /// Committed backing: source object (shared) or owned clone.
    pub v: Slot<Object>,
    /// Pending backing for the current batch (`None` when settled) — the same object the container node stages
    /// (`k._pendingValue`).
    pub pb: Slot<Option<Object>>,
    /// cached: committed backing is another store's proxy (§7b chained).
    pub ch: Cell<bool>,
    /// live value-node count (deleted-key sweep fast-out in the fused walk).
    pub nc: Cell<u32>,
    /// Lazy per-property subscription nodes (slot nodes): `Object.create(null)` keyed by property key.
    pub n: Slot<Option<Map<PropertyKey, N>>>,
    /// Lazy per-key presence nodes (`in` tracks presence, not value — R13).
    pub h: Slot<Option<Map<PropertyKey, N>>>,
    /// live presence-node count (drops `h` without a key scan).
    pub hc: Cell<u32>,
    /// Lazy CONTAINER node: membership/iteration/`$TRACK`/`length` subscriptions (§6) and the backing's staging home
    /// (plan sec. 31.3).
    pub k: Slot<Option<N>>,
    /// Keys written through the traps by the current setter, the earlier setters' of the batch chained behind (`u`)
    /// until the fold commit: bounds the setter notify/hold-check to O(written) and to THIS setter's keys (D-8,
    /// #3743). `None` = no trap writes this batch (bulk paths fall back to the full scan); `WK_ALL` = bound unusable
    /// (array length write).
    pub wk: Slot<Option<Obj<WrittenKeys>>>,
    /// Lazy deep-witness node: `deep()` subscribes ONE node per record instead of one per path; write paths bump it
    /// only when it exists. Separate from `k` so $TRACK/mapArray never rerun on leaf value changes (R9).
    pub dk: Slot<Option<N>>,
    /// Parent target (path copying walks this at commit).
    pub u: Slot<Option<Obj<StoreTarget>>>,
    /// Property key of this target in the parent's backing.
    pub pk: Slot<Option<PropertyKey>>,
    /// The proxy for this target (stable outward identity); `None` only while `createTarget` builds it.
    pub px: Slot<Option<Object>>,
    /// An optimistic family's target (S2): the guess carrier arms apply. Set once at creation.
    pub o: Cell<bool>,
    /// Sticky descendants flag (§6d).
    pub d: Cell<bool>,
    /// Sticky accessors-seen flag: an own accessor property was observed on this target. Gates the fold diff's
    /// descriptor-safe path and the get trap's descriptor path.
    pub a: Cell<bool>,
    /// Accessor scan grade: 0 = not yet scanned, 1 = scanned, 2 = scanned and PLAIN DATA (`Object.prototype`, every
    /// own key an enumerable data property; unlocks the spread clone, bare-assignment overlay writes and flatten,
    /// #3360).
    pub sc: Cell<u8>,
    /// Own-key count: exact at scan, then bumped by set-trap writes of keys new to the container (an estimate for the
    /// overlay/clone choice only, #3360). Signed: the delete paths decrement it.
    pub kc: Cell<i32>,
    /// Pending backing is a prototype-chain OVERLAY of the committed backing (`Object.create(v)`): O(written) per
    /// flush instead of O(container) clones (#3044).
    pub ovl: Cell<bool>,
    /// Keys deleted in the overlay window (a prototype overlay cannot shadow a delete); `None` when none.
    pub del: Slot<Option<Set<PropertyKey>>>,
    /// Projection family, `None` for plain stores (§7b).
    pub _fam: Slot<Option<Obj<StoreFamily>>>,
    /// Shallow store root (values served raw).
    pub s: Cell<bool>,
    /// (natively) this target's entries in `WeakMap`s keyed by targets
    #[cfg(not(limonite))]
    pub _weak: port::Ephemerons,
}

/// natively a `WeakMap`'s entries under this key live in it (an ephemeron), so they die with it, as in JS
impl port::WeakKeyed for StoreTarget {
    #[cfg(not(limonite))]
    fn ephemerons(&self) -> Option<&port::Ephemerons> { Some(&self._weak) }
}

/// (not in the TypeScript) `v[$TARGET]`'s answer as a target: a `Value` holding an `Obj<StoreTarget>` (what the get
/// trap answers for `$TARGET`, and what a backing's `$OWNER` stamp holds), else `None` (`undefined`).
pub fn asTarget(v: &Value) -> Option<Obj<StoreTarget>> {
    if v.is::<Obj<StoreTarget>>() { Some(v.get::<Obj<StoreTarget>>()) } else { None }
}

port::thread_local! {
    /// `$OWNER`, the ownership stamp (#3360): every backing the store ALLOCATES (CoW clones, privatized committed
    /// backings) carries its owning target under this enumerable symbol (one property write instead of two weak
    /// registrations). Owned backings are never user-reachable (`snapshot` copies them, the traps hide the key), so
    /// every raw key walk skips `$OWNER`; ownership is answered by `isOwned`. Overlay drafts inherit the stamp.
    static OWNER_: Symbol = Symbol::new(Some(if cfg!(feature = "dev") { "STORE_OWNER" } else { "0" }));
    /// raw → target for plain (family-less) stores. Family stores use their own map so one raw can wrap once per
    /// family (§7b).
    static storeLookup_: WeakMap<Object, Obj<StoreTarget>> = WeakMap::new();
}
/// `$OWNER`
pub fn OWNER() -> Symbol { OWNER_.with(|s| s.clone()) }
/// `$OWNER` as a property key
pub fn OWNER_KEY() -> PropertyKey { PropertyKey::sym(&OWNER()) }
/// `storeLookup` (a handle)
pub fn storeLookup() -> WeakMap<Object, Obj<StoreTarget>> { storeLookup_.with(|m| m.clone()) }

/// `(t._fam?.map ?? storeLookup).set(raw, t)`
pub fn setLookup(raw: &Object, t: &Obj<StoreTarget>) {
    match t._fam.get() { Some(f) => f.map.set(raw.clone(), t.clone()), None => storeLookup().set(raw.clone(), t.clone()) }
}

/// (not in the TypeScript) `a === b` for two families, `null` being `None`
pub fn sameFam(a: Option<&Obj<StoreFamily>>, b: Option<&Obj<StoreFamily>>) -> bool {
    match (a, b) { (None, None) => true, (Some(a), Some(b)) => a.same(b), _ => false }
}

/// `raw[$OWNER] !== undefined` (a get on the raw: it can throw)
pub fn isOwned(raw: &Object) -> R<bool> { Ok(!raw.get(&OWNER_KEY())?.is_undefined()) }

/// The target wrapping `raw` in `fam` (or the plain lookup). An owned raw answers from its stamp; a user raw from the
/// map.
pub fn lookupTarget(raw: &Object, fam: Option<&Obj<StoreFamily>>) -> R<Option<Obj<StoreTarget>>> {
    let owner = asTarget(&raw.get(&OWNER_KEY())?);
    if let Some(owner) = owner { if sameFam(owner._fam.get().as_ref(), fam) { return Ok(Some(owner)) } }
    Ok(match fam { Some(f) => f.map.get(raw), None => storeLookup().get(raw) })
}

// TEST: `ingestedRaw: WeakSet<object> | null` (`__TEST__` oracle: every user object a target ingested), left out.

/// Test-tier oracle (INTERNALS §5): no write path ever mutates a user-provided (non-owned) object. Outside
/// `__TEST__` it returns at once.
pub fn devAssertNeverUserMutation(_target: &Object) -> R<()> {
    // TEST: `ingestedRaw.has(target) && !isOwned(target)` throws "store invariant: attempted mutation of a
    // user-provided object (not store-owned)" (`__TEST__` only; `ingestedRaw` is left out).
    Ok(())
}

/// Sticky descendants flag up the parent chain (§6d): adoption descends into a changed child pair only where a target
/// with nodes exists below.
pub fn markDescendants(target: &Obj<StoreTarget>) {
    let mut t = Some(target.clone());
    while let Some(c) = t {
        if c.d.get() { break }
        c.d.set(true);
        t = c.u.get();
    }
}

// OBSERVE: `storeOwners: WeakMap<StoreTarget, Owner | null>`, the owner in scope at `createStore` (attribution names
// and owner paths).

// ---- what the cycle collector follows (natively): every field holding a node, an object or a target
#[cfg(not(limonite))]
mod trace {
    use super::*;
    use gcmodule::Tracer;
    impl Trace for StoreFamily {
        fn trace(&self, t: &mut Tracer) {
            self._overlaid.trace(t); self.map.trace(t); self.node.trace(t); self.live.trace(t); self.key.trace(t);
            self.st.trace(t);
        }
        fn is_type_tracked() -> bool { true }
    }
    impl Trace for WrittenKeys {
        fn trace(&self, t: &mut Tracer) { self.u.trace(t) }
        fn is_type_tracked() -> bool { true }
    }
    impl Trace for StoreTarget {
        fn trace(&self, t: &mut Tracer) {
            self.v.trace(t); self.pb.trace(t); self.n.trace(t); self.h.trace(t); self.k.trace(t); self.wk.trace(t);
            self.dk.trace(t); self.u.trace(t); self.px.trace(t); self._fam.trace(t); self._weak.trace(t);
        }
        fn is_type_tracked() -> bool { true }
    }
}
impl port::WeakKeyed for StoreFamily {}
