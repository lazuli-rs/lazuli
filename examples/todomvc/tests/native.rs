//! (natively) TodoMVC in Blitz, driven as a person would: typing and Enter through Blitz's editor, clicks through
//! its hit testing. Renders in `target/todomvc-native/`.
#![cfg(not(limonite))]
use blitz_dom::{local_name, NodeId};
use lazuli::blitz::{headless, Host};

/// the elements whose class list has `class`, in document order
fn by_class(h: &Host, class: &str) -> Vec<NodeId> {
    let d = h.read();
    let mut out = vec![];
    let mut stack = vec![d.root_node().id];
    while let Some(id) = stack.pop() {
        let n = d.get_node(id).unwrap();
        if n.attr(local_name!("class")).is_some_and(|c| c.split_whitespace().any(|x| x == class)) { out.push(id) }
        stack.extend(n.children.iter().rev().copied());
    }
    out
}
fn text(h: &Host, id: NodeId) -> String { h.read().get_node(id).unwrap().text_content() }
fn labels(h: &Host) -> Vec<String> { by_class(h, "todo-list").first().map(|ul| { let d = h.read(); d.get_node(*ul).unwrap().children.iter().map(|c| d.get_node(*c).unwrap().text_content()).filter(|t| !t.is_empty()).collect() }).unwrap_or_default() }
fn count(h: &Host) -> String { by_class(h, "todo-count").first().map(|c| text(h, *c)).unwrap_or_default() }
fn click(h: &Host, id: NodeId) { headless::click(h, id); headless::settle(h); }
fn tab(h: &Host, label: &str) -> NodeId { let f = by_class(h, "filters")[0]; let kids = h.read().get_node(f).unwrap().children.clone(); *kids.iter().find(|c| text(h, **c) == label).unwrap() }

#[test]
fn todomvc_in_blitz() {
    let host = Host::new();
    let dispose = lazuli::render_into(&host, todomvc::app).unwrap();
    headless::layout(&host, 560, 380);
    let input = by_class(&host, "new-todo")[0];
    assert!(by_class(&host, "footer").is_empty(), "no footer while the list is empty");

    headless::type_text(&host, input, "Buy milk");
    headless::press_key(&host, "Enter");
    headless::type_text(&host, input, "Walk dog");
    headless::press_key(&host, "Enter");
    assert_eq!(labels(&host), ["✓Buy milk×", "✓Walk dog×"]);
    assert_eq!(count(&host), "2 items left");

    let first_row = { let d = host.read(); d.get_node(by_class(&host, "toggle")[0]).unwrap().parent.unwrap() };
    click(&host, by_class(&host, "toggle")[0]);
    assert_eq!(count(&host), "1 item left");
    assert_eq!(by_class(&host, "completed"), [first_row], "keyed: the same row, updated in place");

    click(&host, tab(&host, "Active"));
    assert_eq!(labels(&host), ["✓Walk dog×"]);
    assert_eq!(by_class(&host, "selected").iter().map(|s| text(&host, *s)).collect::<Vec<_>>(), ["Active"]);
    click(&host, tab(&host, "Completed"));
    assert_eq!(labels(&host), ["✓Buy milk×"]);
    click(&host, tab(&host, "All"));
    assert_eq!(labels(&host), ["✓Buy milk×", "✓Walk dog×"]);
    let label = |h: &Host, i: usize| { let d = h.read(); let li = d.get_node(by_class(h, "toggle")[i]).unwrap().parent.unwrap(); *d.get_node(li).unwrap().children.iter().find(|c| d.get_node(**c).unwrap().data.is_element_with_tag_name(&local_name!("label"))).unwrap() };
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/target/todomvc-native");
    std::fs::create_dir_all(dir).unwrap();
    headless::render_png(&host, 560, 380, &format!("{dir}/two.png"));
    // the delete × shows on the hovered row only (CSS :hover)
    headless::hover(&host, label(&host, 1));
    headless::render_png(&host, 560, 380, &format!("{dir}/hover.png"));

    // editing: a double click opens the edit field, focused (typing goes to it); Enter saves, Escape cancels
    headless::double_click(&host, label(&host, 1));
    assert_eq!(by_class(&host, "editing").len(), 1);
    let edit = by_class(&host, "edit")[0];
    headless::type_text(&host, edit, " now");
    headless::press_key(&host, "Enter");
    assert!(by_class(&host, "edit").is_empty(), "Enter closes the field");
    assert_eq!(labels(&host), ["✓Buy milk×", "✓Walk dog now×"]);
    headless::double_click(&host, label(&host, 1));
    headless::type_text(&host, by_class(&host, "edit")[0], "zzz");
    headless::press_key(&host, "Escape");
    assert_eq!(labels(&host), ["✓Buy milk×", "✓Walk dog now×"], "Escape keeps the title");

    click(&host, by_class(&host, "clear-completed")[0]);
    assert_eq!(labels(&host), ["✓Walk dog now×"]);
    click(&host, by_class(&host, "destroy")[0]);
    assert!(labels(&host).is_empty());
    assert!(by_class(&host, "footer").is_empty(), "the footer goes with the last item");
    dispose().unwrap();
}
