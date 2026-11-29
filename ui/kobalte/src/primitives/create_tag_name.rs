//! `primitives/create-tag-name/create-tag-name.ts`
//! Portions of this file are based on code from ariakit (MIT Licensed, Copyright (c) Diego Haz).
use lazuli::Value;
use lazuli_signals::core::types::WriteArg;
use lazuli_signals::core::R;
use lazuli_signals::signals::{createEffect, createSignal, Accessor, SignalOptions};
use port::Func;
use std::rc::Rc;

/// Returns the tag name by parsing an element ref.
pub fn createTagName(r#ref: Accessor, fallback: Option<Accessor>) -> R<Accessor> {
    let fb = fallback.clone();
    let first = stringOrUndefined(&match &fb { Some(f) => f()?, None => Value::undefined() });
    let (tagName, setTagName) = createSignal(first, Some(&SignalOptions { ownedWrite: true, ..Default::default() }));
    createEffect(
        Func::from_rc(Rc::new(move |_: Option<Value>| {
            let el = r#ref()?;
            let tag = if el.truthy() { lazuli::view::tag_name(&el) } else { String::new() };
            if !tag.is_empty() { return Ok(Value::with_eq(tag)) }
            Ok(stringOrUndefined(&match &fallback { Some(f) => f()?, None => Value::undefined() }))
        })),
        Func::from_rc(Rc::new(move |value: Value, _: Value| { setTagName(WriteArg::Value(value))?; Ok(None) })),
        None,
    )?;
    Ok(tagName.to_fn())
}

fn stringOrUndefined(value: &Value) -> Value { if value.as_string().is_some() { value.clone() } else { Value::undefined() } }
