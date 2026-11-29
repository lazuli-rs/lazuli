//! Element claims: **Lazuli's, not part of the Solid mirror.** Solid's compiler claims every `a[href]` and
//! `form[action]` it creates, and `@solidjs/web` re-claims them on `href`/`action` writes; the router consumes the
//! claims (link state: `aria-current`, `data-active`; forms for actions). Lazuli's renderers do it at run time instead:
//! each wraps its `RendererOptions` with [`withClaims`], so whenever an `<a>` gets an `href` or a `<form>` an `action`
//! (at creation, which is the first write, and on later writes) the registered handlers see the element. It works the
//! same for `view!`, dynamic children and every renderer (the DOM, Blitz, the webview, a server's tree).
use crate::universal::RendererOptions;
use lazuli_signals::core::R;
use port::{Func, Value};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// What a renderer answers about its elements, for claim handlers
pub trait ElementHost {
    /// the element's tag name, lower case (`"a"`, `"form"`)
    fn tag(&self, node: &Value) -> String;
    fn get_attribute(&self, node: &Value, name: &str) -> Option<String>;
    fn set_attribute(&self, node: &Value, name: &str, value: &str);
    fn remove_attribute(&self, node: &Value, name: &str);
    /// whether the element is in a document now (a claim at creation is not)
    fn is_connected(&self, node: &Value) -> bool;
    fn is_svg(&self, _node: &Value) -> bool { false }
    /// the URL relative links resolve against (`document.baseURI`), and the page's origin
    fn base_uri(&self) -> String;
    fn origin(&self) -> String;
}

/// A claimed element: its node and its renderer's answers about it
#[derive(Clone)]
pub struct Element { pub node: Value, pub host: Rc<dyn ElementHost> }
impl Element {
    pub fn tag(&self) -> String { self.host.tag(&self.node) }
    pub fn getAttribute(&self, name: &str) -> Option<String> { self.host.get_attribute(&self.node, name) }
    pub fn hasAttribute(&self, name: &str) -> bool { self.getAttribute(name).is_some() }
    pub fn setAttribute(&self, name: &str, value: &str) { self.host.set_attribute(&self.node, name, value) }
    pub fn removeAttribute(&self, name: &str) { self.host.remove_attribute(&self.node, name) }
    pub fn isConnected(&self) -> bool { self.host.is_connected(&self.node) }
    pub fn isSvg(&self) -> bool { self.host.is_svg(&self.node) }
}

/// A claim handler: called with each claimed element (an `<a>` with an `href`, a `<form>` with an `action`)
pub type ClaimHandler = Rc<dyn Fn(&Element) -> R<()>>;
port::thread_local! {
    static HANDLERS: RefCell<Vec<(u64, ClaimHandler)>> = const { RefCell::new(vec![]) };
    static NEXT: Cell<u64> = const { Cell::new(0) };
}

/// `registerElementClaim(handler)`: and the function that unregisters it
pub fn registerElementClaim(handler: ClaimHandler) -> Func<dyn Fn() -> R<()>> {
    let id = NEXT.with(|n| { n.set(n.get() + 1); n.get() });
    HANDLERS.with(|h| h.borrow_mut().push((id, handler)));
    Func::from_rc(Rc::new(move || { HANDLERS.with(|h| h.borrow_mut().retain(|(i, _)| *i != id)); Ok(()) }))
}

/// Runs the handlers for `element` (a renderer that claims in its own way calls it)
pub fn claim(element: &Element) -> R<()> {
    let hs: Vec<ClaimHandler> = HANDLERS.with(|h| h.borrow().iter().map(|(_, f)| f.clone()).collect());
    for h in hs { h(element)? }
    Ok(())
}

