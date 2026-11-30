//! Lazuli's native host on Blitz (native only; on the web Lazuli renders into the browser's DOM).
//!
//! * [`Host`]: one `blitz-dom` document shared by the window and the renderer (`Rc<RefCell<BaseDocument>>`, which
//!   Blitz supports through `DocGuard::RefCell`), plus a listener table: node, event name, handler.
//! * Events: Blitz's event driver works out each event's chain (target first, then its ancestors). The handler does
//!   not run listeners there, because a listener writes signals and its effects mutate the document the driver is
//!   holding; it records the dispatch, and once the driver has let the document go the listeners run in bubbling order,
//!   with `stop_propagation`. (Not yet: `prevent_default` of the driver's default actions, capture listeners.)
//! * Forms: Blitz submits a form itself (its fields read as the HTML standard reads them) through the document's
//!   navigation provider; the host's keeps a POST and delivers it, once Blitz is done with the event, as the
//!   document's `submit` (the router's actions take it). A form nothing handles says so.
//! * The event loop: the window's `poll` runs port's ready microtasks and due timers (`port::run_ready`), which is
//!   where Lazuli's reactive flushes happen; queued work wakes the window (`port::set_waker`), and a pending timer
//!   wakes it when due.
//! * [`render`]: the universal renderer's `RendererOptions` over the document (Lazuli components render into Blitz).
//! * [`headless`]: render the document to a PNG and send synthetic clicks, for tests that need no window.
#![cfg(not(limonite))]
pub mod render;
#[cfg(target_os = "android")]
mod android;
use blitz_dom::{BaseDocument, DocGuard, DocGuardMut, Document, DocumentConfig, EventDriver, EventHandler, NodeId,
    UserAgentStylesheet};
use blitz_traits::events::{DomEvent, EventState, UiEvent};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::task::{Context as TaskContext, Waker};

/// What a listener sees
pub struct Event {
    /// `"click"`, `"pointerdown"`, `"keydown"`, ...
    pub name: &'static str,
    /// the node the event happened on
    pub target: NodeId,
    /// the node whose listener is running (bubbling: the target, then its ancestors)
    pub current: NodeId,
    /// Blitz's event, for its data (pointer position, key, ...)
    pub dom: DomEvent,
    stopped: Cell<bool>,
    prevented: Rc<Cell<bool>>,
}
impl Event {
    /// `event.stopPropagation()`: ancestors' listeners do not run
    pub fn stop_propagation(&self) { self.stopped.set(true) }
    /// `event.preventDefault()`: a document listener sees it (`defaultPrevented`; the router leaves the link alone)
    pub fn prevent_default(&self) { self.prevented.set(true) }
}
pub type Listener = Rc<dyn Fn(&Event)>;

/// Where Blitz's defaults differ from browsers' in ways apps notice, rules that make them agree (a user-agent
/// sheet, so apps' own CSS still wins). A button's label is not selectable text in a browser, so the cursor over it
/// is the arrow; Blitz shows the text cursor over any selectable text.
const BROWSER_PARITY_CSS: &str = "button, select, input[type=button], input[type=submit], input[type=reset] { user-select: none; }";

/// The document and its listeners. Cloning shares them.
#[derive(Clone)]
pub struct Host(pub(crate) Rc<HostInner>);
pub(crate) struct HostInner {
    pub(crate) doc: RefCell<BaseDocument>,
    pub(crate) listeners: RefCell<HashMap<NodeId, Vec<(String, Listener)>>>,
    /// live renderer handles per node (render.rs): a node no handle names and no parent holds is dropped
    pub(crate) handles: RefCell<HashMap<NodeId, usize>>,
    /// `<body>`, where content is mounted (as a page's `#app` is inside its body)
    pub(crate) body: NodeId,
    /// the document's own listeners (`document.addEventListener`): after bubbling, as in a browser
    pub(crate) root_listeners: RefCell<Vec<(u64, String, lazuli_universal::claims::RootListener)>>,
    pub(crate) next_root: Cell<u64>,
    /// the forms Blitz submitted while it handled an event (its navigation provider's), delivered after it as
    /// `submit` events
    pub(crate) submitted: std::sync::Arc<std::sync::Mutex<Vec<FormPost>>>,
}

