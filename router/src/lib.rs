//! Lazuli's router. Apps use [`legacy`]'s (re-exported here): `<Router>`, `<Routes>`, `<Route>`, `<A>`, `use_param`.
//! Solid Router 2.0 is being ported beside it, file by file, close to its source (PORTING.md): `types`, `utils` and `routing`'s route
//! tables so far (phase 1: matching and navigation); in phase 2 the port takes legacy's place.
#![allow(non_snake_case, non_upper_case_globals)]
mod legacy;
pub use legacy::*;
pub mod routing;
pub mod types;
pub mod utils;
