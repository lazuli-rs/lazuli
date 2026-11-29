//! The link preload strategies (`preload.rs`), natively, over a fake renderer: root events delivered by hand, claims
//! made as a renderer makes them, a viewport observer the test drives. (Solid Router's `data/events.spec` mocks the
//! DOM and the `preloadRoute` module, which the port's one module can't stand in for; `factory.spec`'s strategy tests
//! run on the JS build, harness/solid-router.)
use lazuli::signals::core::owner::createRoot;
use lazuli::universal::claims::{claim, clear_root_events, set_root_events, Element, ElementHost, RootEvent, RootEvents, RootListener, ViewportCallback, ViewportObserver};
use lazuli_router::preload::*;
use lazuli_router::types::{LinkPreload, LinkPreloadContext};
use port::{Func, Object, Value, URL};
use std::cell::RefCell;
use std::rc::Rc;

type R<T> = lazuli::signals::core::R<T>;

/// elements: a node and its attributes
#[derive(Default)]
struct Host { attrs: RefCell<Vec<(Value, Vec<(String, String)>)>> }
impl Host {
    fn anchor(&self, attrs: &[(&str, &str)]) -> Value {
        let n = Object::new().to_value();
        self.attrs.borrow_mut().push((n.clone(), attrs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()));
        n
    }
}
impl ElementHost for Host {
    fn tag(&self, _: &Value) -> String { "a".into() }
    fn get_attribute(&self, n: &Value, name: &str) -> Option<String> {
        self.attrs.borrow().iter().find(|(m, _)| m.same(n)).and_then(|(_, a)| a.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone()))
    }
    fn set_attribute(&self, _: &Value, _: &str, _: &str) {}
    fn remove_attribute(&self, _: &Value, _: &str) {}
    fn is_connected(&self, _: &Value) -> bool { true }
    fn base_uri(&self) -> String { "https://example.com/".into() }
    fn origin(&self) -> String { "https://example.com".into() }
}

struct Event(Value);
impl RootEvent for Event {
    fn default_prevented(&self) -> bool { false }
    fn button(&self) -> i32 { 0 }
    fn modified(&self) -> bool { false }
    fn path(&self) -> Vec<Value> { vec![self.0.clone()] }
    fn prevent_default(&self) {}
}

#[derive(Default)]
struct Observer { observed: RefCell<Vec<Value>> }
impl ViewportObserver for Observer {
    fn observe(&self, n: &Value) { self.observed.borrow_mut().push(n.clone()) }
    fn unobserve(&self, n: &Value) { self.observed.borrow_mut().retain(|m| !m.same(n)) }
    fn disconnect(&self) { self.observed.borrow_mut().clear() }
}

/// the fake renderer: listeners by kind, and (when `viewport`) one observer whose callback the test calls
struct Page { host: Rc<Host>, listeners: RefCell<Vec<(String, RootListener)>>, viewport: bool, observer: Rc<Observer>, on: RefCell<Option<ViewportCallback>> }
impl RootEvents for Page {
    fn listen(&self, kind: &str, handler: RootListener) -> Func<dyn Fn() -> R<()>> {
        self.listeners.borrow_mut().push((kind.to_string(), handler));
        Func::from_rc(Rc::new(|| Ok(())))
    }
    fn host(&self) -> Rc<dyn ElementHost> { self.host.clone() }
    fn viewport_observer(&self, on: ViewportCallback, _: Option<&str>) -> R<Option<Rc<dyn ViewportObserver>>> {
        if !self.viewport { return Err(port::Thrown::new(port::TypeError("no viewport here".into()))) }
        *self.on.borrow_mut() = Some(on);
        Ok(Some(self.observer.clone()))
    }
}

struct Fixture { page: Rc<Page>, preloaded: Rc<RefCell<Vec<(String, bool)>>>, ctx: LinkPreloadContext }
fn fixture(viewport: bool) -> Fixture {
    let page = Rc::new(Page { host: Rc::new(Host::default()), listeners: RefCell::new(vec![]), viewport, observer: Rc::new(Observer::default()), on: RefCell::new(None) });
    set_root_events(page.clone());
    let preloaded = Rc::new(RefCell::new(vec![]));
    let url: Rc<dyn Fn(&Element) -> Option<URL>> = Rc::new(|a: &Element| URL::new(&a.getAttribute("href")?, Some("https://example.com/")).ok());
    let (u2, h, p2) = (url.clone(), page.host.clone(), preloaded.clone());
    let ctx = LinkPreloadContext {
        anchor: Rc::new(move |e: &dyn RootEvent| {
            let a = Element { node: e.path()[0].clone(), host: h.clone() };
            let u = u2(&a)?;
            Some((a, u))
        }),
        url,
        preload: Rc::new(move |u: &URL, data: bool| { p2.borrow_mut().push((u.pathname(), data)); Ok(()) }),
    };
    Fixture { page, preloaded, ctx }
}

