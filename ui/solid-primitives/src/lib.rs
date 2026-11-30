//! Solid Primitives (solidjs-community/solid-primitives, the Solid 2.0 releases Kobalte e3b5697 installs), ported to
//! Rust close to their source as Kobalte's port needs them (ui/PORTING.md): a module per package, the packages'
//! names. So far: `utils` 7.0.1 (what the others use), `controlled-signal` 1.0.0, `presence` 1.1.0, `props` 4.0.0
//! (`combineStyle`).
//! Based on Solid Primitives (MIT, Copyright (c) 2021 Solid Primitives Working Group; LICENSE-SOLID-PRIMITIVES).
#![allow(non_snake_case, non_upper_case_globals)]

pub mod controlled_signal;
pub mod presence;
pub mod props;
pub mod utils;
