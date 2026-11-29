//! (natively, in Blitz headlessly) `lazuli::dom`: a style written on an element changes its box, which `rect` and
//! `measure_then` read (at once natively); an animation frame runs, and a cancelled one doesn't.
#![cfg(not(limonite))]
use lazuli::blitz::{headless, Host};
use lazuli::{dom, view, Element, Value, R};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

thread_local! { static EL: RefCell<Option<Element>> = const { RefCell::new(None) }; }
fn app() -> R<Value> { view! { <div ref={|el: Element| EL.with(|e| *e.borrow_mut() = Some(el))} style="width: 120px; height: 30px"></div> } }

#[test]
fn styles_boxes_and_frames() {
    let host = Host::new();
    let dispose = lazuli::render_into(&host, app).unwrap();
    headless::settle(&host);
    headless::layout(&host, 400, 300);
    let el = EL.with(|e| e.borrow().clone()).unwrap().0;
    let r = dom::rect(&el).expect("a box");
    assert_eq!((r.width, r.height), (120.0, 30.0));
    dom::set_style(&el, "height", Some("75px"));
    assert_eq!(dom::rect(&el).unwrap().height, 75.0, "the layout is resolved when the box is read");
    let seen = Rc::new(Cell::new(0.0));
    let s = seen.clone();
    dom::measure_then(&el, move |r| s.set(r.height));
    assert_eq!(seen.get(), 75.0, "natively measure_then answers at once");
    dom::set_style(&el, "height", None);
    assert_eq!(dom::rect(&el).unwrap().height, 0.0, "a removed style is gone (the div is empty)");

    let (ran, skipped) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
    let (a, b) = (ran.clone(), skipped.clone());
    dom::request_animation_frame(move || a.set(true));
    let f = dom::request_animation_frame(move || b.set(true));
    dom::cancel_animation_frame(&f);
    std::thread::sleep(std::time::Duration::from_millis(40));
    headless::settle(&host);
    assert!(ran.get() && !skipped.get());
    dispose().unwrap();
}