/// What Blitz did by itself while it handled an event: a form it submitted (a POST: its navigation provider got the
/// action and the fields it read from the form), or a link it followed (a GET: the URL)
pub(crate) enum FormPost { Form { fields: Vec<(String, String)>, files: bool }, Link(String) }
/// A form's submit as the router hears it: the button that submitted it, and its fields
pub(crate) struct Submit { pub(crate) submitter: Option<NodeId>, pub(crate) fields: Vec<(String, String)>, pub(crate) files: bool }

/// The document's navigation provider: Blitz follows a link or submits a form through it. A link is the router's (its
/// click is a document event); a form's POST is kept, to be delivered as its `submit` once Blitz is done with the
/// event. (A GET form, a navigation with its fields in the URL, isn't an action's: nothing to do.)
struct Navigations(std::sync::Arc<std::sync::Mutex<Vec<FormPost>>>);
impl blitz_traits::navigation::NavigationProvider for Navigations {
    fn navigate_to(&self, options: blitz_traits::navigation::NavigationOptions) {
        use blitz_traits::net::{Body, EntryValue};
        let post = match options.document_resource {
            Body::Form(form) => {
                let mut files = false;
                let fields = form.0.into_iter().filter_map(|e| match e.value { EntryValue::String(v) => Some((e.name, v)), _ => { files = true; None } }).collect();
                FormPost::Form { fields, files }
            }
            _ => FormPost::Link(options.url.to_string()),
        };
        if let Ok(mut s) = self.0.lock() { s.push(post) }
    }
}
port::thread_local! { static OPENER: RefCell<Option<Rc<dyn Fn(&str)>>> = const { RefCell::new(None) }; }
/// Where a link out of the app goes: the system's browser (or mail app); a test replaces it
pub fn set_link_opener(f: Option<Rc<dyn Fn(&str)>>) { OPENER.with(|o| *o.borrow_mut() = f) }
fn open_outside(url: &str) {
    if let Some(f) = OPENER.with(|o| o.borrow().clone()) { return f(url) }
    if let Err(e) = webbrowser::open(url) { port::console::error(&format!("lazuli-blitz: {url} could not be opened: {e}"), &[]) }
}

impl Default for Host { fn default() -> Self { Host::new() } }
impl Host {
    /// An empty document with Blitz's default user-agent stylesheet
    pub fn new() -> Host {
        let submitted = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut doc = BaseDocument::new(DocumentConfig {
            ua_stylesheets: vec![UserAgentStylesheet::default_sheet(), UserAgentStylesheet::parse(BROWSER_PARITY_CSS)],
            navigation_provider: Some(std::sync::Arc::new(Navigations(submitted.clone()))),
            ..Default::default()
        });
        // an HTML document's shape, so CSS sees what it sees in a browser (`html`, `body`, a root element that is not
        // the app: `margin: auto` centres in the body's width)
        let body = {
            let root = doc.root_node().id;
            let mut m = doc.mutate();
            let html = m.create_element(blitz_dom::qual_name!("html", html), vec![]);
            let head = m.create_element(blitz_dom::qual_name!("head", html), vec![]);
            let body = m.create_element(blitz_dom::qual_name!("body", html), vec![]);
            m.append_children(html, &[head, body]);
            m.append_children(root, &[html]);
            body
        };
        Host(Rc::new(HostInner { doc: RefCell::new(doc), listeners: RefCell::default(), handles: RefCell::default(), body, root_listeners: RefCell::default(), next_root: Cell::new(0), submitted }))
    }
    /// Adds an author stylesheet (the app's: lazuli-cli's Tailwind build), as a `<style>` in the document's `<head>`,
    /// made fit for Blitz first ([`for_blitz`])
    pub fn add_style(&self, css: &str) {
        let css = for_blitz(css);
        let mut doc = self.0.doc.borrow_mut();
        let head = doc.get_node(self.0.body).and_then(|b| b.parent).and_then(|html| doc.get_node(html)).and_then(|h| h.children.first().copied()).expect("lazuli-blitz: a <head>");
        let mut m = doc.mutate();
        let style = m.create_element(blitz_dom::qual_name!("style", html), vec![]);
        let text = m.create_text_node(&css);
        m.append_children(style, &[text]);
        m.append_children(head, &[style]);
    }
    /// The shared document (the renderer mutates it through `doc.borrow_mut().mutate()`)
    pub fn document(&self) -> std::cell::RefMut<'_, BaseDocument> { self.0.doc.borrow_mut() }
    /// The document, read only
    pub fn read(&self) -> std::cell::Ref<'_, BaseDocument> { self.0.doc.borrow() }
    /// The node content is mounted under: the document's `<body>`
    pub fn root(&self) -> NodeId { self.0.body }
    /// `node.addEventListener(name, f)`; `name` as Blitz names events (`"click"`)
    pub fn add_listener(&self, node: NodeId, name: &str, f: Listener) {
        self.0.listeners.borrow_mut().entry(node).or_default().push((name.to_string(), f))
    }
    /// Removes every listener for `name` on `node` (the renderer sets one handler per event prop)
    pub fn remove_listeners(&self, node: NodeId, name: &str) {
        if let Some(ls) = self.0.listeners.borrow_mut().get_mut(&node) { ls.retain(|(n, _)| n != name) }
    }
    /// Forgets a removed node's listeners
    pub fn forget(&self, node: NodeId) { self.0.listeners.borrow_mut().remove(&node); }

