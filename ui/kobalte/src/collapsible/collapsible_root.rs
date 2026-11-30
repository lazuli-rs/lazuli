//! `collapsible/collapsible-root.tsx`
//! Portions of this file are based on code from radix-ui-primitives (MIT Licensed, Copyright (c) 2022 WorkOS).
use super::collapsible_context::{context_value, CollapsibleContext, CollapsibleContextValue};
use crate::polymorphic::Polymorphic;
use crate::primitives::{createDisclosureState, createRegisterId, CreateDisclosureStateProps};
use lazuli::props::{get, merge, omit};
use lazuli::{props, Value};
use lazuli_signals::core::R;
use lazuli_signals::signals::{createMemo, createSignal, Accessor, SignalOptions};
use port::{Func, Object, PropertyKey};
use std::rc::Rc;

fn flag(on: bool) -> Value { if on { Value::with_eq(String::new()) } else { Value::undefined() } }

/// An interactive component which expands/collapses a content. Options: `open` (controlled), `defaultOpen`,
/// `onOpenChange(isOpen)`, `disabled`, `forceMount` (keep the content mounted while closed); `id`; `as` (`"div"`).
pub fn CollapsibleRoot(props: Value) -> R<Value> {
    let defaultId = format!("collapsible-{}", lazuli::flow::createUniqueId()?);

    let mergedProps = merge(vec![props! { "id": defaultId }?, props])?;

    let others = omit(&mergedProps, &["open", "defaultOpen", "onOpenChange", "disabled", "forceMount"])?;

    let (contentId, setContentId) = createSignal(Value::undefined(), Some(&SignalOptions { ownedWrite: true, ..Default::default() }));

    let (m1, m2, m3) = (mergedProps.clone(), mergedProps.clone(), mergedProps.clone());
    let disclosureState = createDisclosureState(CreateDisclosureStateProps {
        open: Some(Func::from_rc(Rc::new(move || get(&m1, "open")))),
        defaultOpen: Some(Func::from_rc(Rc::new(move || get(&m2, "defaultOpen")))),
        onOpenChange: Some(Func::from_rc(Rc::new(move |isOpen: bool| {
            let f = get(&m3, "onOpenChange")?;
            if f.is_function() { f.call(&Value::undefined(), &[Value::with_eq(isOpen)])?; }
            Ok(())
        }))),
    })?;

    let (isOpen, m) = (disclosureState.isOpen.clone(), mergedProps.clone());
    let dataset = createMemo(Func::from_rc(Rc::new(move |_: Option<Value>| {
        let (open, o) = (isOpen()?, Object::new());
        o.set(&PropertyKey::str("data-expanded"), flag(open))?;
        o.set(&PropertyKey::str("data-closed"), flag(!open))?;
        o.set(&PropertyKey::str("data-disabled"), flag(get(&m, "disabled")?.truthy()))?;
        Ok(o.to_value())
    })), None)?;

    let (m4, m5, o) = (mergedProps.clone(), mergedProps.clone(), others.clone());
    let isOpen = disclosureState.isOpen.clone();
    let i2 = isOpen.clone();
    let context = CollapsibleContextValue {
        dataset: dataset.to_fn(),
        isOpen: isOpen.clone(),
        disabled: Func::from_rc(Rc::new(move || Ok(get(&m4, "disabled")?.truthy()))),
        shouldMount: Func::from_rc(Rc::new(move || Ok(get(&m5, "forceMount")?.truthy() || i2()?))),
        contentId: contentId.to_fn(),
        toggle: disclosureState.toggle.clone(),
        generateId: Func::from_rc(Rc::new(move |suffix: String| Ok(format!("{}-{suffix}", get(&o, "id")?.as_string().unwrap_or_default())))),
        registerContentId: createRegisterId(setContentId),
    };

    let ds: Accessor = dataset.to_fn();
    lazuli::flow::provide(&CollapsibleContext(), context_value(context), move || {
        Polymorphic(props! { "as": "div", ..Value::new::<Accessor>(ds.clone()), ..&others }?)
    })
}
