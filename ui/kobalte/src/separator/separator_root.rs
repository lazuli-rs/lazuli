//! `separator/separator-root.tsx`
//! Portions of this file are based on code from react-spectrum (Apache License Version 2.0, Copyright 2020 Adobe).
use crate::polymorphic::Polymorphic;
use crate::primitives::createTagName;
use lazuli::props::{get, merge, omit, ref_to};
use lazuli::{props, Value};
use lazuli_signals::core::R;
use lazuli_signals::signals::{createSignal, SignalOptions};
use port::Func;
use std::rc::Rc;

/// A separator visually or semantically separates content. Options: `orientation` (`"horizontal"`, the default, or
/// `"vertical"`); `as` (the element or component, `"hr"` by default); `ref`.
pub fn SeparatorRoot(props: Value) -> R<Value> {
    let (r#ref, setRef) = createSignal(Value::undefined(), Some(&SignalOptions { ownedWrite: true, ..Default::default() }));

    let mergedProps = merge(vec![props! { "orientation": "horizontal" }?, props])?;

    let others = omit(&mergedProps, &["ref", "orientation"])?;

    let tagName = createTagName(r#ref.to_fn(), Some(Func::from_rc(Rc::new(|| Ok(Value::with_eq("hr".to_string()))))))?;

    let (m1, m2, m3) = (mergedProps.clone(), mergedProps.clone(), mergedProps.clone());
    Polymorphic(props! {
        "as": "hr",
        "ref" => Ok::<_, port::Thrown>(vec![ref_to(setRef.clone()), get(&m1, "ref")?]),
        "role" => Ok::<_, port::Thrown>(if tagName()?.as_string().as_deref() != Some("hr") { Some("separator") } else { None }),
        "aria-orientation" => Ok::<_, port::Thrown>(if get(&m2, "orientation")?.as_string().as_deref() == Some("vertical") { Some("vertical") } else { None }),
        "data-orientation" => get(&m3, "orientation"),
        ..&others
    }?)
}
