//! `@solid-primitives/utils` (`packages/utils/src/index.ts`): what the ported packages use
use lazuli::Value;
use lazuli_signals::core::R;
use lazuli_signals::signals::SignalOptions;

/// `true` on the server (`typeof window === "undefined"`): a server's render
pub fn isServer() -> bool { lazuli::view::isServer() }

/// `{ ownedWrite: true }`: the options of a signal a primitive writes from inside its own computations
pub fn INTERNAL_OPTIONS() -> SignalOptions { SignalOptions { ownedWrite: true, ..Default::default() } }

/// `access(v)`: a function without parameters called, anything else as it is
pub fn access(v: &Value) -> R<Value> { if v.is_function() { v.call(&Value::undefined(), &[]) } else { Ok(v.clone()) } }
/// `accessWith(valueOrFn, ...args)`: a function called with `args`, anything else as it is
pub fn accessWith(v: &Value, args: &[Value]) -> R<Value> { if v.is_function() { v.call(&Value::undefined(), args) } else { Ok(v.clone()) } }
