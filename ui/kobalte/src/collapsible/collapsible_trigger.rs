//! `collapsible/collapsible-trigger.tsx`
//! Portions of this file are based on code from radix-ui-primitives (MIT Licensed, Copyright (c) 2022 WorkOS).
use super::collapsible_context::useCollapsibleContext;
use crate::button;
use crate::utils::callHandler;
use lazuli::props::{get, omit};
use lazuli::{props, Value};
use lazuli_signals::core::R;
use lazuli_signals::signals::Accessor;
use port::Func;
use std::rc::Rc;

/// The button that expands/collapses the collapsible content. Its `onClick` runs first.
pub fn CollapsibleTrigger(props: Value) -> R<Value> {
    let context = useCollapsibleContext()?;

    let others = omit(&props, &["onClick"])?;

    let (p, toggle) = (props.clone(), context.toggle.clone());
    let onClick = Value::function(Func::from_rc(Rc::new(move |_: &Value, args: &[Value]| {
        let e = args.first().cloned().unwrap_or_default();
        callHandler(&e, &get(&p, "onClick")?)?;
        toggle()?;
        Ok(Value::undefined())
    })));

    let (c1, c2, c3) = (context.clone(), context.clone(), context.clone());
    button::Root(props! {
        "aria-expanded" => Ok::<_, port::Thrown>(if (c1.isOpen)()? { "true" } else { "false" }),
        "aria-controls" => Ok::<_, port::Thrown>(if (c2.isOpen)()? { (c2.contentId)()? } else { Value::undefined() }),
        "disabled" => (c3.disabled)(),
        "onClick": onClick,
        ..Value::new::<Accessor>(context.dataset.clone()),
        ..&others
    }?)
}
