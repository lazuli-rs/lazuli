//! Port of `src/core/error.ts`: the error classes the reactive core throws. Each is carried in a `Thrown`;
//! `e instanceof NotReadyError` is `e.is::<NotReadyError>()`.
#![allow(dead_code)]
use super::context::Context;
use super::types::N;
use port::{Thrown, TypeError, Value};
use core::fmt;
use std::cell::Cell;

/// `new Error(message)` from Solid's own code
#[derive(Clone, PartialEq)]
pub struct JsError(pub String);
// Errors show as JS shows them (`Error: message`), written plainly: a derived `Debug` escapes the message as a Rust
// string literal, which costs the web build Rust's escaping tables (`limonite size --why`)
impl fmt::Debug for JsError { fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str("Error: ")?; f.write_str(&self.0) } }

/// Thrown by a tracked read whose value is pending (an unsettled async source); the nearest `<Loading>` catches it.
/// (The TS zeroes V8's `stackTraceLimit` around `super()` in production; nothing to do here.)
#[derive(Clone)]
pub struct NotReadyError {
    /// Tags a visibility-only notification on the affects() boundary channel (no reporter registered for it).
    pub _markVisual: Cell<Option<bool>>,
    /// `source: any`: the pending node, or `null`
    pub source: Option<N>,
}
impl NotReadyError {
    pub fn new(source: Option<N>) -> NotReadyError { NotReadyError { _markVisual: Cell::new(None), source } }
}
/// (natively) the node it names: a pending node keeps its `NotReadyError`, which names the node (a cycle the
/// collector frees only if it sees this edge; the error is thrown with `Thrown::traced`)
#[cfg(not(limonite))]
impl port::Trace for NotReadyError {
    fn trace(&self, t: &mut gcmodule::Tracer) { self.source.trace(t) }
    fn is_type_tracked() -> bool { true }
}
#[cfg(not(limonite))]
impl port::Trace for StatusError {
    fn trace(&self, t: &mut gcmodule::Tracer) { self.cause.trace(t); self.source.trace(t) }
    fn is_type_tracked() -> bool { true }
}
impl fmt::Debug for NotReadyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str("NotReadyError") }
}

/// A user error wrapped with the node it belongs to; `cause` is the original thrown value.
#[derive(Clone)]
pub struct StatusError {
    /// `String(original instanceof Error ? original.message : original)`; best effort, never replaces the original (#4112)
    pub message: String,
    /// `{ cause: original }`
    pub cause: Thrown,
    /// `source: any`: the node
    pub source: N,
}
impl StatusError {
    /// `new StatusError(source, original)`
    pub fn new(source: N, original: Thrown) -> StatusError {
        // Best-effort message: formatting must never replace the original (#4112).
        StatusError { message: errorMessage(&original), cause: original, source }
    }
}
impl fmt::Debug for StatusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StatusError: ")?;
        f.write_str(&self.message)?;
        f.write_str(" (cause: ")?;
        fmt::Debug::fmt(&self.cause, f)?;
        f.write_str(")")
    }
}

/// Return the user's error from an internal status wrapper.
pub fn unwrapStatusError(error: Thrown) -> Thrown {
    match error.downcast_ref::<StatusError>() { Some(s) => s.cause.clone(), None => error }
}

/// `String(original instanceof Error ? original.message : original)`, for the error types Rust code throws; any
/// other value is its string if it is one, else its `Debug` form.
pub fn errorMessage(e: &Thrown) -> String {
    // a value JS code threw: its `.message` (or `String(e)`), as `original instanceof Error ? original.message : original`
    if let Some(m) = e.js_message() { return m }
    if let Some(x) = e.downcast_ref::<JsError>() { return x.0.clone() }
    if let Some(x) = e.downcast_ref::<StatusError>() { return x.message.clone() }
    if e.is::<NotReadyError>() { return String::new() }
    if let Some(x) = e.downcast_ref::<TimeoutError>() { return x.message.clone() }
    if let Some(x) = e.downcast_ref::<NoOwnerError>() { return x.message.clone() }
    if let Some(x) = e.downcast_ref::<ContextNotFoundError>() { return x.message.clone() }
    if let Some(x) = e.downcast_ref::<TypeError>() { return x.0.clone() }
    if let Some(x) = e.downcast_ref::<String>() { return x.clone() }
    if let Some(v) = e.downcast_ref::<Value>() {
        if v.is::<String>() { return v.get::<String>() }
        if v.is_undefined() { return "undefined".into() }
    }
    format!("{e:?}")
}

/// Rejection value of `until(fn, { timeout })` when the predicate does not turn truthy within the window.
#[derive(Clone, PartialEq)]
pub struct TimeoutError {
    pub message: String,
    /// `this.name = "TimeoutError"`
    pub name: String,
}
impl TimeoutError {
    /// `new TimeoutError(message = "Timed out waiting for condition")`
    pub fn new(message: Option<String>) -> TimeoutError {
        TimeoutError { message: message.unwrap_or_else(|| "Timed out waiting for condition".into()), name: "TimeoutError".into() }
    }
}

/// Context read or written with no owner.
#[derive(Clone, PartialEq)]
pub struct NoOwnerError {
    pub message: String,
}
impl NoOwnerError {
    pub fn new() -> NoOwnerError {
        NoOwnerError { message: if cfg!(feature = "dev") { "Context can only be accessed under a reactive root.".into() } else { String::new() } }
    }
}

/// A context read with no value. In dev the read site passes the context (and whether a provider set it to
/// `undefined`) so the message can name it (#4181); production's message is empty.
#[derive(Clone, PartialEq)]
pub struct ContextNotFoundError {
    pub message: String,
}
impl ContextNotFoundError {
    /// `new ContextNotFoundError(context?, providedUndefined?)`
    pub fn new(context: Option<&Context>, providedUndefined: Option<bool>) -> ContextNotFoundError {
        ContextNotFoundError { message: if cfg!(feature = "dev") { contextNotFoundMessage(context, providedUndefined) } else { String::new() } }
    }
}

/// Dev message for a context read with no value: no default, or a provider passing `undefined`; points at `null`
/// as the explicit empty value.
fn contextNotFoundMessage(context: Option<&Context>, providedUndefined: Option<bool>) -> String {
    let Some(context) = context else {
        return "Context must either be created with a default value or a value must be provided before accessing it.".into();
    };
    let name = match context.id.description.as_deref() { Some(d) if !d.is_empty() => format!("Context \"{d}\""), _ => "Context".into() };
    if providedUndefined == Some(true) {
        return format!("{name} was provided with `undefined`, which counts as not provided: `undefined` means \"no value\" for context. To provide an empty value, create the context with a `null` default (`createContext<T | null>(null)`) and pass `null`.");
    }
    if context._undefinedDefault {
        return format!("{name} has no provider above this read, and `createContext(undefined)` does not give it a default: `undefined` means \"no value\" for context. Mount a provider above this read, or use `null` as an explicit empty default: `createContext<T | null>(null)`.");
    }
    format!("{name} has no provider above this read and no default value. Mount a provider above this read, or create the context with a default; for an optional context, use `null` as the empty default (`createContext<T | null>(null)`), not `undefined`.")
}
impl fmt::Debug for TimeoutError { fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str("TimeoutError: ")?; f.write_str(&self.message) } }
impl fmt::Debug for NoOwnerError { fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str("NoOwnerError: ")?; f.write_str(&self.message) } }
impl fmt::Debug for ContextNotFoundError { fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str("ContextNotFoundError: ")?; f.write_str(&self.message) } }
