//! `src/core/`
pub mod constants;
pub mod action;
pub mod context;
pub mod copies;
pub mod effect;
pub mod error;
pub mod error_hooks;
pub mod external;
pub mod guesses;
pub mod identities;
pub mod lanes;
pub mod seat;
pub mod truth;
pub mod verdict;
pub mod graph;
pub mod heap;
pub mod owner;
pub mod scheduler;
pub mod types;
#[allow(clippy::module_inception)]
pub mod core;
pub mod r#async;
pub mod dev;

use port::{Slot, Thrown};
use std::cell::Cell;
use std::thread::LocalKey;

/// What a function that can `throw` returns
pub type R<T> = Result<T, Thrown>;

/// A module-level `let` in the TypeScript: a thread-local here, read with `.get()` and assigned with `.set()`
pub trait Global<T> {
    fn get(&'static self) -> T;
    fn set(&'static self, v: T);
}
impl<T: Clone + 'static> Global<T> for LocalKey<Slot<T>> {
    fn get(&'static self) -> T { self.with(|s| s.get()) }
    fn set(&'static self, v: T) { self.with(|s| s.set(v)) }
}
impl<T: Copy + 'static> Global<T> for LocalKey<Cell<T>> {
    fn get(&'static self) -> T { self.with(|s| s.get()) }
    fn set(&'static self, v: T) { self.with(|s| s.set(v)) }
}

/// A part of Solid not ported yet: fails at once, naming it, rather than doing something else
#[track_caller]
pub fn unported(what: &str) -> ! { panic!("lazuli: not ported yet: {what}") }
