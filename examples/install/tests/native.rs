//! (natively) The Blitz app is the whole app: the gated parts are there, and so is the native-only page
#![cfg(all(not(limonite), not(feature = "server")))]
use lazuli::blitz::{headless, Host};
use blitz_dom::NodeId;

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
/// the text of the page's <body>
fn text(h: &Host) -> String {
    let d = h.read();
    let mut stack = vec![d.root_node().id];
    while let Some(id) = stack.pop() {
        let n = d.get_node(id).unwrap();
        if n.data.downcast_element().is_some_and(|e| &*e.name.local == "body") { return n.text_content() }
        stack.extend(n.children.iter().copied());
    }
    String::new()
}

#[test]
fn everything_is_there_natively() {
    let host = Host::new();
    let dispose = lazuli::render_into(&host, install::app).unwrap();
    headless::layout(&host, 600, 300);
    headless::settle(&host);
    let t = text(&host);
    assert!(t.contains("installed") && !t.contains("not installed"), "{t}");
    assert!(t.contains("MARKER_CHART"), "the gated widget: {t}");
    // the OS is this machine's (natively nothing waits for hydrating)
    assert!(t.contains("Running on ") && !t.contains("Running on unknown"), "{t}");
    headless::click(&host, find(&host, "a", "Editor"));
    headless::settle(&host);
    assert!(text(&host).contains("MARKER_EDITOR"), "{}", text(&host));
    headless::click(&host, find(&host, "a", "Folder sync"));
    headless::settle(&host);
    assert!(text(&host).contains("MARKER_NATIVE_ONLY"), "the native-only page: {}", text(&host));
    // (desktop is not a handheld: no scanner link)
    assert!(!text(&host).contains("Scanner"), "{}", text(&host));
    // no Bluetooth provided: the fallback
    headless::click(&host, find(&host, "a", "Devices"));
    headless::settle(&host);
    assert!(text(&host).contains("No Bluetooth here"), "{}", text(&host));
    dispose().unwrap();
    // a plugin provides it: the page
    lazuli::platform::provide(lazuli::platform::Capability::Bluetooth);
    let host = Host::new();
    let dispose = lazuli::render_into(&host, install::app).unwrap();
    headless::layout(&host, 600, 300);
    headless::settle(&host);
    headless::click(&host, find(&host, "a", "Devices"));
    headless::settle(&host);
    assert!(text(&host).contains("MARKER_DEVICES"), "{}", text(&host));
    dispose().unwrap();
}
