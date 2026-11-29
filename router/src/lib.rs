//! Lazuli's router. Apps use [`legacy`]'s (re-exported here): `<Router>`, `<Routes>`, `<Route>`, `<A>`, `use_param`.
//! Solid Router 2.0 is being ported beside it, file by file, close to its source (PORTING.md). Phase 1 (matching and
//! navigation) is done: `types`, `utils`, `routing`'s route tables, `lifecycle`, `routers::history`. In phase 2 the
//! port takes legacy's place.
#![allow(non_snake_case, non_upper_case_globals)]
mod legacy;
pub use legacy::*;
/// `routes! { .. }`: the app's route tree (`app.rs`; the macro is lazuli-macros' `routes.rs`)
pub use lazuli_macros::routes;
#[doc(hidden)]
pub use lazuli as __lazuli;
#[doc(hidden)]
pub use port as __port;
/// (`routes!`'s) the impls of a paths node struct: its href, a `navigate` target, an attribute value
#[doc(hidden)]
#[macro_export]
macro_rules! __path_node {
    ($name:ident) => {
        impl ::std::fmt::Display for $name { fn fmt(&self, f: &mut ::std::fmt::Formatter) -> ::std::fmt::Result { ::std::fmt::Display::fmt(&self.0, f) } }
        impl ::std::ops::Deref for $name { type Target = $crate::paths::Path; fn deref(&self) -> &$crate::paths::Path { &self.0 } }
        impl ::std::convert::From<$name> for $crate::types::NavigateTo { fn from(p: $name) -> Self { (&p.0).into() } }
        impl ::std::convert::From<&$name> for $crate::types::NavigateTo { fn from(p: &$name) -> Self { (&p.0).into() } }
        impl $crate::__lazuli::view::AttrValue for $name { fn to_attr(&self) -> $crate::__port::Value { $crate::__lazuli::view::AttrValue::to_attr(&self.0) } }
        impl $crate::__lazuli::view::Attr for $name {
            fn set_on(self, r: &$crate::__lazuli::universal::Renderer, n: &$crate::__port::Value, name: &'static str) -> $crate::__lazuli::R<()> { $crate::__lazuli::view::Attr::set_on(self.0, r, n, name) }
        }
    };
}
pub mod app;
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
