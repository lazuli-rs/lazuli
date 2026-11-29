//! Links out of the app, in Blitz, headless: Blitz follows a clicked link itself (its navigation provider); one to
//! another origin (or `mailto:`) opens with the system, through the host's opener; one of the app's own paths is the
//! router's, and opens nothing.
use lazuli_blitz::render::{node_value, renderer};
use lazuli_blitz::{headless, set_link_opener, Host};
use port::{Func, Value};
use std::cell::RefCell;
use std::rc::Rc;

fn text(s: &str) -> Value { Value::with_eq(s.to_string()) }

#[test]
fn a_link_out_of_the_app_opens_outside() {
    let host = Host::new();
    let r = renderer(&host);
    let opened = Rc::new(RefCell::new(Vec::<String>::new()));
    let o = opened.clone();
    set_link_opener(Some(Rc::new(move |u: &str| o.borrow_mut().push(u.to_string()))));
    let r2 = r.clone();
    let root = node_value(&host, host.root());
    let dispose = r.render(&Func::from_rc(Rc::new(move || {
        let nav = r2.createElement("nav", None)?;
        for (href, label) in [("https://example.com/docs", "out"), ("/about", "in"), ("mailto:ann@example.com", "mail")] {
            let a = r2.createElement("a", None)?;
            r2.setProp(&a, "href", text(href), &Value::undefined())?;
            r2.insertNode(&a, &r2.createTextNode(label)?, &Value::undefined())?;
            r2.insertNode(&nav, &a, &Value::undefined())?;
        }
        Ok(nav)
    })), &root).unwrap();
    headless::settle(&host);
    headless::layout(&host, 320, 100);
    let anchors = { let d = host.read(); let nav = d.get_node(host.root()).unwrap().children[0]; d.get_node(nav).unwrap().children.clone() };
    for a in &anchors { headless::click(&host, *a); headless::settle(&host); }
    assert_eq!(*opened.borrow(), vec!["https://example.com/docs".to_string(), "mailto:ann@example.com".to_string()]);
    dispose().unwrap();
}
