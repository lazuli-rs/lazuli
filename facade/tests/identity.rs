//! (natively, in Blitz headlessly) Element identity, as JS has it: two handles to one node are `===` (the element a
//! `ref` got, and the same element as an event's `currentTarget`), two nodes are not. Kobalte compares elements this
//! way (`el === document.activeElement`).
#![cfg(not(limonite))]
use lazuli::blitz::{headless, Host};
use lazuli::port::{Object, PropertyKey};
use lazuli::{view, Element, Event, Value, R};
use std::cell::RefCell;

thread_local! {
    static REF: RefCell<Option<Element>> = const { RefCell::new(None) };
    static SEEN: RefCell<Vec<(bool, bool)>> = const { RefCell::new(Vec::new()) };
}

fn app() -> R<Value> {
    let check = |e: Event| {
        let current = Object::from_value(e.raw()).unwrap().get(&PropertyKey::str("currentTarget")).unwrap();
        let mine = REF.with(|r| r.borrow().clone()).unwrap();
        let other = Object::from_value(e.raw()).unwrap().get(&PropertyKey::str("target")).unwrap();
        SEEN.with(|s| s.borrow_mut().push((current.strict_eq(&mine.0), other.strict_eq(&mine.0))));
    };
    view! { <div ref={|el: Element| REF.with(|r| *r.borrow_mut() = Some(el))} on:click={check}><button>"in"</button></div> }
}

#[test]
fn two_handles_to_one_node_are_the_same() {
    let host = Host::new();
    let dispose = lazuli::render_into(&host, app).unwrap();
    headless::settle(&host);
    headless::layout(&host, 200, 80);
    let button = { let d = host.read(); let div = d.get_node(host.root()).unwrap().children[0]; d.get_node(div).unwrap().children[0] };
    headless::click(&host, button);
    headless::settle(&host);
    // currentTarget (the div) is the ref's element; the target (the button) is another node
    assert_eq!(SEEN.with(|s| s.borrow().clone()), vec![(true, false)]);
    dispose().unwrap();
}