    /// Runs the listeners for recorded dispatches, in bubbling order (the document is not borrowed here)
    fn deliver(&self, recorded: Vec<(Vec<NodeId>, DomEvent)>) {
        for (chain, dom) in recorded {
            let Some(&target) = chain.first() else { continue };
            let name = dom.name();
            // a browser dispatches no mouse event, `click` included, to a disabled form control or what is inside it
            // (Blitz itself already takes no default action there): neither does the host
            if matches!(name, "click" | "dblclick" | "auxclick" | "contextmenu" | "mousedown" | "mouseup") && self.in_disabled_control(&chain) { continue }
            let prevented = Rc::new(Cell::new(false));
            let mut stopped = false;
            for &node in &chain {
                // the handlers as they are now (a listener may add or remove listeners)
                let ls: Vec<Listener> = self.0.listeners.borrow().get(&node)
                    .map(|v| v.iter().filter(|(n, _)| *n == name).map(|(_, f)| f.clone()).collect()).unwrap_or_default();
                if ls.is_empty() { continue }
                let ev = Event { name, target, current: node, dom: dom.clone(), stopped: Cell::new(false), prevented: prevented.clone() };
                for f in ls { f(&ev) }
                if ev.stopped.get() { stopped = true; break }
            }
            // the document's listeners: last, unless a node's listener stopped the event
            if stopped { continue }
            let roots: Vec<lazuli_universal::claims::RootListener> = self.0.root_listeners.borrow().iter().filter(|(_, n, _)| n == name).map(|(_, _, f)| f.clone()).collect();
            if roots.is_empty() { continue }
            let ev = render::RootEv { host: self.clone(), chain: chain.clone(), dom: Some(dom.clone()), prevented: prevented.clone(), submit: None };
            for f in roots { if let Err(e) = f(&ev) { port::console::error("lazuli-blitz: a document listener threw:", &[port::Value::new(e)]) } }
        }
    }

