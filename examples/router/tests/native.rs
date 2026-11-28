//! (natively) routing in Blitz, headless: links, the parameter, not found, back (the in-app history)
#![cfg(not(limonite))]
use blitz_dom::{local_name, NodeId};
use lazuli::blitz::{headless, Host};

fn find(h: &Host, tag: &str, text: &str) -> NodeId {
    let d = h.read();
    let mut stack = vec![d.root_node().id];
    while let Some(id) = stack.pop() {
        let n = d.get_node(id).unwrap();
        if n.data.downcast_element().is_some_and(|e| &*e.name.local == tag) && n.text_content() == text { return id }
        stack.extend(n.children.iter().copied());
    }
    panic!("no <{tag}> with text {text:?}")
}
fn heading(h: &Host) -> String {
    let d = h.read();
    let mut stack = vec![d.root_node().id];
    while let Some(id) = stack.pop() {
        let n = d.get_node(id).unwrap();
        if n.data.is_element_with_tag_name(&local_name!("h2")) { return n.text_content() }
        stack.extend(n.children.iter().copied());
    }
    "(no heading)".into()
}
fn go(h: &Host, text: &str) { headless::click(h, find(h, "a", text)); headless::settle(h); }

#[test]
fn routes_in_blitz() {
    let host = Host::new();
    let dispose = lazuli::render_into(&host, router::app).unwrap();
    headless::layout(&host, 600, 200);
    assert_eq!(heading(&host), "Home");
    go(&host, "Todo 3");
    assert_eq!(heading(&host), "Todo 3");
    go(&host, "Todo 7");
    assert_eq!(heading(&host), "Todo 7", "the same route, a new parameter");
    go(&host, "About");
    assert_eq!(heading(&host), "About");
    go(&host, "Broken");
    assert_eq!(heading(&host), "Not found: /nowhere");
    for want in ["About", "Todo 7", "Todo 3", "Home"] {
        headless::click(&host, find(&host, "button", "Back"));
        headless::settle(&host);
        assert_eq!(heading(&host), want);
    }
    dispose().unwrap();
}
