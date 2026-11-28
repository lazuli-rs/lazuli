//! The cursor Blitz shows, as a browser would: the arrow over a button's label, the text cursor over plain text
use blitz_dom::qual_name;
use lazuli_blitz::{headless, Host};

#[test]
fn arrow_over_buttons_text_cursor_over_text() {
    let host = Host::new();
    let body = host.root();
    let (button, span) = {
        let mut d = host.document();
        let mut m = d.mutate();
        let b = m.create_element(qual_name!("button", html), vec![]);
        let bt = m.create_text_node("Active");
        m.append_children(b, &[bt]);
        let s = m.create_element(qual_name!("span", html), vec![]);
        let st = m.create_text_node("0 items left");
        m.append_children(s, &[st]);
        m.append_children(body, &[s, b]);
        (b, s)
    };
    headless::layout(&host, 300, 60);
    headless::hover(&host, button);
    assert_eq!(host.read().get_cursor(), Some(cursor_icon::CursorIcon::Default), "a button's label is not selectable text");
    headless::hover(&host, span);
    assert_eq!(host.read().get_cursor(), Some(cursor_icon::CursorIcon::Text), "plain text keeps the text cursor, as in a browser");
}