    /// whether the event's path (target first) goes through a disabled `button`, `input`, `select` or `textarea`
    fn in_disabled_control(&self, chain: &[NodeId]) -> bool {
        let doc = self.0.doc.borrow();
        chain.iter().any(|&id| doc.get_node(id).and_then(|n| n.element_data()).is_some_and(|e| {
            matches!(&*e.name.local, "button" | "input" | "select" | "textarea") && e.attr(blitz_dom::local_name!("disabled")).is_some()
        }))
    }
    /// Feeds one UI event (pointer, key, ...) through Blitz's driver, then runs the listeners
    pub fn dispatch(&self, event: UiEvent) {
        let recorded = Rc::new(RefCell::new(Vec::new()));
        {
            let mut doc = self.0.doc.borrow_mut();
            EventDriver::new(&mut *doc, Recorder(recorded.clone())).handle_ui_event(event);
        }
        let r = recorded.take();
        let chains: Vec<Vec<NodeId>> = r.iter().map(|(c, _)| c.clone()).collect();
        self.deliver(r);
        self.deliver_submits(&chains);
    }

    /// The forms Blitz submitted while handling an event, as `submit` events: the form is the one the event's target
    /// is in, the submitter the target when it is a button. A form nothing in the app handles says so (a native window
    /// has one document: a form can't post it away).
    fn deliver_submits(&self, chains: &[Vec<NodeId>]) {
        let posts: Vec<FormPost> = self.0.submitted.lock().map(|mut s| std::mem::take(&mut *s)).unwrap_or_default();
        for post in posts {
            // a link Blitz followed: one out of the app opens with the system (the app's own paths are the router's)
            let (fields, files) = match post {
                FormPost::Link(url) => { if let Some(u) = lazuli_universal::claims::outside_link(&url, "http://localhost/") { open_outside(&u) } continue }
                FormPost::Form { fields, files } => (fields, files),
            };
            let tag = |id: NodeId| self.0.doc.borrow().get_node(id).and_then(|n| n.element_data().map(|e| e.name.local.to_string())).unwrap_or_default();
            let Some((chain, at)) = chains.iter().rev().find_map(|c| c.iter().position(|&id| tag(id) == "form").map(|i| (c, i))) else {
                port::console::error("lazuli-blitz: a form was submitted, but not from an element inside it (a control linked by `form=`): it can't reach the app yet", &[]);
                continue;
            };
            let submitter = chain.first().copied().filter(|&id| matches!(tag(id).as_str(), "button" | "input") && at > 0);
            let prevented = Rc::new(Cell::new(false));
            let ev = render::RootEv { host: self.clone(), chain: chain[at..].to_vec(), dom: None, prevented: prevented.clone(), submit: Some(Submit { submitter, fields, files }) };
            let roots: Vec<lazuli_universal::claims::RootListener> = self.0.root_listeners.borrow().iter().filter(|(_, n, _)| n == "submit").map(|(_, _, f)| f.clone()).collect();
            for f in roots { if let Err(e) = f(&ev) { port::console::error("lazuli-blitz: a document listener threw:", &[port::Value::new(e)]) } }
            if !prevented.get() {
                port::console::error("lazuli-blitz: this form can't submit from the app yet (no action handles it, and the window has one document: bind it to an action)", &[]);
            }
        }
    }
    /// Dispatches events Blitz queued (focus, resize observers, ...), then runs port's ready work. Returns whether
    /// anything may have changed, and when the next timer is due.
    pub fn step(&self) -> (bool, Option<std::time::Duration>) {
        let recorded = Rc::new(RefCell::new(Vec::new()));
        let had_events = {
            let mut doc = self.0.doc.borrow_mut();
            let pending = doc.has_pending_events();
            if pending { EventDriver::new(&mut *doc, Recorder(recorded.clone())).flush_pending_events() }
            pending
        };
        let r = recorded.take();
        let ran_listeners = !r.is_empty();
        let chains: Vec<Vec<NodeId>> = r.iter().map(|(c, _)| c.clone()).collect();
        self.deliver(r);
        self.deliver_submits(&chains);
        let worked = QUEUED.with(|q| q.replace(false));
        let next = port::run_ready();
        (had_events || ran_listeners || worked, next)
    }
}

