//! Solid Router 2.0's JS exports (`@solidjs/router`'s modules) on lazuli-router's port, one file per TypeScript file
//! (router/PORTING.md: phase 1's utils, routing's route tables, lifecycle, routers/history; phase 2's router; phase 3's
//! data/query and data/action)
pub mod action;
pub mod factory;
pub mod history;
pub mod lifecycle;
pub mod query;
pub mod routing;
pub mod utils;
pub use action::*;
pub use factory::*;
pub use history::*;
pub use lifecycle::*;
pub use query::*;
pub use routing::*;
pub use utils::*;
