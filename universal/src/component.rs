//! `createComponent` from solid-js's `packages/solid/src/client/component.ts`: the universal renderer's
//! `createComponent` member is solid-js's own. It lives here until Lazuli has a crate for solid-js's client layer
//! (lazuli-signals mirrors `@solidjs/signals`, which does not have it).
use lazuli_signals::core::core::untrack;
use lazuli_signals::core::R;
use port::{Func, Object, Value};

/// `Component<P> = (props: P) => Element`: props in, what the component renders out (a children tree)
pub type Component = Func<dyn Fn(Value) -> R<Value>>;

/// Invokes a component, wrapping the call in `untrack` so that reactive reads inside the component body don't
/// subscribe the parent computation. Compiled JSX uses this internally; manual calls are rarely needed unless
/// authoring a custom JSX factory or renderer. (`name` and `loc`, the tag and JSX site the compiler emits, label the
/// component's owner in dev and observe builds; production ignores them, so they are left out here.)
pub fn createComponent(Comp: &Component, props: Value) -> R<Value> {
    // OBSERVE: dev builds first run `checkForeignCopy()` and then, under `runAsSolidCopy`, dev and observe builds
    // run `observedComponent(Comp, props || {}, name, loc)` instead: the component inside a transparent root
    // labelled `<Name>` (`owner._name`, `owner._loc`, dev's `_component` record and `$DEVCOMP` brand), untracked with
    // the label as the strict-read label. Ported: the production path.
    untrack(|| Comp(if props.truthy() { props } else { Object::new().to_value() }), None)
}

/// `dynamicCore`'s element arm: a tag's element with its props (`@solidjs/web`'s `staticElement`)
pub type TagArm = std::rc::Rc<dyn Fn(&str, Value) -> R<Value>>;
/// `{ static?: boolean }`: the source read once, untracked
#[derive(Clone, Copy, Default)]
pub struct DynamicOptions { pub r#static: bool }

/// `component(props)`: a Rust [`Component`] or a function value (a JS function on the web)
fn callComponent(c: &Value, props: Value) -> R<Value> {
    if c.is::<Component>() { return (c.get::<Component>())(props) }
    c.call(&Value::undefined(), &[props])
}
fn isComponent(c: &Value) -> bool { c.is::<Component>() || c.is_function() }
/// `typeof v.then === "function"`
fn isThenable(v: &Value) -> bool { Object::from_value(v).and_then(|o| o.get(&port::PropertyKey::str("then")).ok()).is_some_and(|t| t.is_function()) }

/// `dynamicCore(source, options, tagArm)` (solid-js 2.0.4, the client's `dynamicCore`): a component that renders
/// whatever `source` names now, a component (called untracked with the props) or a tag (`tagArm`'s element), and
/// renders again when it names another. Ported: the production path without two parts Lazuli has nothing for, which
/// fail clearly instead: server components' bindings (`bindingOf`: their addresses, so `sameInstance` here is `===`),
/// and a source that is a promise (`FLIGHT`: a component still loading; Lazuli's lazy components are `lazy`).
pub fn dynamicCore(source: Func<dyn Fn() -> R<Value>>, options: Option<DynamicOptions>, tagArm: Option<TagArm>) -> R<Component> {
    if options.is_some_and(|o| o.r#static) { let s = source.clone(); return Ok(staticDynamic(untrack(move || s(), None)?, tagArm)) }
    let cached = lazuli_signals::signals::createMemo(
        Func::from_rc(std::rc::Rc::new(move |_prev: Option<Value>| {
            let next = source()?;
            if isThenable(&next) { return Err(port::Thrown::new(port::TypeError("Dynamic: the component is a promise (a component still loading), which Lazuli's Dynamic doesn't take: use `lazy`".into()))) }
            Ok(next)
        })),
        Some(&lazuli_signals::signals::MemoOptions { lazy: true, ..Default::default() }),
    )?;
    Ok(Func::from_rc(std::rc::Rc::new(move |props: Value| {
        // OBSERVE: hydrating, Solid first reads `cached` untracked (warming it; its error is left for the read below)
        let c = cached.clone();
        let value = lazuli_signals::signals::createMemo(Func::from_rc(std::rc::Rc::new(move |_prev: Option<Value>| c.get())), None)?;
        let tagArm = tagArm.clone();
        let rendered = lazuli_signals::signals::createMemo(Func::from_rc(std::rc::Rc::new(move |_prev: Option<Value>| {
            let component = value.get()?;
            if isComponent(&component) { let p = props.clone(); return untrack(move || callComponent(&component, p.clone()), None) }
            match (component.as_string(), &tagArm) { (Some(tag), Some(arm)) => arm(&tag, props.clone()), _ => Ok(Value::undefined()) }
        })), None)?;
        Ok(Value::new::<lazuli_signals::signals::Accessor>(rendered.to_fn()))
    })))
}
/// `staticDynamic(component, tagArm)`: the component (or tag) chosen once
fn staticDynamic(component: Value, tagArm: Option<TagArm>) -> Component {
    if isComponent(&component) { return Func::from_rc(std::rc::Rc::new(move |props: Value| { let c = component.clone(); untrack(move || callComponent(&c, props.clone()), None) })) }
    if let (Some(tag), Some(arm)) = (component.as_string(), tagArm) { return Func::from_rc(std::rc::Rc::new(move |props: Value| arm(&tag, props))) }
    Func::from_rc(std::rc::Rc::new(|_props: Value| Ok(Value::undefined())))
}
