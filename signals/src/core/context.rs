//! Port of `src/core/context.ts`: owner-scoped context (dependency injection) values.
//! A context's `id: symbol` is an object compared by identity (`ContextSymbol`); an owner's `_context`
//! (`Record<symbol | string, unknown>`) holds a `ContextRecord` in its `Value` (`None`: the shared empty record).
#![allow(dead_code)]
use super::error::{ContextNotFoundError, NoOwnerError};
use super::types::N;
use super::R;
use port::{Map, Obj, Thrown, Value};

/// `Symbol(description)`: a unique key, compared by identity
#[derive(Debug)]
pub struct ContextSymbol {
    pub description: Option<String>,
}
#[cfg(not(limonite))]
impl port::Trace for ContextSymbol {}

#[derive(Debug, Clone)]
pub struct Context {
    pub id: Obj<ContextSymbol>,
    /// `T | undefined`: `undefined` is no default
    pub defaultValue: Value,
    /// Dev: created with an explicit `undefined` default, remembered so a failed read can say so (#4181)
    pub _undefinedDefault: bool,
}

/// `Record<string | symbol, unknown>`: a key set to `undefined` is present (`context.id in record`)
pub type ContextRecord = Map<Obj<ContextSymbol>, Value>;

/// The record an owner's `_context` holds
fn recordOf(owner: &N) -> Option<ContextRecord> { owner._context.get().map(|v| v.get::<ContextRecord>()) }

/// Creates a context for `getContext`/`setContext`; `defaultValue` is used where no value is provided.
/// `defaultValue`: `None` is the argument omitted (dev tells it from an explicit `undefined`).
pub fn createContext(defaultValue: Option<Value>, description: Option<String>) -> Context {
    // Dev: an explicit `undefined` default is still no default; remembered so a failed read can say so (#4181).
    if cfg!(feature = "dev") && defaultValue.as_ref().is_some_and(|v| v.is_undefined()) {
        return Context { id: Obj::new(ContextSymbol { description }), defaultValue: Value::undefined(), _undefinedDefault: true };
    }
    Context { id: Obj::new(ContextSymbol { description }), defaultValue: defaultValue.unwrap_or_else(Value::undefined), _undefinedDefault: false }
}

/// Low-level owner-targeted context read (`useContext` wraps it). Throws `NoOwnerError` in dev with no owner,
/// `ContextNotFoundError` when no value is set. `owner` defaults to `getOwner()` in TS: callers pass it.
pub fn getContext(context: &Context, owner: Option<N>) -> R<Value> {
    // `undefined` alone means unset — a provided `null` is a value.
    let mut value = Value::undefined();
    if let Some(o) = &owner { value = recordOf(o).and_then(|r| r.get(&context.id)).unwrap_or_else(Value::undefined) }
    // Dev keeps the loud error; production reads with no owner as if under an empty root.
    else if cfg!(feature = "dev") { return Err(Thrown::new(NoOwnerError::new())) }
    if value.is_undefined() { value = context.defaultValue.clone() }

    if value.is_undefined() {
        // Dev names the context and why it has no value: no provider, or a provider that passed `undefined`.
        return Err(Thrown::new(if cfg!(feature = "dev") {
            let provided = owner.as_ref().and_then(recordOf).is_some_and(|r| r.has(&context.id));
            ContextNotFoundError::new(Some(context), Some(provided))
        } else {
            ContextNotFoundError::new(None, None)
        }));
    }
    Ok(value)
}

/// Low-level owner-targeted context write. Throws `NoOwnerError` with no owner. `owner` defaults to `getOwner()` in
/// TS: callers pass it. `value`: `None` is omitted (as `undefined`).
pub fn setContext(context: &Context, value: Option<Value>, owner: Option<N>) -> R<()> {
    let Some(owner) = owner else { return Err(Thrown::new(NoOwnerError::new())) };
    // A new record, so child context values are never exposed to parent owners.
    let record: ContextRecord = Map::new();
    if let Some(old) = recordOf(&owner) { old.for_each(|k, v| record.set(k, v)) }
    let value = value.filter(|v| !v.is_undefined()).unwrap_or_else(|| context.defaultValue.clone());
    record.set(context.id.clone(), value);
    owner._context.set(Some(Value::new(record)));
    Ok(())
}
impl port::WeakKeyed for ContextSymbol {}
