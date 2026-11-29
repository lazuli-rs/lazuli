//! (natively, in Blitz headlessly) spreads on elements: `{..rest}` among a tag's attributes, in the order written (a
//! later source wins per key), a dynamic attribute kept up to date beside it, an attribute removed, a spread's
//! `children` (unless the element has its own), a handler spread in.
#![cfg(not(limonite))]
use lazuli::blitz::{headless, Host};
use lazuli::port::{Func, Object, PropertyKey};
use lazuli::{signal, view, Signal, Value, R};
use std::rc::Rc;

fn obj(pairs: &[(&str, Value)]) -> Object {
    let o = Object::new();
    for (k, v) in pairs { o.set(&PropertyKey::str(k), v.clone()).unwrap(); }
    o
}
fn text(s: &str) -> Value { Value::with_eq(s.to_string()) }

thread_local! { static N: std::cell::Cell<Option<Signal<i32>>> = const { std::cell::Cell::new(None) }; }

fn app() -> R<Value> {
    let n = signal(0);
    N.with(|c| c.set(Some(n)));
    let rest = obj(&[("class", text("from-rest")), ("data-x", text("1")), ("title", text("rest's"))]);
    let kids = obj(&[("children", text("spread's children"))]);
    let click = obj(&[("onClick", Value::function(Func::from_rc(Rc::new(move |_: &Value, _: &[Value]| { n.update(|v| *v += 1); Ok(Value::undefined()) }))))]);
    view! {
        <main>
            <p id="later" class="mine" {..&rest} title={move || format!("n={}", n.get())}></p>
            <p id="earlier" {..&rest} class="mine"></p>
            <p id="gone" {..&rest} data-on={move || if n.get() > 0 { Some("yes") } else { None }}></p>
            <p id="kids" {..&kids}></p>
            <p id="own" {..&kids}>"own children"</p>
            <button id="button" {..&click}>"+1"</button>
        </main>
    }
}

#[test]
fn spreads_on_elements() {
    let host = Host::new();
    let dispose = lazuli::render_into(&host, app).unwrap();
    let n = N.with(|c| c.get()).unwrap();
    headless::layout(&host, 320, 200);
    let find = |id: &str| {
        let d = host.read();
        let main = d.get_node(d.get_node(host.root()).unwrap().children[0]).unwrap();
        *main.children.iter().find(|c| d.get_node(**c).unwrap().attr(blitz_dom::local_name!("id")) == Some(id)).unwrap_or_else(|| panic!("no #{id}"))
    };
    let attr = |id: &str, name: &str| host.read().get_node(find(id)).unwrap().attr(blitz_dom::LocalName::from(name)).map(str::to_string);
    let content = |id: &str| host.read().get_node(find(id)).unwrap().text_content();

    // the order written: the rest's class wins over an earlier one, loses to a later one
    assert_eq!(attr("later", "class").as_deref(), Some("from-rest"));
    assert_eq!(attr("earlier", "class").as_deref(), Some("mine"));
    assert_eq!(attr("later", "data-x").as_deref(), Some("1"));
    // a dynamic attribute after the rest wins, and follows its signal
    assert_eq!(attr("later", "title").as_deref(), Some("n=0"));
    assert_eq!(attr("gone", "data-on"), None);
    // a spread's children, unless the element has its own
    assert_eq!(content("kids"), "spread's children");
    assert_eq!(content("own"), "own children");

    // a handler that came in the spread
    headless::click(&host, find("button"));
    headless::settle(&host);
    assert_eq!(n.get(), 1);
    assert_eq!(attr("later", "title").as_deref(), Some("n=1"));
    assert_eq!(attr("gone", "data-on").as_deref(), Some("yes"));
    n.set(0);
    headless::settle(&host);
    assert_eq!(attr("gone", "data-on"), None, "an attribute whose value is gone is removed");

    dispose().unwrap();
}

/// A server's render writes what a spread sets: the attributes in order, its children
#[cfg(feature = "ssr")]
#[test]
fn spreads_on_a_server() {
    fn page() -> R<Value> {
        let rest = obj(&[("class", text("from-rest")), ("data-x", text("1"))]);
        let kids = obj(&[("children", text("spread's children"))]);
        view! { <main><p class="mine" {..&rest}></p><p {..&rest} class="mine"></p><p {..&kids}></p></main> }
    }
    let html = lazuli::render_to_string(page).unwrap();
    for want in ["class=\"from-rest\"", "data-x=\"1\"", "class=\"mine\"", "spread's children"] { assert!(html.contains(want), "{want} in {html}") }
}
