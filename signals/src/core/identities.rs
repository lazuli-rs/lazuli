//! Port of `src/core/identities.ts`: deferred hydration's plain-signal identities. While on, a plain signal created
//! under an id-bearing owner is named `<owner id>~<n>`, n counting the plain signals (and plain store roots) created
//! under that owner in its current pass (`_depGen`; transparent owners defer to the nearest id-bearing one). The
//! server names the same signal the same way. Names live in a side table, not on the node.
//! A name's key is a [`Named`]: a node, or a plain store root's target (two side tables, one per kind).
#![allow(dead_code)]
use super::constants::CONFIG_TRANSPARENT;
use super::owner::getOwner;
use super::types::N;
use crate::store::target::StoreTarget;
use port::Obj;
use port::{Func, Slot, WeakMap};
use std::rc::Rc;

/// `[gen: number | undefined, n: number]`: `gen` is `None` for an owner that is not a computation
pub type Count = (Option<u32>, u32);

/// What the namer names (`node: object`): a plain signal, or a plain store root (its target)
#[derive(Clone, Copy)]
pub enum Named<'a> { Signal(&'a N), Store(&'a Obj<StoreTarget>) }

/// `(node: object) => void`
pub type SignalHook = Func<dyn Fn(Named<'_>)>;

port::thread_local! {
    /// `WeakMap<Owner, [gen, n]> | null`
    pub static counts: Slot<Option<WeakMap<N, Count>>> = const { Slot::new(None) };
    pub static names: WeakMap<N, String> = WeakMap::new();
    /// `names` for plain store roots
    pub static storeNames: WeakMap<Obj<StoreTarget>, String> = WeakMap::new();
    /// @internal Called with every plain signal `createSignal` makes (and plain store root) while set (the namer).
    /// Never set unless `setSignalIdentities` is called.
    pub static signalHook: Slot<Option<SignalHook>> = const { Slot::new(None) };
}

/// @internal The identity of a plain signal named while identities were on.
pub fn signalName(node: Option<Named<'_>>) -> Option<String> {
    match node? {
        Named::Signal(n) => names.with(|m| m.get(n)),
        Named::Store(t) => storeNames.with(|m| m.get(t)),
    }
}

fn identify(node: Named<'_>) {
    let Some(mut o) = getOwner() else { return };
    while (o._config.get() & CONFIG_TRANSPARENT) != 0 {
        match o._parent.get() { Some(p) => o = p, None => break }
    }
    let Some(id) = o.id.get().to_option() else { return };
    // `(o as any)._depGen`: undefined on an owner that is not a computation
    let gen = if o.is_computed() { Some(o._depGen.get()) } else { None };
    let counts_ = counts.with(|c| c.get()).expect("identities are on");
    let mut c = counts_.get(&o).filter(|c| c.0 == gen).unwrap_or((gen, 0));
    let sid = format!("{}~{}", id, c.1);
    c.1 += 1;
    counts_.set(o, c);
    // A store root named twice is one target under two server names: its writes cannot be attributed (an empty name).
    match node {
        Named::Signal(n) => names.with(|m| { let v = if m.has(n) { String::new() } else { sid }; m.set(n.clone(), v) }),
        Named::Store(t) => storeNames.with(|m| { let v = if m.has(t) { String::new() } else { sid }; m.set(t.clone(), v) }),
    }
}

/// @internal Name plain signals from now on (`on`), or stop.
pub fn setSignalIdentities(on: bool) {
    counts.with(|c| c.set(if on { Some(c.get().unwrap_or_else(WeakMap::new)) } else { None }));
    signalHook.with(|h| h.set(if on { Some(Func::from_rc(Rc::new(identify) as Rc<dyn Fn(Named<'_>)>)) } else { None }));
}

/// @internal Dev only: `watch` is called with every node read while set (the dev hook `onRead`). A no-op in prod.
pub fn setReadWatch(watch: Option<Func<dyn Fn(&N)>>) {
    if cfg!(feature = "dev") { super::dev::setOnRead(watch) }
}