/// `options` with claims: after `setProperty` writes `href` on an `<a>` or `action` on a `<form>`, the handlers run
pub fn withClaims(options: RendererOptions, host: Rc<dyn ElementHost>) -> RendererOptions {
    let set = options.setProperty.clone();
    let (create, h2) = (options.createElement.clone(), host.clone());
    RendererOptions {
        // (an element made with its static props, `href` among them, set by the renderer itself: claimed here)
        createElement: Func::from_rc(Rc::new(move |tag: &str, props: Option<&port::Object>| {
            let node = create(tag, props)?;
            if (tag == "a" || tag == "form") && HANDLERS.with(|h| !h.borrow().is_empty()) {
                let attr = if tag == "a" { "href" } else { "action" };
                if h2.get_attribute(&node, attr).is_some() { claim(&Element { node: node.clone(), host: h2.clone() })?; }
            }
            Ok(node)
        })),
        setProperty: Func::from_rc(Rc::new(move |node: &Value, name: &str, value: &Value, prev: &Value| {
            set(node, name, value, prev)?;
            if (name == "href" || name == "action") && HANDLERS.with(|h| !h.borrow().is_empty()) {
                let tag = host.tag(node);
                if (name == "href" && tag == "a") || (name == "action" && tag == "form") {
                    claim(&Element { node: node.clone(), host: host.clone() })?;
                }
            }
            Ok(())
        })),
        ..options
    }
}

// ---- root events (Lazuli's, beside claims): the clicks and submits the router delegates

/// An event as a root listener sees it (a click, a submit)
pub trait RootEvent {
    fn default_prevented(&self) -> bool;
    /// the mouse button (0: the main one)
    fn button(&self) -> i32;
    /// whether a modifier key was held (meta, alt, ctrl, shift)
    fn modified(&self) -> bool;
    /// the nodes from the target up to the root (`composedPath()`)
    fn path(&self) -> Vec<Value>;
    fn prevent_default(&self);
    /// the event's target (a submit's: the form)
    fn target(&self) -> Option<Value> { self.path().into_iter().next() }
    /// (a submit) the button that submitted the form (`submitter`), if any
    fn submitter(&self) -> Option<Value> { None }
    /// (a submit) the form's fields as the browser would send them (`new FormData(form, submitter)`); a renderer that
    /// can't read them says so
    fn form_data(&self) -> R<port::FormData> {
        Err(port::Thrown::new(port::TypeError("this renderer can't read a form's fields yet, so a form can't submit to an action here (lazuli_universal::claims::RootEvent::form_data)".into())))
    }
}
/// A root listener: and the function that removes it
pub type RootListener = Rc<dyn Fn(&dyn RootEvent) -> R<()>>;
/// What a renderer brings for root events: `listen(kind, handler)` (`click`, `submit`; for link preloading
/// `focusin`, `touchstart`, `mousemove`, `pointerdown`), its element answers, and what link preload strategies ask
/// of the page (whether an element is in view, whether the page has loaded, idle time, the user's data saving)
pub trait RootEvents {
    fn listen(&self, kind: &str, handler: RootListener) -> Func<dyn Fn() -> R<()>>;
    fn host(&self) -> Rc<dyn ElementHost>;
    /// An observer of when elements enter and leave the viewport (the web's `IntersectionObserver`): `on` gets each
    /// change as `(element, isIntersecting)`. `Ok(None)` where the platform could have one and this page has none
    /// (a browser without it: the strategy preloads nothing, as the TS); a renderer that can't tell says so.
    fn viewport_observer(&self, _on: ViewportCallback, _root_margin: Option<&str>) -> R<Option<Rc<dyn ViewportObserver>>> {
        Err(port::Thrown::new(port::TypeError("this renderer can't tell when an element is in view, so viewportPreload can't work here (lazuli_universal::claims::RootEvents::viewport_observer)".into())))
    }
    /// whether the user asked to save data, or the connection is 2g (the Network Information API, where there is one)
    fn save_data(&self) -> bool { false }
    /// runs `f` when the page is next idle (`requestIdleCallback`, else a timeout)
    fn when_idle(&self, f: Box<dyn FnOnce()>) { port::set_timeout(f, 0.0); }
    /// whether the page has loaded (`document.readyState === "complete"`): a native window's document has
    fn loaded(&self) -> bool { true }
    /// `f` once the page loads (the window's `load` event), and the function that stops waiting
    fn on_load(&self, _f: Rc<dyn Fn()>) -> Func<dyn Fn() -> R<()>> { Func::from_rc(Rc::new(|| Ok(()))) }
}
/// what a viewport observer reports: each change, as `(element, isIntersecting)`
pub type ViewportCallback = Rc<dyn Fn(Vec<(Value, bool)>)>;
/// `IntersectionObserver`'s `observe`, `unobserve`, `disconnect`
pub trait ViewportObserver {
    fn observe(&self, node: &Value);
    fn unobserve(&self, node: &Value);
    fn disconnect(&self);
}
port::thread_local! { static ROOT_EVENTS: RefCell<Option<Rc<dyn RootEvents>>> = const { RefCell::new(None) }; }
/// (a renderer) where root events come from: the page (the web), the window's document (Blitz, the webview)
pub fn set_root_events(e: Rc<dyn RootEvents>) { ROOT_EVENTS.with(|r| *r.borrow_mut() = Some(e)) }
pub fn root_events() -> Option<Rc<dyn RootEvents>> { ROOT_EVENTS.with(|r| r.borrow().clone()) }

