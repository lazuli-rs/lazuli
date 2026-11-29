//! What code working on its elements asks of them (`el.style`, `getBoundingClientRect()`, animation frames), one API
//! over every renderer: the browser's DOM on the web, Blitz's tree natively (in this process: answered at once), the
//! webview's page (another process: writes go with the page's other changes, a box read now is the last one the page
//! reported, and [`measure_then`] hands over the new one when it comes). On a server, nothing: there is no layout.
//! Kobalte's port reads and writes its elements through this (ui/PORTING.md).
use port::Value;

/// An element's box (`getBoundingClientRect()`), in CSS pixels
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect { pub x: f64, pub y: f64, pub width: f64, pub height: f64 }
#[allow(dead_code)]
fn rect_of(a: [f64; 4]) -> Rect { Rect { x: a[0], y: a[1], width: a[2], height: a[3] } }

/// `el.style.setProperty(name, value)`, `removeProperty(name)` for `None`. `name` as CSS writes it
/// (`transition-duration`, `--kb-collapsible-content-height`).
pub fn set_style(node: &Value, name: &str, value: Option<&str>) {
    #[cfg(limonite)]
    lazuli_web::set_style_property(node, name, value);
    #[cfg(all(not(limonite), feature = "blitz", not(lazuli_renderer = "webview")))]
    lazuli_blitz::render::set_style(node, name, value);
    #[cfg(all(not(limonite), lazuli_renderer = "webview"))]
    lazuli_webview::set_style(node, name, value);
    let _ = (node, name, value);
}

/// `el.getBoundingClientRect()` (`None`: not an element here, or no layout: a server). In the webview, the box the
/// page last reported: use [`measure_then`] where the box must be today's.
pub fn rect(node: &Value) -> Option<Rect> {
    #[cfg(limonite)]
    return lazuli_web::bounding_rect(node).map(rect_of);
    #[cfg(all(not(limonite), feature = "blitz", not(lazuli_renderer = "webview")))]
    return lazuli_blitz::render::bounding_rect(node).map(rect_of);
    #[cfg(all(not(limonite), lazuli_renderer = "webview"))]
    return lazuli_webview::last_rect(node).map(|r| Rect { x: r.x, y: r.y, width: r.width, height: r.height });
    #[allow(unreachable_code)]
    { let _ = node; None }
}

/// The element's box, handed to `then`: at once where the renderer can measure in place (the web, Blitz); in the
/// webview, the last box known at once (if any), then the page's measurement when it arrives, if it differs. Code that
/// sizes something from an element's box (a collapsible's height for its animation) uses this, so the webview's late
/// answer still lands: `then` may run twice there.
pub fn measure_then(node: &Value, then: impl Fn(Rect) + 'static) {
    #[cfg(all(not(limonite), lazuli_renderer = "webview"))]
    {
        let known = rect(node);
        if let Some(r) = known { then(r) }
        lazuli_webview::measure(node, move |r| if let Some(r) = r {
            let r = Rect { x: r.x, y: r.y, width: r.width, height: r.height };
            if Some(r) != known { then(r) }
        });
    }
    #[cfg(not(all(not(limonite), lazuli_renderer = "webview")))]
    if let Some(r) = rect(node) { then(r) }
}

/// `document.body.offsetHeight`: brings the layout up to date (what was written before is in it). Natively a box read
/// resolves the layout itself, and the webview's page lays out as it applies the changes: nothing to do there.
pub fn force_layout() {
    #[cfg(limonite)]
    lazuli_web::force_layout();
    #[cfg(all(not(limonite), feature = "blitz", not(lazuli_renderer = "webview")))]
    lazuli_blitz::render::force_layout();
}

/// An animation frame asked for ([`request_animation_frame`]), to cancel
pub struct Frame(#[cfg(limonite)] f64, #[cfg(not(limonite))] port::Timeout);
/// `requestAnimationFrame(f)`: `f` before the next frame is drawn. Natively the renderers draw on demand, without a
/// frame clock to ask: `f` runs after a frame's time (16 ms), as a browser's next frame would.
pub fn request_animation_frame(f: impl FnOnce() + 'static) -> Frame {
    #[cfg(limonite)]
    return Frame(lazuli_web::request_animation_frame(f));
    #[cfg(not(limonite))]
    Frame(port::set_timeout(f, 16.0))
}
/// `cancelAnimationFrame(frame)`
pub fn cancel_animation_frame(frame: &Frame) {
    #[cfg(limonite)]
    lazuli_web::cancel_animation_frame(frame.0);
    #[cfg(not(limonite))]
    port::clear_timeout(&frame.0);
}
