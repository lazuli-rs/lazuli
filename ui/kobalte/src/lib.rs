//! Kobalte 2.0 (`@kobalte/core`, kobaltedev/kobalte at e3b5697), ported to Rust close to its source: one module per
//! TypeScript file, Kobalte's names, its components over props objects as Solid's are (`lazuli::props`). See
//! `ui/PORTING.md` for what is ported and where the port differs.
//! Based on Kobalte (MIT, Copyright (c) 2026 jer3m01; LICENSE-KOBALTE.md), and through it on react-spectrum, Radix
//! UI and ariakit, as each file credits.
#![allow(non_snake_case)]

pub mod button;
pub mod collapsible;
pub mod polymorphic;
pub mod primitives;
pub mod separator;
pub mod utils;

/// JS's `Error` (Kobalte throws plain errors), shown as JS shows one
#[derive(Clone, PartialEq, Eq)]
pub struct Error(pub String);
impl std::fmt::Debug for Error { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("Error: ")?; f.write_str(&self.0) } }
pub(crate) fn error(m: &str) -> port::Thrown { port::Thrown::new(Error(m.to_string())) }