/// Whether a link leaves the app (a native window's: its document is `http://localhost/`, the app's own paths): its
/// address when it does (another origin over HTTP, `mailto:`, `tel:`, `sms:`), which the host opens with the system
/// (the browser, the mail app); `None` for one of the app's own paths, or what can't be opened
pub fn outside_link(href: &str, base: &str) -> Option<String> {
    let url = port::URL::new(href, Some(base)).ok()?;
    match url.protocol().as_str() {
        "http:" | "https:" => {
            let here = port::URL::new(base, None).ok()?;
            (url.origin() != here.origin()).then(|| url.href())
        }
        "mailto:" | "tel:" | "sms:" => Some(url.href()),
        _ => None,
    }
}

// ---- the app's platform events (natively): a URL the app was opened with (a deep link), the back button

/// What a host's platform events go to: the router's app runtime installs them (`lazuli_router::app`)
#[derive(Clone, Default)]
pub struct AppEvents {
    /// the app was opened with this URL (a deep link, while it runs or to start it)
    pub opened: Option<Rc<dyn Fn(&str)>>,
    /// the back button: whether the app went back (else the host leaves the app, as Android's back does at the root)
    pub back: Option<Rc<dyn Fn() -> bool>>,
    /// whether back has somewhere to go in the app (a host that must know ahead, Android's page, asks)
    pub can_go_back: Option<Rc<dyn Fn() -> bool>>,
}
port::thread_local! {
    static APP_EVENTS: RefCell<AppEvents> = RefCell::new(AppEvents::default());
    /// URLs the app was opened with before anything took them (a launch's: the host has it before the router exists)
    static OPENED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}
/// (the router) where the app's platform events go; a URL that came before is delivered now
pub fn set_app_events(e: AppEvents) {
    let opened = e.opened.clone();
    APP_EVENTS.with(|a| *a.borrow_mut() = e);
    if let Some(f) = opened { for u in OPENED.with(|o| std::mem::take(&mut *o.borrow_mut())) { f(&u) } }
}
/// (a host) the app was opened with `url`: the router navigates to it (kept until there is one). The same URL twice
/// within two seconds is one opening (a platform can report a link both ways: Android's launch intent, as tao's event
/// and as the activity's)
pub fn app_opened(url: &str) {
    port::thread_local! { static LAST: RefCell<Option<(String, f64)>> = const { RefCell::new(None) }; }
    let now = port::Date::now();
    let again = LAST.with(|l| l.replace(Some((url.to_string(), now))).is_some_and(|(u, t)| u == url && now - t < 2000.0));
    if again { return }
    match APP_EVENTS.with(|a| a.borrow().opened.clone()) { Some(f) => f(url), None => OPENED.with(|o| o.borrow_mut().push(url.to_string())) }
}
/// (a host) the back button: whether the app went back; `false`: the host leaves the app
pub fn app_back() -> bool { APP_EVENTS.with(|a| a.borrow().back.clone()).is_some_and(|f| f()) }
/// (a host) whether back has somewhere to go in the app
pub fn app_can_go_back() -> bool { APP_EVENTS.with(|a| a.borrow().can_go_back.clone()).is_some_and(|f| f()) }