// (the fake renderer, held in the root events, is dropped with the test rather than when its thread ends: a port
// `Value` dropped in thread teardown, after port's object space, is a use-after-free natively, reported to Limonite)
impl Drop for Fixture { fn drop(&mut self) { clear_root_events() } }
impl Fixture {
    fn fire(&self, kind: &str, node: &Value) {
        let ls: Vec<RootListener> = self.page.listeners.borrow().iter().filter(|(k, _)| k == kind).map(|(_, l)| l.clone()).collect();
        for l in ls { l(&Event(node.clone())).unwrap() }
    }
    fn claim(&self, node: &Value) { claim(&Element { node: node.clone(), host: self.page.host.clone() }).unwrap() }
    fn taken(&self) -> Vec<(String, bool)> { std::mem::take(&mut *self.preloaded.borrow_mut()) }
}
/// runs `strategy` under a root, then `body`; disposes the root
fn with(f: &Fixture, strategy: LinkPreload, body: impl FnOnce()) {
    let dispose = createRoot(|d| { strategy(&f.ctx)?; Ok(d) }, None, false).unwrap();
    body();
    dispose().unwrap();
}

#[test]
fn intent_preloads_on_focus_once_per_visit_and_on_hover_after_the_delay() {
    let f = fixture(false);
    let a = f.page.host.anchor(&[("href", "/users/4")]);
    let b = f.page.host.anchor(&[("href", "/about"), ("preload", "false")]);
    with(&f, intentPreload(IntentOptions::default()), || {
        f.fire("focusin", &a);
        assert_eq!(f.taken(), vec![("/users/4".to_string(), true)]);
        f.fire("touchstart", &a); // the same link, same visit
        assert_eq!(f.taken(), vec![]);
        f.fire("focusin", &b); // opted out: and the visit ends
        assert_eq!(f.taken(), vec![]);
        f.fire("mousemove", &a);
        assert_eq!(f.taken(), vec![]); // not before the delay
        port::run();
        assert_eq!(f.taken(), vec![("/users/4".to_string(), true)]);
    });
}

#[test]
fn tap_preloads_on_pointerdown() {
    let f = fixture(false);
    let a = f.page.host.anchor(&[("href", "/users/4")]);
    with(&f, tapPreload(false), || {
        f.fire("pointerdown", &a);
        assert_eq!(f.taken(), vec![("/users/4".to_string(), false)]);
    });
}

#[test]
fn viewport_preloads_opted_in_links_after_they_stay_in_view() {
    let f = fixture(true);
    let a = f.page.host.anchor(&[("href", "/a"), ("preload", "viewport")]);
    let b = f.page.host.anchor(&[("href", "/b")]);
    with(&f, viewportPreload(ViewportOptions::default()), || {
        f.claim(&a);
        f.claim(&b);
        assert_eq!(f.page.observer.observed.borrow().len(), 2);
        let on = f.page.on.borrow().clone().unwrap();
        on(vec![(a.clone(), true), (b.clone(), true)]);
        port::run();
        // `b` names no strategy; `a` warms its code only (data: false by default), and is no longer observed
        assert_eq!(f.taken(), vec![("/a".to_string(), false)]);
        assert!(!f.page.observer.observed.borrow().iter().any(|n| n.same(&a)));
    });
}

#[test]
fn viewport_drops_a_link_that_leaves_before_the_delay() {
    let f = fixture(true);
    let a = f.page.host.anchor(&[("href", "/a"), ("preload", "viewport")]);
    with(&f, viewportPreload(ViewportOptions::default()), || {
        f.claim(&a);
        let on = f.page.on.borrow().clone().unwrap();
        on(vec![(a.clone(), true)]);
        on(vec![(a.clone(), false)]);
        port::run();
        assert_eq!(f.taken(), vec![]);
    });
}

#[test]
fn viewport_says_so_where_the_renderer_cant_tell() {
    let f = fixture(false);
    let e = createRoot(|_| viewportPreload(ViewportOptions::default())(&f.ctx), None, false).err().expect("an error");
    assert!(format!("{e:?}").contains("no viewport here"));
}

#[test]
fn eager_preloads_every_link_with_all_once_idle() {
    let f = fixture(false);
    let a = f.page.host.anchor(&[("href", "/a")]);
    let b = f.page.host.anchor(&[("href", "/b"), ("preload", "false")]);
    with(&f, eagerPreload(EagerOptions { all: true, data: true }), || {
        f.claim(&a);
        f.claim(&b);
        assert_eq!(f.taken(), vec![]); // not before idle
        port::run();
        assert_eq!(f.taken(), vec![("/a".to_string(), true)]);
    });
}
