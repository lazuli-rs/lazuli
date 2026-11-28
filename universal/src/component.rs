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
