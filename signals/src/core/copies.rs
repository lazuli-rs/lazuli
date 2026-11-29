//! Port of `src/core/copies.ts` (development tier): duplicate-copy detection.
//!
//! Two copies of Solid on a page are only a bug when they meet: one copy's code runs inside the other's computation
//! and finds no owner or listener of its own. Every copy from 2.0 on shares one global record, `Solid$$copies`
//! (`copies`: each copy adds 1 when it loads; `running`: while `copies > 1`, the copy running names itself there).
//! Its shape is a contract between all versions of Solid and never changes.
//!
//! Natively there is one copy in a program, so the record is this thread's own (`copies` is 1 and every check
//! returns at once). Compiled to JS it must be the real `globalThis.Solid$$copies`, which `port` cannot reach yet.
#![allow(non_snake_case, dead_code)]
use super::{Global, R};
use port::{Obj, Slot};
use std::cell::Cell;

/// `SolidCopy`: what a copy names itself with, compared by identity
pub struct SolidCopy {
    /// This copy has created a root of its own (it renders by itself).
    pub rooted: Cell<bool>,
}

/// `SolidCopies`: the shared record, `globalThis.Solid$$copies`
pub struct SolidCopies {
    pub copies: Cell<u32>,
    pub running: Slot<Option<Obj<SolidCopy>>>,
}

#[cfg(not(limonite))]
mod trace {
    use super::*;
    use gcmodule::Tracer;
    impl port::Trace for SolidCopy {}
    impl port::Trace for SolidCopies {
        fn trace(&self, t: &mut Tracer) { self.running.trace(t) }
        fn is_type_tracked() -> bool { true }
    }
}

port::thread_local! {
    static THIS_COPY: Obj<SolidCopy> = Obj::new(SolidCopy { rooted: Cell::new(false) });
    pub static warned: Cell<bool> = const { Cell::new(false) };
    /// `shared` (set only in dev): `globalThis.Solid$$copies ||= { copies: 0, running: undefined }`, then
    /// `shared.copies++` as this copy loads. GLOBAL: a thread-local for now (natively one copy: `copies` is 1).
    pub static shared: Slot<Option<Obj<SolidCopies>>> = Slot::new(if cfg!(feature = "dev") {
        Some(Obj::new(SolidCopies { copies: Cell::new(1), running: Slot::new(None) }))
    } else {
        None
    });
}
/// `COPY`: this copy's `SolidCopy`
pub fn COPY() -> Obj<SolidCopy> { THIS_COPY.with(|c| c.clone()) }

/// `console.warn`s the multiple-copies message once. (Port has no console facade yet: stderr.)
fn warnOnce(detail: &str) {
    if warned.get() { return }
    warned.set(true);
    eprintln!("You appear to have multiple instances of Solid: {detail} Make sure every package resolves the same solid-js (e.g. `resolve.dedupe` in Vite) and that libraries keep solid-js external.");
}

/// `!__DEV__ || shared.copies < 2`
fn single() -> bool { !cfg!(feature = "dev") || shared.get().map_or(true, |s| s.copies.get() < 2) }
/// `shared` (set whenever `single()` is false)
fn record() -> Obj<SolidCopies> { shared.get().unwrap() }
/// `x !== COPY`
fn notThis(x: &Option<Obj<SolidCopy>>) -> bool { !x.as_ref().is_some_and(|c| c.same(&COPY())) }

pub fn markCopyRooted() { COPY().rooted.set(true) }

/// Marks this copy as the one running; returns the slot's previous value. A nested run of the same copy (most runs
/// inside a flush) only reads the slot.
pub fn enterCopy() -> Option<Obj<SolidCopy>> {
    if single() { return Some(COPY()) }
    let shared_ = record();
    let prev = shared_.running.get();
    if notThis(&prev) { shared_.running.set(Some(COPY())) }
    prev
}

pub fn exitCopy(prev: Option<Obj<SolidCopy>>) {
    if notThis(&prev) { record().running.set(prev) }
}

/// @internal Runs `fn` with this copy marked as the one running.
pub fn runAsSolidCopy<T>(f: impl FnOnce() -> R<T>) -> R<T> {
    if single() { return f() }
    let prev = enterCopy();
    let r = f();
    exitCopy(prev);
    r
}

/// @internal An ownerless component or context read: warns if another copy is running.
pub fn checkForeignOwnerless() {
    if single() { return }
    let running = record().running.get();
    if running.is_some() && notThis(&running) {
        warnOnce("a component or useContext() from one copy ran inside a component rendered by another, so it has no owner and will not react or find its providers.");
    }
}

/// An untracked read: warns if another copy's computation is running, unless both copies render through roots of
/// their own (an app calling into an isolated copy's API, which reads its own state untracked by design).
pub fn checkForeignRead() {
    if single() { return }
    let running = record().running.get();
    if let Some(r) = &running {
        if notThis(&running) && !(r.rooted.get() && COPY().rooted.get()) {
            warnOnce("a signal or store from one copy was read inside a computation of another, so the read is not tracked and will not update.");
        }
    }
}
