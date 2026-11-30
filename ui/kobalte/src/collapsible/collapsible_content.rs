//! `collapsible/collapsible-content.tsx`
//! Portions of this file are based on code from radix-ui-primitives (MIT Licensed, Copyright (c) 2022 WorkOS).
//!
//! One change from Kobalte's code (ui/PORTING.md's ledger): the content's size is read with `lazuli::dom::measure_then`
//! instead of `el.getBoundingClientRect()`, so in the webview, where the page answers later, the size is applied when
//! it arrives (on the web and in Blitz it is read at once, as Kobalte does).
use super::collapsible_context::useCollapsibleContext;
use crate::polymorphic::Polymorphic;
use lazuli::props::{get, merge, omit, ref_to};
use lazuli::{dom, props, Value};
use lazuli_signals::core::core::untrack;
use lazuli_signals::core::types::WriteArg;
use lazuli_signals::core::R;
use lazuli_signals::signals::{createEffect, createSignal, onSettled, Accessor};
use lazuli_solid_primitives::presence::{createPresence, Options};
use lazuli_solid_primitives::props::combineStyle;
use port::{Func, Object, PropertyKey};
use std::cell::Cell;
use std::rc::Rc;

/// Contains the content to be rendered when the collapsible is expanded. Sets `--kb-collapsible-content-height` and
/// `--kb-collapsible-content-width` to its size, for animations.
pub fn CollapsibleContent(props: Value) -> R<Value> {
    let (r#ref, setRef) = createSignal(Value::undefined(), None);

    let context = useCollapsibleContext()?;

    let mergedProps = merge(vec![props! { "id": (context.generateId)("content".into())? }?, props])?;

    let others = omit(&mergedProps, &["ref", "id", "style"])?;

    let sm = context.shouldMount.clone();
    let present = createPresence(
        Func::from_rc(Rc::new(move || Ok(if sm()? { Value::with_eq(true) } else { Value::undefined() }))),
        Options { transitionDuration: Some(Func::from_rc(Rc::new(|| Ok(0.0)))), ..Default::default() },
    )?.isMounted;

    let (height, setHeight) = createSignal(Value::with_eq(0.0), None);
    let (width, setWidth) = createSignal(Value::with_eq(0.0), None);

    // When opening we want it to immediately open to retrieve dimensions.
    // When closing we delay `present` to retrieve dimensions before closing.
    let (io, p) = (context.isOpen.clone(), present.clone());
    let isOpen = move || -> R<bool> { Ok(io()? || p()?.truthy()) };
    let isMountAnimationPrevented = Rc::new(Cell::new(untrack(move || isOpen().map(Value::with_eq), None)?.truthy()));

    let prevented = isMountAnimationPrevented.clone();
    onSettled(Func::from_rc(Rc::new(move || {
        let prevented = prevented.clone();
        let raf = dom::request_animation_frame(move || prevented.set(false));
        let raf = Rc::new(raf);
        Ok(Some(Func::from_rc(Rc::new(move || { dom::cancel_animation_frame(&raf); Ok(()) }))))
    })))?;

    // depends on `present` because it will be `false` on animation end (so when close finishes). This allows us to
    // retrieve the dimensions *before* closing.
    let (p, rf, prevented) = (present.clone(), r#ref.clone(), isMountAnimationPrevented.clone());
    let (sh, sw) = (setHeight.clone(), setWidth.clone());
    createEffect(
        Func::from_rc(Rc::new(move |_: Option<Value>| p())),
        Func::from_rc(Rc::new(move |_: Value, _: Value| {
            let rf = rf.clone();
            let el = untrack(move || rf.get(), None)?;
            if !el.truthy() { return Ok(None) }
            // block any animations/transitions so the element renders at its full dimensions
            dom::set_style(&el, "transition-duration", Some("0s"));
            dom::set_style(&el, "animation-name", Some("none"));
            // get width and height from full dimensions (Lazuli: when the renderer has them; see the file's note)
            let (sh, sw) = (sh.clone(), sw.clone());
            dom::measure_then(&el, move |rect| {
                let _ = sh(WriteArg::Value(Value::with_eq(rect.height)));
                let _ = sw(WriteArg::Value(Value::with_eq(rect.width)));
            });
            // kick off any animations/transitions that were originally set up if it isn't the initial mount
            if !prevented.get() {
                dom::set_style(&el, "transition-duration", None);
                dom::set_style(&el, "animation-name", None);
            }
            Ok(None)
        })),
        None,
    )?;

    let (io, rf) = (context.isOpen.clone(), r#ref.clone());
    createEffect(
        Func::from_rc(Rc::new(move |_: Option<Value>| Ok(Value::with_eq(io()?)))),
        Func::from_rc(Rc::new(move |open: Value, _: Value| {
            let rf = rf.clone();
            let el = untrack(move || rf.get(), None)?;
            if !open.truthy() && el.truthy() {
                dom::set_style(&el, "transition-duration", None);
                dom::set_style(&el, "animation-name", None);
            }
            Ok(None)
        })),
        None,
    )?;

    let (m, reg) = (mergedProps.clone(), context.registerContentId.clone());
    createEffect(
        Func::from_rc(Rc::new(move |_: Option<Value>| get(&m, "id"))),
        Func::from_rc(Rc::new(move |id: Value, _: Value| {
            let unregister = reg(id.as_string().unwrap_or_default())?;
            Ok(Some(unregister))
        })),
        None,
    )?;

    let px = |n: &Value| { let n = n.to_number(); if n != 0.0 && !n.is_nan() { Value::with_eq(format!("{}px", port::number_to_string(n))) } else { Value::undefined() } };
    let (p, ds) = (present.clone(), context.dataset.clone());
    let m = mergedProps.clone();
    let userRef = { let m = m.clone(); untrack(move || get(&m, "ref"), None)? };
    lazuli::flow::Show(lazuli::ShowProps {
        when: Rc::new(move || match p() { Ok(v) => v.truthy(), Err(e) => { port::console::error("Collapsible.Content:", &[Value::new(e)]); false } }),
        fallback: None,
        children: Rc::new(move || {
            let (m1, m2, h, w) = (m.clone(), m.clone(), height.clone(), width.clone());
            Polymorphic(props! {
                "as": "div",
                "ref": vec![ref_to(setRef.clone()), userRef.clone()],
                "id" => get(&m1, "id"),
                "style" => {
                    let vars = Object::new();
                    vars.set(&PropertyKey::str("--kb-collapsible-content-height"), px(&h.get()?))?;
                    vars.set(&PropertyKey::str("--kb-collapsible-content-width"), px(&w.get()?))?;
                    combineStyle(&vars.to_value(), &get(&m2, "style")?)
                },
                ..Value::new::<Accessor>(ds.clone()),
                ..&others
            }?)
        }),
    })
}
