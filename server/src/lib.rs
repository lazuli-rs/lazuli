//! Server functions for Lazuli, with Dioxus 0.8's syntax (README.md says what is taken from Dioxus and why).
//!
//! ```text
//! use lazuli_server::{get, post, ServerFnError};
//!
//! #[get("/api/todos?page&limit")]
//! pub async fn list_todos(page: u32, limit: Option<u32>) -> Result<Vec<Todo>, ServerFnError> { .. }
//!
//! #[post("/api/todos")]
//! pub async fn add_todo(title: String) -> Result<Todo, ServerFnError> { .. }
//! ```
//!
//! App code calls `list_todos(1, None).await` the same everywhere. Built with the app's `server` feature
//! (`server = ["lazuli-server/server"]`) the function runs as written, and [`router()`] serves it over HTTP (axum).
//! Built without it (the browser through limonite, or a native app) it is an HTTP call to the server at [`base_url`]
//! (the page's origin on the web), made with port's `fetch`.
//!
//! Path parameters (`/{id}`, a last `/{*rest}`) are any `Display` type on the client and any `Deserialize` one on
//! the server; query parameters (`?page&limit`, `?name=binding`, or a whole struct as `?{params}`) and the other
//! arguments (a JSON object of them, the request's body; `GET` has none) are serde types.
mod action;
#[cfg(feature = "server")]
mod flash;
mod client;
mod data;
mod error;
pub mod json;
mod query;
#[cfg(feature = "server")]
mod server;

pub use action::{action, server_action, Action, FormFunction, Submitted};
#[cfg(feature = "server")]
pub use flash::{flash_of, CLEAR_FLASH, FLASH_COOKIE};
pub use client::{base_url, set_base_url};
pub use data::{resource, Loaded, Resource};
pub use query::{query, LoadFailed, Query};
pub use error::{redirect, ErrorDetails, ErrorPayload, RequestError, ServerFnError, ServerFnResult};
pub use lazuli_server_macros::{delete, get, patch, post, put};
#[cfg(feature = "server")]
pub use server::{router, server_functions, ServerFunction};
#[cfg(feature = "server")]
pub use axum;

/// `revalidate(keys)`: the queries these keys name (a query's name, or an entry's key) load again. Inside a server
/// function its response says so (`X-Revalidate`), and the query or action that called it revalidates just those
/// (rather than every query, an action's default); anywhere else the router's cache revalidates them now.
pub fn revalidate<I: IntoIterator<Item = S>, S: Into<String>>(keys: I) {
    let keys: Vec<String> = keys.into_iter().map(Into::into).collect();
    #[cfg(feature = "server")]
    if server::declare_revalidate(&keys) { return }
    let _ = lazuli_router::data::query::revalidate(Some(&keys), true);
}

/// What the macro's expansion uses
#[doc(hidden)]
pub mod __private {
    pub use crate::client::{call, decode, json_body, push_segment, push_wildcard, query_string};
    pub use serde;
    #[cfg(feature = "server")]
    pub use crate::server::{body, error_response, method_router, respond, respond_with, Body, FormPost, Json, Path, Query, ServerFunction};
    #[cfg(feature = "server")]
    pub use axum::extract::Request;
    #[cfg(feature = "server")]
    pub use axum::routing::MethodRouter;
    #[cfg(feature = "server")]
    pub use inventory;
}
