//! A double click (two quick clicks in one place) reaches a `dblclick` listener
use blitz_dom::qual_name;
use lazuli_blitz::{headless, Event, Host};
use std::cell::RefCell;
use std::rc::Rc;

#[test]
fn double_click_reaches_dblclick_listeners() {
    let host = Host::new();
    let body = host.root();
    let label = {
        let mut d = host.document();
        let mut m = d.mutate();
        let l = m.create_element(qual_name!("label", html), vec![]);
        let t = m.create_text_node("edit me");
        m.append_children(l, &[t]);
        drop(m);
        d.mutate().append_children(body, &[l]);
        l
    };
    let seen = Rc::new(RefCell::new(Vec::<String>::new()));
    for name in ["click", "dblclick", "pointerdown", "pointerup"] {
        let s = seen.clone();
        host.add_listener(label, name, Rc::new(move |e: &Event| s.borrow_mut().push(e.name.to_string())));
    }
    headless::layout(&host, 200, 50);
    headless::double_click(&host, label);
    println!("events: {:?}", seen.borrow());
    assert!(seen.borrow().iter().any(|n| n == "dblclick"));
}
