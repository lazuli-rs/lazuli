//! Lazuli's reactive core: Solid 2.0.4's `@solidjs/signals`, ported to Rust close to the TypeScript, on top of `port`.
//! Each module is the port of the TypeScript file of the same name (`src/core/heap.ts` → `core/heap.rs`), with
//! Solid's names kept, so every function can be read side by side with the original. See PORTING.md.
//! Based on Solid (MIT, Copyright (c) 2016-2025 Ryan Carniato; LICENSE-SOLID).
#![allow(non_snake_case, non_upper_case_globals, clippy::all)]
// (scheduler.ts has ~58 module-level variables in one port::thread_local! block)
#![recursion_limit = "512"]

pub mod core;
pub mod affects;
pub mod affects_marks;
pub mod store;
pub mod boundaries;
pub mod deferred;
pub mod from;
pub mod map;
pub mod reveal;
pub mod signals;
