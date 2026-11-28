//! (natively) The same counter in Blitz, headless: rendered, clicked three times, rendered again
//! (`target/counter-native/`).
#![cfg(not(limonite))]
use lazuli::blitz::{headless, Host};

#[test]
fn counts_in_blitz() {
    let host = Host::new();
    let dispose = lazuli::render_into(&host, counter::app).unwrap();
    headless::layout(&host, 320, 100);
    let text = |h: &Host| { let d = h.read(); d.get_node(d.get_node(h.root()).unwrap().children[0]).unwrap().text_content() };
    let button = { let d = host.read(); d.get_node(d.get_node(host.root()).unwrap().children[0]).unwrap().children[1] };
    assert_eq!(text(&host), "count: 0+1");
    for i in 1..=3 { headless::click(&host, button); headless::settle(&host); assert_eq!(text(&host), format!("count: {i}+1")) }
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/target/counter-native");
    std::fs::create_dir_all(dir).unwrap();
    headless::render_png(&host, 320, 100, &format!("{dir}/3.png"));
    dispose().unwrap();
}

/// The app's stylesheet (lazuli-cli's Tailwind build, which `mount` adds) styles it in Blitz
#[test]
fn styled_in_blitz() {
    let host = Host::new();
    host.add_style(".counter { height: 77px }");
    let dispose = lazuli::render_into(&host, counter::app).unwrap();
    headless::layout(&host, 320, 100);
    let d = host.read();
    let counter = d.get_node(d.get_node(host.root()).unwrap().children[0]).unwrap();
    assert_eq!(counter.final_layout().size.height, 77.0);
    drop(d);
    dispose().unwrap();
}
