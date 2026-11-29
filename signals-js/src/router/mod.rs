//! Solid Router 2.0's JS exports (`@solidjs/router`'s modules) on lazuli-router's port, one file per TypeScript file
//! (router/PORTING.md: phase 1 so far)
pub mod routing;
pub mod utils;
pub use routing::*;
pub use utils::*;
