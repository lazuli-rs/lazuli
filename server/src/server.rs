//! The server side (feature `server`): each server function's axum handler, registered with inventory by the
//! macro, and [`router`] collecting them. Registration as in dioxus-server 0.8.0-alpha.4 (`serverfn.rs`:
//! `ServerFunction`, `inventory::Collect`); the handlers are plain axum handlers (`Send`), with no Dioxus context.
use crate::error::{ErrorPayload, ServerFnError};
use axum::extract::{FromRequest, FromRequestParts};
use axum::http::{header, request::Parts, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodFilter, MethodRouter};
use serde::{de::DeserializeOwned, Serialize};

/// One server function: its method, its axum path (`/api/todos/{id}`), and how to make its handler
pub struct ServerFunction { method: &'static str, path: &'static str, handler: fn() -> MethodRouter }
impl ServerFunction {
    pub const fn new(method: &'static str, path: &'static str, handler: fn() -> MethodRouter) -> ServerFunction { ServerFunction { method, path, handler } }
    pub fn method(&self) -> &'static str { self.method }
    pub fn path(&self) -> &'static str { self.path }
    /// its handler, to mount by hand
    pub fn method_router(&self) -> MethodRouter { (self.handler)() }
}
inventory::collect!(ServerFunction);

/// Every server function linked into this program, by path then method
pub fn server_functions() -> Vec<&'static ServerFunction> {
    let mut v: Vec<_> = inventory::iter::<ServerFunction>.into_iter().collect();
    v.sort_by_key(|f| (f.path, f.method));
    v
}

/// An axum `Router` serving every server function (functions sharing a path are one route, by method). Merge it
/// into the app's own router, or serve it as it is.
///
/// Panics when no server function is linked into the program: the functions are registered by the crate that
/// declares them, and a binary that never uses that crate (a `src/bin/server.rs` of a library) leaves it out; `use
/// my_app as _;` in the binary links it.
pub fn router() -> axum::Router {
    let mut r = axum::Router::new();
    let fns = server_functions();
    assert!(!fns.is_empty(), "lazuli_server::router(): no server functions are linked into this program; if they are declared in a library crate, the binary must use it (`use my_app as _;`)");
    let mut i = 0;
    while i < fns.len() {
        let path = fns[i].path;
        let mut mr = fns[i].method_router();
        i += 1;
        while i < fns.len() && fns[i].path == path { mr = mr.merge(fns[i].method_router()); i += 1 }
        r = r.route(path, mr);
    }
    r
}

/// (macro) a handler on `method` only
pub fn method_router<H: axum::handler::Handler<T, ()>, T: 'static>(method: &str, h: H) -> MethodRouter {
    let filter = match method { "GET" => MethodFilter::GET, "POST" => MethodFilter::POST, "PUT" => MethodFilter::PUT, "PATCH" => MethodFilter::PATCH, "DELETE" => MethodFilter::DELETE, m => panic!("lazuli-server: no method filter for {m}") };
    axum::routing::on(filter, h)
}

tokio::task_local! {
    /// the keys the running server function said to revalidate (`revalidate(..)` inside it)
    static REVALIDATE: std::cell::RefCell<Vec<String>>;
}
/// (inside a server function's handler) the keys its response tells the client to revalidate; `false` outside one
pub(crate) fn declare_revalidate(keys: &[String]) -> bool { REVALIDATE.try_with(|r| r.borrow_mut().extend(keys.iter().cloned())).is_ok() }

/// `@solidjs/web`'s `REDIRECT_HEADER`: a redirect, masked to 200 for the client's transport, as `<status> <location>`
pub const REDIRECT_HEADER: &str = "x-server-function-redirect";
/// `@solidjs/web`'s `REVALIDATE_HEADER`: the keys a response revalidates, comma-separated
pub const REVALIDATE_HEADER: &str = "x-revalidate";

/// (macro) runs the function and answers with its result and what it declared: a redirect masked to 200 with its
/// target in `X-Server-Function-Redirect` (as Solid's transport masks one), the keys it revalidates in `X-Revalidate`.
/// A browser's own form post (`form`: no script submitted it) is answered as Solid answers one: `303` back to the page
/// it came from (or to the function's redirect), the outcome in a one-shot flash cookie the next render reads.
pub async fn respond_with<T: Serialize>(f: impl std::future::Future<Output = Result<T, ServerFnError>> + Send, form: Option<FormPost>) -> Response {
    let (r, keys) = REVALIDATE.scope(std::cell::RefCell::new(Vec::new()), async {
        let r = f.await;
        (r, REVALIDATE.with(|k| k.borrow().clone()))
    }).await;
    if let Some(form) = form { return crate::flash::answer(form, r) }
    let mut resp = match r {
        Err(ServerFnError::Redirect { status, location }) => {
            let mut resp = json(StatusCode::OK, "null".into());
            if let Ok(v) = HeaderValue::from_str(&format!("{status} {location}")) { resp.headers_mut().insert(REDIRECT_HEADER, v); }
            resp
        }
        r => respond(r),
    };
    if !keys.is_empty() { if let Ok(v) = HeaderValue::from_str(&keys.join(",")) { resp.headers_mut().insert(REVALIDATE_HEADER, v); } }
    resp
}

