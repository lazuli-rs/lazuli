//! Solid 2.0's JS API (`@solidjs/signals`) on top of `lazuli-signals`: what JS code, and Solid's own test suite,
//! import. Each export keeps Solid's JS signature (overloads decided with `typeof`, as Solid does) and converts at the
//! edge: JS values become `Value`s (`JsAny`) and come back as the same JS values; a JS function is called through
//! js-sys, and what it throws comes back as an `Err` with the same JS value; a Rust error (`NotReadyError`, ...) goes
//! out as an instance of the exported JS class carrying the Rust error, so the same object coming back through user
//! code is the same error to the core.
//!
//! Done: every export of `src/index.ts` that lazuli-signals ports, but stores and the dev/observe tiers (exports.rs
//! says what is left out); and `@solidjs/universal`'s `createRenderer` (lazuli-universal; universal.rs).
#![allow(non_snake_case)]
#[cfg(limonite)]
mod web;
#[cfg(limonite)]
mod exports;
#[cfg(limonite)]
mod dev_exports;
#[cfg(limonite)]
mod universal;
#[cfg(limonite)]
pub use web::*;
#[cfg(limonite)]
pub use exports::*;
#[cfg(limonite)]
pub use universal::*;
