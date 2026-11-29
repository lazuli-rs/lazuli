//! Lazuli's router. Apps use [`legacy`]'s (re-exported here): `<Router>`, `<Routes>`, `<Route>`, `<A>`, `use_param`.
//! Solid Router 2.0 is being ported beside it, file by file, close to its source (PORTING.md). Phase 1 (matching and
//! navigation) is done: `types`, `utils`, `routing`'s route tables, `lifecycle`, `routers::history`. In phase 2 the
//! port takes legacy's place.
#![allow(non_snake_case, non_upper_case_globals)]
mod legacy;
pub use legacy::*;
pub mod claims;
pub mod data;
pub mod lifecycle;
pub mod paths;
pub mod pending;
pub mod preload;
pub mod preloadRoute;
pub mod routers;
pub mod routing;
pub mod types;
pub mod utils;