/// (macro) the function's result as a response: `Ok` as JSON (200); `Err` with its status and an `ErrorPayload`
pub fn respond<T: Serialize>(r: Result<T, ServerFnError>) -> Response {
    match r {
        Ok(v) => match serde_json::to_string(&v) {
            Ok(body) => json(StatusCode::OK, body),
            Err(e) => error_response(ServerFnError::Response(e.to_string()), None),
        },
        Err(e) => error_response(e, None),
    }
}
/// an error as a response, with its own status unless `status` is given
pub fn error_response(e: ServerFnError, status: Option<StatusCode>) -> Response {
    let status = status.unwrap_or_else(|| StatusCode::from_u16(e.code()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR));
    let p = ErrorPayload { message: e.to_string(), code: status.as_u16(), data: Some(e) };
    json(status, serde_json::to_string(&p).unwrap_or_else(|_| "{\"message\":\"Internal Server Error\",\"code\":500}".into()))
}
fn json(status: StatusCode, body: String) -> Response {
    let mut r = (status, body).into_response();
    r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    r
}

/// A browser's own form post to a server function (no script submitted it): where it came from, and its fields
pub struct FormPost { pub path: &'static str, pub referer: Option<String>, pub fields: Vec<(String, String)> }

/// (macro) a body as JSON (the client's call) or as a browser form's fields (`application/x-www-form-urlencoded`:
/// a form posted without a script), and in that case the post, for the answer
pub struct Body<T>(pub T, pub Option<FormPost>);
/// (macro) [`Body`] for a function at `path`
pub async fn body<T: DeserializeOwned>(path: &'static str, req: axum::extract::Request) -> Result<Body<T>, Response> {
    let form = req.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|c| c.starts_with("application/x-www-form-urlencoded"));
    if !form {
        return match axum::Json::<T>::from_request(req, &()).await {
            Ok(j) => Ok(Body(j.0, None)),
            Err(e) => Err(error_response(ServerFnError::Args(e.body_text()), Some(e.status()))),
        };
    }
    let referer = req.headers().get(header::REFERER).and_then(|v| v.to_str().ok()).map(str::to_string);
    let bytes = match axum::body::to_bytes(req.into_body(), 1 << 20).await {
        Ok(b) => b,
        Err(e) => return Err(error_response(ServerFnError::Args(e.to_string()), Some(StatusCode::BAD_REQUEST))),
    };
    let text = String::from_utf8_lossy(&bytes);
    let fields: Vec<(String, String)> = serde_urlencoded::from_str(&text).unwrap_or_default();
    match serde_urlencoded::from_str::<T>(&text) {
        Ok(v) => Ok(Body(v, Some(FormPost { path, referer, fields }))),
        Err(e) => Err(error_response(ServerFnError::Args(e.to_string()), Some(StatusCode::BAD_REQUEST))),
    }
}

/// axum's `Path`, `Query` and `Json`, whose rejections are `ServerFnError::Args` payloads (with the rejection's
/// status), so a client always gets a `ServerFnError` back
pub struct Path<T>(pub T);
pub struct Query<T>(pub T);
pub struct Json<T>(pub T);
impl<T: DeserializeOwned + Send, S: Send + Sync> FromRequestParts<S> for Path<T> {
    type Rejection = Response;
    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Response> {
        match axum::extract::Path::<T>::from_request_parts(parts, state).await {
            Ok(p) => Ok(Path(p.0)),
            Err(e) => Err(error_response(ServerFnError::Args(e.body_text()), Some(e.status()))),
        }
    }
}
impl<T: DeserializeOwned, S: Send + Sync> FromRequestParts<S> for Query<T> {
    type Rejection = Response;
    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Response> {
        match axum::extract::Query::<T>::from_request_parts(parts, state).await {
            Ok(q) => Ok(Query(q.0)),
            Err(e) => Err(error_response(ServerFnError::Args(e.body_text()), Some(e.status()))),
        }
    }
}
impl<T: DeserializeOwned, S: Send + Sync> FromRequest<S> for Json<T> {
    type Rejection = Response;
    async fn from_request(req: axum::extract::Request, state: &S) -> Result<Self, Response> {
        match axum::Json::<T>::from_request(req, state).await {
            Ok(j) => Ok(Json(j.0)),
            Err(e) => Err(error_response(ServerFnError::Args(e.body_text()), Some(e.status()))),
        }
    }
}
