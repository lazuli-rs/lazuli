//! (natively) The styled example in Blitz, headless, with the stylesheet lazuli-cli built for macOS
//! (`lazuli css --platform macos` writes it, as `lazuli run --platform macos` does: target/lazuli/css/macos/app.css). Picture: target/styled-native/.
#![cfg(not(limonite))]
use lazuli::blitz::{headless, Host};

#[test]
fn styled_in_blitz() {
    let sheet = concat!(env!("CARGO_MANIFEST_DIR"), "/target/lazuli/css/macos/app.css");
    let css = std::fs::read_to_string(sheet).unwrap_or_else(|_| panic!("no {sheet}: build it first (`lazuli css --platform macos`)"));
    let host = Host::new();
    host.add_style(&css);
    let dispose = lazuli::render_into(&host, styled::app).unwrap();
    headless::layout(&host, 480, 320);
    let d = host.read();
    // (<main>'s last element: the probe)
    let main = d.get_node(d.get_node(host.root()).unwrap().children[0]).unwrap();
    let probe = main.children.iter().rev().map(|&c| d.get_node(c).unwrap()).find(|n| n.attr(blitz_dom::local_name!("id")) == Some("probe")).unwrap().final_layout().size;
    drop(d);
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/target/styled-native");
    std::fs::create_dir_all(dir).unwrap();
    headless::render_png(&host, 480, 320, &format!("{dir}/macos.png"));
    // macos:w-12 (3rem), h-2
    assert_eq!((probe.width, probe.height), (48.0, 8.0));
    dispose().unwrap();
}
