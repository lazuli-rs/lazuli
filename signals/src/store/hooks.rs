//! Port of `src/store/hooks.ts`: the engine's optional-machinery slots, in a module of their own so an installer
//! reaches them without importing store.rs (whose `install` installs the engine): the store half of `affects()`
//! installs through here from `affects()`, and an app without stores carries none of the engine. A slot no installer
//! reaches stays `None`.
//!
//! Each interface is a struct of function fields (the object literal its installer passes), as scheduler.rs's hooks
//! are `Func`s.
#![allow(non_snake_case, dead_code)]
use crate::core::scheduler::{NodePredicate, Tx};
use crate::core::types::N;
use crate::core::{Global, R};
use crate::store::target::{StoreFamily, StoreTarget};
use crate::store::types::KeyFn;
use port::{Descriptor, Func, Obj, Object, PropertyKey, Slot, Value};

/// The optimistic machinery (optimistic.ts, S4), installed when it loads — a plain store pays nothing for it (#2883):
/// the plain paths reach it only through a family with `opt` set, which only `createOptimisticStore` sets.
#[derive(Clone)]
pub struct OptHooks {
    /// A user setter's draft on an optimistic family: a clone of the writer's view (a staging already on the target
    /// is set aside).
    pub draft: Func<dyn Fn(&Obj<StoreTarget>) -> R<Object>>,
    /// The setter's exit: the draft becomes guesses; returns the staging the draft set aside (`None`: none).
    pub writes: Func<dyn Fn(&Obj<StoreTarget>, &Object) -> R<Option<Object>>>,
    /// `src` with the lanes' values over it (`writer`, default `false`: the next write's base — the unflushed guesses
    /// too).
    pub view: Func<dyn Fn(&Obj<StoreTarget>, &Object, bool) -> R<Object>>,
    /// The flush's commit: targets no lane holds leave `_overlaid`.
    pub sweep: Func<dyn Fn() -> R<()>>,
    /// S2 — the carrier arms, each a no-op for a target with no live guess: a key read served through the carrier
    /// (`NOT_PENDING`: `None`).
    pub read: Func<dyn Fn(&Obj<StoreTarget>, &PropertyKey) -> R<Option<Value>>>,
    /// A setter's draft read `key`: a live guess of it is one a guess written next derives from (#4788); `shape`
    /// (default `false`): a presence read of `key`, or enumeration (`key` `None`), of the key set (#4812).
    pub drafted: Func<dyn Fn(&Obj<StoreTarget>, Option<&PropertyKey>, bool) -> R<()>>,
    /// A presence read (`None` is `undefined`: no guess).
    pub has: Func<dyn Fn(&Obj<StoreTarget>, &PropertyKey) -> R<Option<bool>>>,
    /// A descriptor: `None` is `undefined` (no guess), `Some(None)` is `null` (the key is absent in the guess).
    pub descriptor: Func<dyn Fn(&Obj<StoreTarget>, &PropertyKey, bool) -> R<Option<Option<Descriptor>>>>,
    /// The frame an enumeration reads (`NOT_PENDING`: `None`).
    pub frame: Func<dyn Fn(&Obj<StoreTarget>) -> R<Option<Object>>>,
    /// Whether a landing on `key` is the carrier's to tell (the key's leaf is silent).
    pub covers: Func<dyn Fn(&Obj<StoreTarget>, &PropertyKey, bool) -> R<bool>>,
    /// A landing's truth judged against the live carriers.
    pub judge: Func<dyn Fn(&Obj<StoreTarget>, &Object) -> R<()>>,
    /// A user's `reconcile` on an optimistic family: the keyed diff written into the draft (the proxy).
    pub reconcile: Func<dyn Fn(&Object, &Object, Option<KeyFn>) -> R<()>>,
    /// The derive's draft wrote `pb` on `t`: the new object at a guessed row's slot (by key in a keyed list) is
    /// adopted by that row's target (`viewed`, default `false`).
    pub pair: Func<dyn Fn(&Obj<StoreTarget>, &Object, bool) -> R<()>>,
    /// The derive of `fam` went in flight (#4336): a new question asked over the family's guesses is judged by its
    /// reads (`stands`) and at the seam (`park`). Returns, for a `refresh()`, the leaves its wake skips.
    pub ask: Func<dyn Fn(&Obj<StoreFamily>) -> R<Option<NodePredicate>>>,
    /// The flush parks with `t`: a guess a frame still reads, over a family asked a new question this flush, holds
    /// `t` with its action (D-34).
    pub park: Func<dyn Fn(&Tx) -> R<()>>,
    /// A read of `t` while its family's derive is in flight: the family's guesses stand in for the flight (no
    /// suspension).
    pub stands: Func<dyn Fn(&Obj<StoreTarget>) -> R<bool>>,
}

port::thread_local! {
    /// Set before any family is optimistic (`fam.opt`): a call site checks the hooks first, so a build without
    /// optimistic.rs never takes the arm.
    pub static optHooks: Slot<Option<OptHooks>> = const { Slot::new(None) };
}
pub fn installOptHooks(hooks: OptHooks) { optHooks.set(Some(hooks)) }

/// The store half of `affects()` (store/affects.ts), installed by the first store-targeted declaration: a node born on
/// a covered record inherits the live mark; an untracked verdict probe through a record with no node is witnessed.
#[derive(Clone)]
pub struct AffectsHooks {
    pub _born: Func<dyn Fn(&Obj<StoreTarget>, &N, &PropertyKey) -> R<()>>,
    pub _witness: Func<dyn Fn(&Obj<StoreTarget>, Option<&PropertyKey>) -> R<()>>,
}

port::thread_local! {
    pub static affectsHooks: Slot<Option<AffectsHooks>> = const { Slot::new(None) };
}
pub fn installAffectsHooks(hooks: AffectsHooks) { affectsHooks.set(Some(hooks)) }
