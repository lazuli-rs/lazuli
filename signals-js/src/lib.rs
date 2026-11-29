//! Solid 2.0's JS API (`@solidjs/signals`) on top of `lazuli-signals`: what JS code, and Solid's own test suite,
//! import. Each export keeps Solid's JS signature (overloads decided with `typeof`, as Solid does) and converts at the
//! edge: JS values become `Value`s (`JsAny`) and come back as the same JS values; a JS function is called through
//! js-sys, and what it throws comes back as an `Err` with the same JS value; a Rust error (`NotReadyError`, ...) goes
//! out as an instance of the exported JS class carrying the Rust error, so the same object coming back through user
//! code is the same error to the core.
//!
//! With the `router` feature (the default), Solid Router 2.0's exports too, on lazuli-router's port (router/: so far
//! `utils.ts`), for Solid Router's own tests (harness/solid-router).
//!
//! Done: every export of `src/index.ts` that lazuli-signals ports, but stores and the dev/observe tiers (exports.rs
//! says what is left out); and `@solidjs/universal`'s `createRenderer` (lazuli-universal; universal.rs).
#![allow(non_snake_case)]
// (its conversions are public, re-exported below: the edge other JS builds of Lazuli's ports use, as
// lazuli-router-js does)
#[cfg(limonite)]
mod web;
#[cfg(limonite)]
mod exports;
#[cfg(limonite)]
mod dev_exports;
#[cfg(limonite)]
mod universal;
#[cfg(all(limonite, feature = "router"))]
pub mod router;
#[cfg(all(limonite, feature = "kobalte"))]
pub mod kobalte;
#[cfg(limonite)]
pub use web::*;
#[cfg(limonite)]
pub use exports::*;
#[cfg(limonite)]
pub use universal::*;
