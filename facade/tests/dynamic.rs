//! (natively, in Blitz headlessly) `Dynamic`: a tag rendered with its props spread on it, the component switched when
//! `component` changes (a tag, another tag, a component), the props reaching a component, `component` itself not
//! spread.
#![cfg(not(limonite))]
use lazuli::blitz::{headless, Host};
use lazuli::flow::Dynamic;
use lazuli::port::{Func, Object, PropertyKey};
use lazuli::signals::store::utils::{merge, PropsSource};
use lazuli::{signal, view, Signal, Value, R};
use std::rc::Rc;

fn obj(pairs: &[(&str, Value)]) -> Object {
    let o = Object::new();
    for (k, v) in pairs { o.set(&PropertyKey::str(k), v.clone()).unwrap(); }
    o
}
fn text(s: &str) -> Value { Value::with_eq(s.to_string()) }

thread_local! { static WHICH: std::cell::Cell<Option<Signal<u8>>> = const { std::cell::Cell::new(None) }; }

/// A component taking a props object: its `class` and `children` on a `<b>`
#[allow(non_snake_case)]
fn Bold(props: Value) -> R<Value> {
    let o = Object::from_value(&props).unwrap();
    let class = o.get(&PropertyKey::str("class"))?.as_string().unwrap_or_default();
    let kids = o.get(&PropertyKey::str("children"))?;
    view! { <b class={class}>{kids}</b> }
}

fn app() -> R<Value> {
    let which = signal(0u8);
    WHICH.with(|w| w.set(Some(which)));
    let bold = Value::new::<lazuli::universal::Component>(Func::from_rc(Rc::new(Bold)));
    let fixed = obj(&[("component", text("hr")), ("class", text("rule")), ("data-x", text("1"))]);
    // (`component` from a function source: reactive, as a getter is in Solid)
    let chosen: lazuli::signals::signals::Accessor = Func::from_rc(Rc::new(move || Ok(obj(&[("component", match which.get() { 0 => text("hr"), 1 => text("section"), _ => bold.clone() })]).to_value())));
    let switching = merge(&[PropsSource::Value(obj(&[("class", text("sw")), ("children", text("inside"))]).to_value()), PropsSource::Fn(chosen)])?;
    view! {
        <main>
            {Dynamic(fixed.to_value())}
            {Dynamic(switching)}
        </main>
    }
}

#[test]
fn dynamic_tags_and_components() {
    let host = Host::new();
    let dispose = lazuli::render_into(&host, app).unwrap();
    let which = WHICH.with(|w| w.get()).unwrap();
    headless::layout(&host, 320, 120);
    // the elements under <main>, as `tag.class[attrs]text`
    let shape = || {
        let d = host.read();
        let main = d.get_node(d.get_node(host.root()).unwrap().children[0]).unwrap();
        main.children.iter().filter_map(|c| {
            let n = d.get_node(*c).unwrap();
            let el = n.element_data()?;
            let comp = n.attr(blitz_dom::LocalName::from("component")).map(|_| "!component spread!").unwrap_or("");
            Some(format!("{}.{}{}{}", el.name.local, n.attr(blitz_dom::local_name!("class")).unwrap_or(""), comp, n.text_content()))
        }).collect::<Vec<_>>().join(" ")
    };
    // (Solid spreads `children` into any element, a void one too: the DOM takes them)
    assert_eq!(shape(), "hr.rule hr.swinside");
    which.set(1);
    headless::settle(&host);
    assert_eq!(shape(), "hr.rule section.swinside");
    which.set(2);
    headless::settle(&host);
    assert_eq!(shape(), "hr.rule b.swinside");
    dispose().unwrap();
}