/// The stylesheet as Blitz can use it: a selector list with a `:has(..)` selector is dropped whole by Blitz's CSS engine,
/// so those selectors are taken out of the list and the rule kept for the others. daisyUI's themes are such rules
/// (`:root:has(input.theme-controller[value=x]:checked), [data-theme=x] { --color-primary: .. }`: the checkbox that
/// switches themes in CSS alone, which needs `:has`). A rule whose selectors all have `:has` stays as it is.
pub fn for_blitz(css: &str) -> std::borrow::Cow<'_, str> {
    if !css.contains(":has(") { return std::borrow::Cow::Borrowed(css) }
    let b = css.as_bytes();
    let mut out = String::with_capacity(css.len());
    // where the current prelude (what comes before a `{`) starts
    let mut start = 0;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'*') => { i = css[i + 2..].find("*/").map(|e| i + 2 + e + 2).unwrap_or(b.len()); continue }
            q @ (b'"' | b'\'') => {
                i += 1;
                while i < b.len() && b[i] != q { if b[i] == b'\\' { i += 1 } i += 1 }
                i += 1;
                continue
            }
            b'{' => {
                let prelude = &css[start..i];
                let t = prelude.trim_start();
                if !t.starts_with('@') && prelude.contains(":has(") {
                    let lead = &prelude[..prelude.len() - t.len()];
                    let kept: Vec<&str> = split_top(t).into_iter().filter(|s| !s.contains(":has(")).collect();
                    out.push_str(lead);
                    if kept.is_empty() { out.push_str(t) } else { out.push_str(&kept.iter().map(|s| s.trim()).collect::<Vec<_>>().join(",")); out.push(' ') }
                } else { out.push_str(prelude) }
                out.push('{');
                start = i + 1;
            }
            b'}' | b';' => { out.push_str(&css[start..=i]); start = i + 1 }
            _ => {}
        }
        i += 1;
    }
    out.push_str(&css[start.min(css.len())..]);
    std::borrow::Cow::Owned(out)
}

/// A selector list's selectors (split at the commas outside parentheses and brackets)
fn split_top(list: &str) -> Vec<&str> {
    let (mut parts, mut depth, mut from) = (vec![], 0i32, 0);
    for (i, c) in list.char_indices() {
        match c { '(' | '[' => depth += 1, ')' | ']' => depth -= 1, ',' if depth == 0 => { parts.push(&list[from..i]); from = i + 1 } _ => {} }
    }
    parts.push(&list[from..]);
    parts
}

#[cfg(test)]
mod tests {
    #[test]
    fn has_selectors_leave_their_lists() {
        let css = "@layer base {\n  :root:has(input.theme-controller[value=light]:checked),[data-theme=light] { --c: red; }\n  :where(:root),:root:has(input[value=\"a,b\"]:checked),[data-theme=\"lazuli\"] {\n    --c: blue;\n  }\n}\n/* a:has(b), c { } */ .x:has(.y) { color: red; }\n.z { content: \"{:has(\"; }";
        let out = super::for_blitz(css);
        assert!(out.contains("[data-theme=light] { --c: red; }"), "{out}");
        assert!(out.contains(":where(:root),[data-theme=\"lazuli\"] {\n    --c: blue;"), "{out}");
        // (all of a list's selectors have :has: as it was; comments and strings as they were)
        assert!(out.contains(".x:has(.y) { color: red; }") && out.contains("/* a:has(b), c { } */") && out.contains("content: \"{:has(\";"), "{out}");
        assert!(matches!(super::for_blitz(".a { color: red }"), std::borrow::Cow::Borrowed(_)));
    }
}

/// Records each dispatch (its chain and event) instead of running listeners while the driver holds the document
struct Recorder(Rc<RefCell<Vec<(Vec<NodeId>, DomEvent)>>>);
impl EventHandler for Recorder {
    fn handle_event(&mut self, chain: &[NodeId], event: &mut DomEvent, _doc: &mut dyn Document, _state: &mut EventState) {
        self.0.borrow_mut().push((chain.to_vec(), event.clone()))
    }
}

port::thread_local! {
    /// The window's waker, refreshed at each poll
    static WAKER: RefCell<Option<Waker>> = const { RefCell::new(None) };
    /// Work was queued since the last step (the window should redraw after running it)
    static QUEUED: Cell<bool> = const { Cell::new(false) };
}

