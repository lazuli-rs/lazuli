//! (natively, in Blitz headlessly) Kobalte's `separator/separator.test.tsx`, test for test: the separator's element,
//! role and orientation attributes. (Kobalte's own file runs against the port's JS build too: ui/PORTING.md.)
#![cfg(not(limonite))]
use lazuli::blitz::{headless, Host};
use lazuli::{props, Value, R};
use lazuli_kobalte::separator as Separator;
use std::cell::Cell;

thread_local! { static CASE: Cell<u8> = const { Cell::new(0) }; }

fn app() -> R<Value> {
    Separator::Root(match CASE.with(|c| c.get()) {
        0 => props! {}?,
        1 => props! { "orientation": "horizontal" }?,
        2 => props! { "orientation": "vertical" }?,
        _ => props! { "as": "span" }?,
    })
}

/// The separator as rendered: its tag, and its attributes (`role`, `aria-orientation`, `data-orientation`)
fn render(case: u8) -> (String, Option<String>, Option<String>, Option<String>) {
    CASE.with(|c| c.set(case));
    let host = Host::new();
    let dispose = lazuli::render_into(&host, app).unwrap();
    headless::settle(&host);
    let got = {
        let d = host.read();
        let kids = &d.get_node(host.root()).unwrap().children;
        let el = kids.iter().copied().find(|c| d.get_node(*c).unwrap().element_data().is_some()).unwrap_or_else(|| panic!("no element under the root: {} nodes, {:?}", kids.len(), kids.iter().map(|c| format!("{:?}", d.get_node(*c).unwrap().data)).collect::<Vec<_>>()));
        let n = d.get_node(el).unwrap();
        let attr = |k: &str| n.attr(blitz_dom::LocalName::from(k)).map(str::to_string);
        (n.element_data().unwrap().name.local.to_string(), attr("role"), attr("aria-orientation"), attr("data-orientation"))
    };
    dispose().unwrap();
    got
}

#[test]
fn should_render_an_hr_by_default() { assert_eq!(render(0).0, "hr") }
#[test]
fn should_not_have_implicit_aria_orientation_by_default() { assert_eq!(render(0).2, None) }
#[test]
fn should_not_have_implicit_role_separator_by_default() { assert_eq!(render(0).1, None) }
#[test]
fn should_not_have_implicit_aria_orientation_when_horizontal() { assert_eq!(render(1).2, None) }
#[test]
fn should_have_aria_orientation_vertical_when_vertical() { assert_eq!(render(2).2.as_deref(), Some("vertical")) }
#[test]
fn should_have_role_separator_when_rendered_element_is_not_hr() {
    let (tag, role, _, _) = render(3);
    assert_eq!(tag, "span");
    assert_eq!(role.as_deref(), Some("separator"));
}
#[test]
fn should_have_data_orientation_horizontal_when_horizontal() { assert_eq!(render(1).3.as_deref(), Some("horizontal")) }
#[test]
fn should_have_data_orientation_vertical_when_vertical() { assert_eq!(render(2).3.as_deref(), Some("vertical")) }
