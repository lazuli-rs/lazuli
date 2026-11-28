//! (natively) The same app in Blitz, headless: clicked three times; the #[wasm] functions are plain Rust here, and
//! their results are what web-check.mjs sees in Chrome, where they run as WebAssembly.
#![cfg(not(limonite))]
use blitz_dom::NodeId;
use lazuli::blitz::{headless, Host};

fn child(h: &Host, of: NodeId, i: usize) -> NodeId { let d = h.read(); d.get_node(of).unwrap().children[i] }
fn text(h: &Host, n: NodeId) -> String { h.read().get_node(n).unwrap().text_content() }

#[test]
fn counts_in_blitz() {
    let host = Host::new();
    let dispose = lazuli::render_into(&host, wasmfn::app).unwrap();
    headless::layout(&host, 400, 100);
    let div = child(&host, host.root(), 0);
    let (button, result) = (child(&host, div, 0), child(&host, div, 1));
    let mut seen = vec![text(&host, result)];
    for _ in 0..3 {
        let before = text(&host, result);
        headless::click(&host, button);
        for _ in 0..100 { headless::settle(&host); if text(&host, result) != before { break } }
        seen.push(text(&host, result));
    }
    assert_eq!(seen, ["not counted yet", "8 words, adler32 fc0e12c0", "16 words, adler32 c733257f", "24 words, adler32 6160383e"]);
    dispose().unwrap();
}
