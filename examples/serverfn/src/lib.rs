//! Server functions with Lazuli: `api` is shared by the server and the client app (`app`).
pub mod api;
#[cfg(feature = "app")]
pub mod app;
