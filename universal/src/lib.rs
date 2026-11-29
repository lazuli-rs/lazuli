//! Lazuli's universal renderer: Solid 2.0.4's `@solidjs/universal` (`packages/universal/src/universal.ts`), ported to
//! Rust close to the TypeScript on top of `lazuli-signals` and `port`, with Solid's names and structure kept (see
//! `../signals/PORTING.md`). `createRenderer(options)` builds a renderer for any host tree from the host's node
//! operations: the DOM on the web (`lazuli-signals-js` exposes it to JS), any Rust tree natively.
//! Based on Solid (MIT, Copyright (c) 2016-2025 Ryan Carniato; LICENSE-SOLID).
#![allow(non_snake_case, non_upper_case_globals, clippy::all)]

/// Element claims (Lazuli's, not Solid's): the router's link and form claims, through every renderer
pub mod claims;
pub mod component;
pub mod universal;

pub use component::{createComponent, dynamicCore, Component, DynamicOptions, TagArm};
pub use universal::{createRenderer, createRenderer_edge, Renderer, RendererEffectOptions, RendererOptions};
