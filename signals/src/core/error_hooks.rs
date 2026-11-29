//! Port of `src/core/error-hooks.ts`: the client error hook, through which an app or an error monitor hears of an
//! error a boundary (`createErrorBoundary`, `<Errored>`) collected and renders its fallback for. An uncaught error is
//! not this hook's (the halt hands it to the platform's `reportError`). Called once per error object. Two tiers:
//! ambient (`configureClientErrors`) and per root (parked on the root owner under `ROOT_ERROR_HOOK`, defined in the
//! scheduler), the nearest root's winning.
#![allow(non_snake_case, dead_code)]
use super::types::N;
use super::scheduler::ROOT_ERROR_HOOK;
use super::{Global, R};
use port::{Array, Func, Slot, Thrown, WeakSet};

/// `ClientErrorContext`
#[derive(Clone, Default)]
pub struct ClientErrorContext {
    /// Where the error was THROWN: labels root-first up the owner chain of the computation that threw, when the
    /// runtime keeps owner names; the boundary's own chain when the thrower is unknown.
    pub ownerPath: Option<Array<String>>,
    /// Where the error was MET: the same labels up the chain of the `<Errored>` that rendered its fallback for it.
    pub boundaryPath: Option<Array<String>>,
}

/// `(error: unknown, context: ClientErrorContext) => void`
pub type ClientErrorHook = Func<dyn Fn(&Thrown, &ClientErrorContext) -> R<()>>;

/// `ClientErrorsConfig`
#[derive(Clone, Default)]
pub struct ClientErrorsConfig {
    /// The hook, or `None` to clear it.
    pub onError: Option<ClientErrorHook>,
}

port::thread_local! {
    pub static ambientHook: Slot<Option<ClientErrorHook>> = const { Slot::new(None) };
    pub static reported: WeakSet<Thrown> = WeakSet::new();
}

/// Registers the ambient client error hook: the one call a browser `init()` makes to see every failure a boundary
/// renders a fallback for, in production. (`config` falsy is `None`. The TS `TypeError` for a non-function
/// `onError` cannot happen: the type says it is a function.)
pub fn configureClientErrors(config: Option<ClientErrorsConfig>) {
    ambientHook.set(config.and_then(|c| c.onError));
}

/// The nearest root's hook above `owner` (parked under `ROOT_ERROR_HOOK`), else the ambient one.
fn hookFor(owner: Option<&N>) -> Option<ClientErrorHook> {
    let mut o = owner.cloned();
    while let Some(n) = o {
        if let Some(hook) = ROOT_ERROR_HOOK.with(|m| m.get(&n)) { return Some(hook) }
        o = n._parent.get();
    }
    ambientHook.get()
}

/// Component labels up the owner chain, root first: `_name` where the runtime keeps it.
fn labels(owner: Option<&N>) -> Option<Array<String>> {
    let mut path: Vec<String> = Vec::new();
    let mut o = owner.cloned();
    while let Some(n) = o {
        if let Some(name) = n._name.get().to_option() { if !name.is_empty() { path.push(name) } }
        o = n._parent.get();
    }
    if path.is_empty() { return None }
    let out = Array::new();
    for name in path.into_iter().rev() { out.push(name) }
    Some(out)
}

/// `console.error(e)`: the thrown value itself as the only argument
fn consoleError(e: &Thrown) { port::console::error_values(&[port::Value::new(e.clone())]) }

/// Tells the client error hook about `error`, caught by the boundary whose owner is `owner`, thrown by `thrower`
/// (unknown for a value that never crossed a computation), once per error object. A throwing hook is reported on the
/// console and otherwise ignored. @internal
pub fn reportClientError(error: &Thrown, owner: Option<&N>, thrower: Option<&N>) {
    // (Every thrown value here has an identity; the TS skips the once-per-object check for primitives.)
    if reported.with(|r| r.has(error)) { return }
    reported.with(|r| r.add(error.clone()));
    let Some(hook) = hookFor(owner) else { return };
    let mut context = ClientErrorContext::default();
    let boundary = labels(owner);
    let path = labels(thrower).or_else(|| boundary.clone());
    if path.is_some() { context.ownerPath = path }
    if boundary.is_some() { context.boundaryPath = boundary }
    if let Err(hookError) = hook(error, &context) { consoleError(&hookError) }
}
