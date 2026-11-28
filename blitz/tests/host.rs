//! The host without a window: a counter built through the shared document, clicked with synthetic pointer events.
//! Checks listeners, bubbling, `stop_propagation`, work queued on port's loop running in the frame's step, and the
//! render (PNGs in `target/host-test/` to look at).
use blitz_dom::{qual_name, NodeId};
use lazuli_blitz::{headless, Event, Host};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

fn text(host: &Host, node: NodeId) -> String { host.read().get_node(node).unwrap().text_content() }

/// `<div><span>count: 0</span><button>+1</button></div>` under the root: (div, label text node, button)
fn counter(host: &Host) -> (NodeId, NodeId, NodeId) {
    let body = host.root();
    let mut d = host.document();
    let mut m = d.mutate();
    let div = m.create_element(qual_name!("div", html), vec![]);
    let span = m.create_element(qual_name!("span", html), vec![]);
    let label = m.create_text_node("count: 0");
    m.append_children(span, &[label]);
    let button = m.create_element(qual_name!("button", html), vec![]);
    let caption = m.create_text_node("+1");
    m.append_children(button, &[caption]);
    m.append_children(div, &[span, button]);
    drop(m);
    d.mutate().append_children(body, &[div]);
    (div, label, button)
}

#[test]
fn click_updates_through_the_loop_and_bubbles() {
    let host = Host::new();
    let (div, label, button) = counter(&host);
    let count = Rc::new(Cell::new(0));
    let seen = Rc::new(RefCell::new(Vec::<String>::new()));

    // the button's listener counts, and updates the label from a microtask, as a reactive flush would
    let (c, h, s) = (count.clone(), host.clone(), seen.clone());
    host.add_listener(button, "click", Rc::new(move |e: &Event| {
        s.borrow_mut().push(format!("button {}", e.name));
        c.set(c.get() + 1);
        let (h, c) = (h.clone(), c.clone());
        port::queue_microtask(move || h.document().mutate().set_node_text(label, &format!("count: {}", c.get())));
    }));
    // the div hears the click bubbling up from the button
    let s = seen.clone();
    host.add_listener(div, "click", Rc::new(move |e: &Event| s.borrow_mut().push(format!("div sees {} on {}", e.name, if e.target == button { "button" } else { "a child of button" }))));

    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/target/host-test");
    std::fs::create_dir_all(dir).unwrap();
    headless::render_png(&host, 320, 100, &format!("{dir}/before.png"));
    headless::click(&host, button);
    assert_eq!(count.get(), 1);
    assert_eq!(text(&host, label), "count: 0", "the label changes in the frame's step, not inside the listener");
    headless::settle(&host);
    assert_eq!(text(&host, label), "count: 1");
    headless::render_png(&host, 320, 100, &format!("{dir}/after.png"));
    assert_eq!(seen.borrow()[0], "button click");
    assert!(seen.borrow()[1].starts_with("div sees click"), "bubbled: {:?}", seen.borrow());

    // stop_propagation on the button: the div no longer hears clicks
    host.remove_listeners(button, "click");
    let s = seen.clone();
    host.add_listener(button, "click", Rc::new(move |e: &Event| { s.borrow_mut().push("button stops".into()); e.stop_propagation() }));
    seen.borrow_mut().clear();
    headless::click(&host, button);
    assert_eq!(*seen.borrow(), ["button stops"]);
}
