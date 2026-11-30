//! `@kobalte/utils` (packages/utils/src): what the ported components use. `events.ts`: `callHandler`.
use lazuli::props::get;
use lazuli::Value;
use lazuli_signals::core::R;

/// Calls an event handler prop: a function with the event, or a bound handler `[fn, data]` as `fn(data, event)`.
/// Returns whether the event's default is now prevented.
pub fn callHandler(event: &Value, handler: &Value) -> R<bool> {
    if handler.is_function() {
        handler.call(&Value::undefined(), &[event.clone()])?;
    } else if let Some(a) = port::Object::from_value(handler).filter(|o| o.is_array()) {
        let f = a.get(&port::PropertyKey::index(0))?;
        if f.is_function() { f.call(&Value::undefined(), &[a.get(&port::PropertyKey::index(1))?, event.clone()])?; }
    }
    Ok(get(event, "defaultPrevented")?.truthy())
}
