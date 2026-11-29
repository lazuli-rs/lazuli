//! (natively, in Blitz headlessly) Kobalte's `button/button.test.tsx`, test for test: the attributes a button gets
//! as a native button, an input, a link and a plain element; and (Lazuli's) `disabled` changing after the first
//! render, through the port's getters.
#![cfg(not(limonite))]
use lazuli::blitz::{headless, Host};
use lazuli::{props, signal, Signal, Value, R};
use lazuli_kobalte::button as Button;
use std::cell::{Cell, RefCell};

thread_local! {
    static PROPS: RefCell<Option<fn() -> R<Value>>> = const { RefCell::new(None) };
    static DISABLED: Cell<Option<Signal<bool>>> = const { Cell::new(None) };
}
fn app() -> R<Value> { Button::Root(PROPS.with(|p| p.borrow().unwrap())()?) }

/// The button as rendered: its tag, and an attribute's value (`None`: absent)
struct Shown { host: Host }
impl Shown {
    fn of(props: fn() -> R<Value>) -> Shown {
        PROPS.with(|p| *p.borrow_mut() = Some(props));
        let host = Host::new();
        std::mem::forget(lazuli::render_into(&host, app).unwrap());
        headless::settle(&host);
        Shown { host }
    }
    fn el(&self) -> blitz_dom::node::NodeData {
        let d = self.host.read();
        let kids = &d.get_node(self.host.root()).unwrap().children;
        let el = kids.iter().copied().find(|c| d.get_node(*c).unwrap().element_data().is_some()).expect("an element");
        d.get_node(el).unwrap().data.clone()
    }
    fn tag(&self) -> String { self.el().downcast_element().unwrap().name.local.to_string() }
    fn attr(&self, k: &str) -> Option<String> { self.el().downcast_element().unwrap().attr(blitz_dom::LocalName::from(k)).map(str::to_string) }
}

#[test]
fn should_have_attribute_type_button_by_default() { assert_eq!(Shown::of(|| props! {}).attr("type").as_deref(), Some("button")) }
#[test]
fn should_not_have_attribute_type_button_when_not_a_button_tag() { assert_eq!(Shown::of(|| props! { "as": "div" }).attr("type"), None) }
#[test]
fn should_keep_attribute_type_when_native_button_or_input() {
    let s = Shown::of(|| props! { "as": "input", "type": "submit" });
    assert_eq!((s.tag().as_str(), s.attr("type").as_deref()), ("input", Some("submit")));
}
#[test]
fn should_not_have_role_button_when_native_button() { assert_eq!(Shown::of(|| props! {}).attr("role"), None) }
#[test]
fn should_not_have_role_button_when_a_with_href() { assert_eq!(Shown::of(|| props! { "as": "a", "href": "https://kobalte.dev" }).attr("role"), None) }
#[test]
fn should_have_role_button_when_not_native_button() { assert_eq!(Shown::of(|| props! { "as": "div" }).attr("role").as_deref(), Some("button")) }
#[test]
fn should_have_role_button_when_a_without_href() { assert_eq!(Shown::of(|| props! { "as": "a" }).attr("role").as_deref(), Some("button")) }
#[test]
fn should_have_tabindex_0_when_not_native_button() { assert_eq!(Shown::of(|| props! { "as": "div" }).attr("tabindex").as_deref(), Some("0")) }
#[test]
fn should_not_have_tabindex_0_when_a_with_href() { assert_eq!(Shown::of(|| props! { "as": "a", "href": "https://kobalte.dev" }).attr("tabindex"), None) }
#[test]
fn should_not_have_tabindex_0_when_disabled() { assert_eq!(Shown::of(|| props! { "as": "div", "disabled": true }).attr("tabindex"), None) }
#[test]
fn should_have_disabled_when_disabled_native_button() {
    let s = Shown::of(|| props! { "disabled": true });
    assert!(s.attr("disabled").is_some() && s.attr("aria-disabled").is_none());
}
#[test]
fn should_have_disabled_when_disabled_input() {
    let s = Shown::of(|| props! { "as": "input", "disabled": true });
    assert!(s.attr("disabled").is_some() && s.attr("aria-disabled").is_none());
}
#[test]
fn should_have_aria_disabled_when_disabled_and_neither_button_nor_input() {
    let s = Shown::of(|| props! { "as": "div", "disabled": true });
    assert!(s.attr("disabled").is_none() && s.attr("aria-disabled").is_some());
}
#[test]
fn should_not_have_data_disabled_by_default() { assert_eq!(Shown::of(|| props! {}).attr("data-disabled"), None) }
#[test]
fn should_have_data_disabled_when_disabled() { assert!(Shown::of(|| props! { "disabled": true }).attr("data-disabled").is_some()) }

/// (Lazuli's) a prop given as a getter follows its signal: `disabled` on, then off
#[test]
fn a_reactive_prop_follows_its_signal() {
    let s = Shown::of(|| {
        let d = signal(false);
        DISABLED.with(|c| c.set(Some(d)));
        props! { "as": "div", "disabled" => d.get() }
    });
    let d = DISABLED.with(|c| c.get()).unwrap();
    assert_eq!((s.attr("aria-disabled"), s.attr("tabindex").as_deref()), (None, Some("0")));
    d.set(true);
    headless::settle(&s.host);
    assert_eq!((s.attr("aria-disabled").as_deref(), s.attr("tabindex")), (Some("true"), None));
    d.set(false);
    headless::settle(&s.host);
    assert_eq!((s.attr("aria-disabled"), s.attr("tabindex").as_deref()), (None, Some("0")));
}
