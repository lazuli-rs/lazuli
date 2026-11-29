//! `polymorphic/index.tsx` and `polymorphic.tsx`: a component that renders its `as` prop. (The TypeScript types,
//! `OverrideProps`, `PolymorphicProps` and the rest, have no runtime part: the port's props are objects.)
use lazuli::props::{get, omit};
use lazuli::{props, Value};
use lazuli_signals::core::core::untrack;
use lazuli_signals::core::R;

/// A utility component that render its `as` prop.
pub fn Polymorphic(props: Value) -> R<Value> {
    let others = omit(&props, &["as"])?;
    let p = props.clone();
    if !untrack(move || get(&p, "as"), None)?.truthy() {
        return Err(crate::error("[kobalte]: Polymorphic is missing the required `as` prop."));
    }
    let p = props.clone();
    lazuli::flow::Dynamic(props! { ..&others, "component" => get(&p, "as") }?)
}
