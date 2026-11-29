//! `button/button-root.tsx`
//! Portions of this file are based on code from react-spectrum (Apache License Version 2.0, Copyright 2020 Adobe)
//! and ariakit (MIT Licensed, Copyright (c) Diego Haz).
use super::isButton;
use crate::polymorphic::Polymorphic;
use crate::primitives::createTagName;
use lazuli::props::{get, merge, omit, ref_to};
use lazuli::{props, Value};
use lazuli_signals::core::core::untrack;
use lazuli_signals::core::R;
use lazuli_signals::signals::{createMemo, createSignal, SignalOptions};
use port::Func;
use std::rc::Rc;

fn memo(f: impl Fn() -> R<bool> + 'static) -> R<lazuli_signals::signals::SourceAccessor> {
    createMemo(Func::from_rc(Rc::new(move |_: Option<Value>| Ok(Value::with_eq(f()?)))), None)
}
fn yes(m: &lazuli_signals::signals::SourceAccessor) -> R<bool> { Ok(m.get()?.truthy()) }

/// Button enables users to trigger an action or event, such as submitting a form, opening a dialog, canceling an
/// action, or performing a delete operation. This component is based on the
/// [WAI-ARIA Button Pattern](https://www.w3.org/WAI/ARIA/apg/patterns/button/). Props: `disabled`, `type` (`"button"`
/// by default), `as` (`"button"` by default), `ref`, `tabindex`; the rest go to its element.
pub fn ButtonRoot(props: Value) -> R<Value> {
    let (r#ref, setRef) = createSignal(Value::undefined(), Some(&SignalOptions { ownedWrite: true, ..Default::default() }));

    let mergedProps = merge(vec![props! { "type": "button" }?, props])?;

    let others = omit(&mergedProps, &["ref", "type", "disabled"])?;

    let tagName = createTagName(r#ref.to_fn(), Some(Func::from_rc(Rc::new(|| Ok(Value::with_eq("button".to_string()))))))?;

    let (t, m) = (tagName.clone(), mergedProps.clone());
    let isNativeButton = memo(move || {
        let elementTagName = t()?;
        let Some(elementTagName) = elementTagName.as_string() else { return Ok(false) };
        Ok(isButton(&elementTagName, get(&m, "type")?.as_string().as_deref()))
    })?;

    let t = tagName.clone();
    let isNativeInput = memo(move || Ok(t()?.as_string().as_deref() == Some("input")))?;

    let (t, rf) = (tagName.clone(), r#ref.clone());
    let isNativeLink = memo(move || {
        if t()?.as_string().as_deref() != Some("a") { return Ok(false) }
        let el = rf.get()?;
        Ok(el.truthy() && lazuli::view::get_attribute(&el, "href").is_some())
    })?;

    let m = mergedProps.clone();
    let userRef = untrack(move || get(&m, "ref"), None)?;
    let (b1, i1, m1) = (isNativeButton.clone(), isNativeInput.clone(), mergedProps.clone());
    let (b2, l2) = (isNativeButton.clone(), isNativeLink.clone());
    let (b3, l3, m3) = (isNativeButton.clone(), isNativeLink.clone(), mergedProps.clone());
    let (b4, i4, m4) = (isNativeButton.clone(), isNativeInput.clone(), mergedProps.clone());
    let (b5, i5, m5) = (isNativeButton.clone(), isNativeInput.clone(), mergedProps.clone());
    let m6 = mergedProps.clone();
    Polymorphic(props! {
        "as": "button",
        "ref": vec![ref_to(setRef), userRef],
        "type" => Ok::<_, port::Thrown>(if yes(&b1)? || yes(&i1)? { get(&m1, "type")? } else { Value::undefined() }),
        "role" => Ok::<_, port::Thrown>(if !yes(&b2)? && !yes(&l2)? { Some("button") } else { None }),
        "tabindex" => Ok::<_, port::Thrown>(if !yes(&b3)? && !yes(&l3)? && !get(&m3, "disabled")?.truthy() { Some(0) } else { None }),
        "disabled" => Ok::<_, port::Thrown>(if yes(&b4)? || yes(&i4)? { get(&m4, "disabled")? } else { Value::undefined() }),
        "aria-disabled" => Ok::<_, port::Thrown>(if !yes(&b5)? && !yes(&i5)? && get(&m5, "disabled")?.truthy() { Some("true") } else { None }),
        "data-disabled" => Ok::<_, port::Thrown>(if get(&m6, "disabled")?.truthy() { Some("") } else { None }),
        ..&others
    }?)
}
