//! Solid Router 2.0's JS exports (`@solidjs/router`'s modules) on lazuli-router's port, one file per TypeScript file
//! (router/PORTING.md, phase 1: utils, routing's route tables, lifecycle, routers/history)
pub mod factory;
pub mod history;
pub mod lifecycle;
pub mod routing;
pub mod utils;
pub use factory::*;
pub use history::*;
pub use lifecycle::*;
pub use routing::*;
pub use utils::*;