/// The `Document` the window holds: the host's shared document, its events and its loop
pub struct HostDocument(pub Host);
impl Document for HostDocument {
    fn inner(&self) -> DocGuard<'_> { DocGuard::RefCell(self.0 .0.doc.borrow()) }
    fn inner_mut(&mut self) -> DocGuardMut<'_> { DocGuardMut::RefCell(self.0 .0.doc.borrow_mut()) }
    fn handle_ui_event(&mut self, event: UiEvent) { self.0.dispatch(event) }
    fn poll(&mut self, task_context: Option<TaskContext>) -> bool {
        if let Some(cx) = &task_context { WAKER.with(|w| *w.borrow_mut() = Some(cx.waker().clone())) }
        let (changed, next) = self.0.step();
        if let (Some(due), Some(cx)) = (next, &task_context) {
            // a pending timer: wake the window when it is due (the waker is `Send`)
            let waker = cx.waker().clone();
            std::thread::spawn(move || { std::thread::sleep(due); waker.wake() });
        }
        changed
    }
}

/// Wires port's event loop to the window: queued work marks a step as changing things and wakes the window
fn install_waker() {
    port::set_waker(|| {
        QUEUED.with(|q| q.set(true));
        if let Some(w) = WAKER.with(|w| w.borrow().clone()) { w.wake() }
    });
}

/// Opens a window showing the host's document and runs until it is closed
pub fn launch(host: Host) {
    use blitz_shell::{create_default_event_loop, BlitzApplication, BlitzShellProxy, WindowConfig};
    install_waker();
    let event_loop = create_default_event_loop();
    let (proxy, receiver) = BlitzShellProxy::new(event_loop.create_proxy());
    let mut app = BlitzApplication::new(proxy, receiver);
    app.add_window(WindowConfig::new(Box::new(HostDocument(host)) as Box<dyn Document>, anyrender_vello::VelloWindowRenderer::new()));
    event_loop.run_app(app).unwrap();
}

/// Tests without a window: render to PNG, click a node, run the loop
pub mod headless {
    use super::*;
    use blitz_traits::events::{BlitzPointerEvent, BlitzPointerId, MouseEventButton, MouseEventButtons, Point, PointerCoords,
        PointerDetails};

    /// Sets the viewport (CSS pixels, scale 1) and lays the document out
    pub fn layout(host: &Host, width: u32, height: u32) {
        let mut doc = host.0.doc.borrow_mut();
        doc.set_viewport(blitz_traits::shell::Viewport::new(width, height, 1.0, blitz_traits::shell::ColorScheme::Light));
        doc.resolve(0.0);
    }
    /// Lays out and renders the document offscreen (no window, no screen capture): RGBA bytes
    pub fn render(host: &Host, width: u32, height: u32) -> Vec<u8> {
        layout(host, width, height);
        let mut doc = host.0.doc.borrow_mut();
        anyrender::render_to_buffer::<anyrender_vello::VelloImageRenderer, _>(
            |scene| blitz_paint::paint_scene(scene, &mut doc, 1.0, width, height, 0, 0), width, height)
    }
    /// Renders to a PNG file
    pub fn render_png(host: &Host, width: u32, height: u32, path: &str) {
        let rgba = render(host, width, height);
        let f = std::io::BufWriter::new(std::fs::File::create(path).expect("render_png: create the file"));
        let mut e = png::Encoder::new(f, width, height);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        e.write_header().and_then(|mut w| w.write_image_data(&rgba)).expect("render_png: write the PNG");
    }
    fn pointer(x: f32, y: f32, buttons: MouseEventButtons) -> BlitzPointerEvent {
        BlitzPointerEvent {
            id: BlitzPointerId::MOUSE, is_primary: true,
            coords: PointerCoords { page_x: x, page_y: y, screen_x: x, screen_y: y, client_x: x, client_y: y },
            button: MouseEventButton::Main, buttons, mods: keyboard_types::Modifiers::empty(), details: PointerDetails::default(),
            element: Point { x: 0.0, y: 0.0 }, active_pointers: std::sync::Arc::new(atomic_refcell::AtomicRefCell::new(vec![])),
        }
    }
    /// A mouse click at the centre of `node`'s laid-out box. The viewport must be set ([`layout`] once); the layout is
    /// brought up to date first, so changes since then are clicked as they are.
    pub fn click(host: &Host, node: NodeId) {
        host.0.doc.borrow_mut().resolve(0.0);
        // the node's box as the viewport sees it (`getBoundingClientRect`): an inline element (a `<label>`, a `<span>`)
        // has no layout box of its own, only line fragments, which this unites
        let (x, y) = {
            let doc = host.0.doc.borrow();
            let r = doc.get_client_bounding_rect(node).expect("click: no such node");
            ((r.x + r.width / 2.0) as f32, (r.y + r.height / 2.0) as f32)
        };
        host.dispatch(UiEvent::PointerMove(pointer(x, y, MouseEventButtons::None)));
        host.dispatch(UiEvent::PointerDown(pointer(x, y, MouseEventButtons::Primary)));
        host.dispatch(UiEvent::PointerUp(pointer(x, y, MouseEventButtons::None)));
    }
    /// Runs what a frame would: queued Blitz events, listeners, and port's ready microtasks and due timers
    pub fn settle(host: &Host) { let _ = host.step(); }

