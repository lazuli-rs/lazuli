//! Port of `src/store/edges.ts`: deferred hydration, dependency edges for stores. Only the frames client uses this
//! module.
//!
//! A plain store root (`createStore` over an object) is named like a plain signal (core/identities.rs: `<owner
//! id>~<n>`, on the same count), and the whole store goes by that one name: the server records it for any read of the
//! store, at any depth, and a setter call on the store — on its root or on a proxy nested in it — is a write to it.
//! Its readers mount at the setter's entry, before the draft runs, as a plain signal's do.
#![allow(non_snake_case, dead_code)]
use crate::core::constants::CONFIG_SLOT_NODE;
use crate::core::identities::{signalName, Named};
use crate::core::types::N;
use crate::core::R;
use crate::store::store::hostOf;
use crate::store::target::{asTarget, StoreTarget};
use crate::store::types::TARGET_KEY;
use port::{Obj, Object, Value};

/// @internal The name of the store `x` belongs to — `x` a store proxy (a setter's entry; the proxy `Object` as a
/// `Value`) or one of its property nodes (the setter notifying it; `Value::with_eq(node)`) — or `None` when it has
/// none or it cannot be placed: a projection or optimistic family, a store chained over another store's proxy, a root
/// named twice, or a proxy reached through a store other than the one it was named as the root of. (`x[$TARGET]` is a
/// get through the proxy: it can throw.)
pub fn storeName(x: Option<&Value>) -> R<Option<String>> {
    let Some(x) = x else { return Ok(None) };
    let t: Option<Obj<StoreTarget>> = if x.is::<N>() {
        let n = x.get::<N>();
        if n._config.get() & CONFIG_SLOT_NODE != 0 { hostOf(&n) } else { None }
    } else {
        match Object::from_value(x) { Some(o) => asTarget(&o.get(&TARGET_KEY())?), None => None }
    };
    let Some(mut t) = t else { return Ok(None) };
    // Up to the root; a target on the way named as a root of its own is one object in two stores.
    while let Some(u) = t.u.get() {
        if t._fam.with(|f| f.is_some()) || t.ch.get() || signalName(Some(Named::Store(&t))).is_some() { return Ok(None) }
        t = u;
    }
    if t._fam.with(|f| f.is_some()) || t.ch.get() { return Ok(None) }
    Ok(signalName(Some(Named::Store(&t))).filter(|s| !s.is_empty()))
}
