//! (natively) The daisy example in Blitz, headless, with the stylesheet lazuli-cli built for macOS (`lazuli run
//! --platform macos` or `lazuli css --platform macos` writes it: target/lazuli/css/macos/app.css): the app's theme, a click, then daisyUI's dark.
//! Pictures: target/daisy-native/.
#![cfg(not(limonite))]
use lazuli::blitz::{headless, Host};

#[test]
fn daisy_in_blitz() {
    let sheet = concat!(env!("CARGO_MANIFEST_DIR"), "/target/lazuli/css/macos/app.css");
    let css = std::fs::read_to_string(sheet).unwrap_or_else(|_| panic!("no {sheet}: build it first (`lazuli css --platform macos`)"));
    let host = Host::new();
    host.add_style(&css);
    // (no time passes headless: a transition would stay at its first frame, the old colours)
    host.add_style("*, ::before, ::after { transition: none !important; }");
    let dispose = lazuli::render_into(&host, daisy::app).unwrap();
    headless::layout(&host, 560, 400);
    // (the buttons: #theme and #inc, in the card's actions)
    let find = |id: &str| {
        let d = host.read();
        let mut todo = vec![host.root()];
        while let Some(n) = todo.pop() {
            let node = d.get_node(n).unwrap();
            if node.attr(blitz_dom::local_name!("id")) == Some(id) { return n }
            todo.extend(node.children.iter().copied());
        }
        panic!("no #{id}")
    };
    let text = |id: &str| { let d = host.read(); d.get_node(find(id)).unwrap().text_content() };
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/target/daisy-native");
    std::fs::create_dir_all(dir).unwrap();
    headless::render_png(&host, 560, 400, &format!("{dir}/lazuli.png"));
    headless::click(&host, find("inc"));
    headless::settle(&host);
    assert_eq!(text("count"), "1");
    headless::click(&host, find("theme"));
    headless::settle(&host);
    // (the pointer off the buttons, as in the browser's picture: a hovered button is drawn differently)
    headless::hover(&host, find("count"));
    headless::layout(&host, 560, 400);
    headless::render_png(&host, 560, 400, &format!("{dir}/dark.png"));
    dispose().unwrap();
}