    /// The pointer moved over the centre of `node` (hover styles, the cursor)
    pub fn hover(host: &Host, node: NodeId) {
        host.0.doc.borrow_mut().resolve(0.0);
        let (x, y) = {
            let doc = host.0.doc.borrow();
            let r = doc.get_client_bounding_rect(node).expect("hover: no such node");
            ((r.x + r.width / 2.0) as f32, (r.y + r.height / 2.0) as f32)
        };
        host.dispatch(UiEvent::PointerMove(pointer(x, y, MouseEventButtons::None)));
    }
    /// Two clicks in the same place in quick succession: Blitz sees a double click (`dblclick`)
    pub fn double_click(host: &Host, node: NodeId) { click(host, node); click(host, node); settle(host); }
    /// Presses and releases a named key (`"Enter"`, `"Escape"`, `"Backspace"`, ...) on the focused node
    pub fn press_key(host: &Host, key: &str) {
        use blitz_traits::events::{BlitzKeyEvent, KeyState};
        use keyboard_types::{Code, Key, Location, Modifiers};
        let k: Key = key.parse().unwrap_or_else(|_| Key::Character(key.to_string()));
        for state in [KeyState::Pressed, KeyState::Released] {
            let ev = BlitzKeyEvent { key: k.clone(), code: Code::Unidentified, modifiers: Modifiers::empty(), location: Location::Standard,
                is_auto_repeating: false, is_composing: false, state, text: None };
            host.dispatch(if state == KeyState::Pressed { UiEvent::KeyDown(ev) } else { UiEvent::KeyUp(ev) });
        }
        settle(host);
    }
    /// Types `text` into `node` (a text field) as a person would: a click focuses it, then a key press and release per
    /// character. Blitz's own editing changes the field and queues its `input` events; [`settle`] delivers them.
    pub fn type_text(host: &Host, node: NodeId, text: &str) {
        use blitz_traits::events::{BlitzKeyEvent, KeyState};
        use keyboard_types::{Code, Key, Location, Modifiers};
        click(host, node);
        settle(host);
        for ch in text.chars() {
            for state in [KeyState::Pressed, KeyState::Released] {
                let ev = BlitzKeyEvent {
                    key: Key::Character(ch.to_string()), code: Code::Unidentified, modifiers: Modifiers::empty(), location: Location::Standard,
                    is_auto_repeating: false, is_composing: false, state, text: (state == KeyState::Pressed).then(|| smol_str::SmolStr::new(ch.to_string())),
                };
                host.dispatch(if state == KeyState::Pressed { UiEvent::KeyDown(ev) } else { UiEvent::KeyUp(ev) });
            }
            settle(host);
        }
    }
}
