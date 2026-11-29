//! Lazuli drawn by a webview (wry): the app runs natively, as with Blitz; the page is the webview's. lazuli's facade
//! calls [`launch`] from `mount` when the build says so (`--cfg lazuli_renderer="webview"`: `lazuli run`).
//!
//! * The renderer keeps a mirror of the page's tree here (the universal renderer asks for a node's parent, first
//!   child, next sibling, and needs the answer at once) and records each change as an operation; after each turn of
//!   port's loop, what was recorded goes to the page as a numbered batch in one `evaluate_script`
//!   (`__lz.apply(seq, ops)`).
//! * The page (`page.js`) comes from the app's own protocol (`lazuli://localhost/`). A node's listener there asks the
//!   app and waits, as Dioxus's desktop does (a synchronous request to `/__ev`, the event in a header): the handler
//!   runs here while the page's event is still happening, and the answer says whether it called `preventDefault()` or
//!   `stopPropagation()`, and carries every batch the page hasn't applied, this event's changes among them (a focus
//!   moved is moved before the event ends). With the event comes what the handler may want of the page, read as it
//!   happened (the page can't be asked while it waits): `value`, `checked`, `key`, the modifier keys, the pointer,
//!   `activeElement`, and the listening element's `rect` and scroll. [`measure`] asks for an element's box later.
//! * The document's listeners (the router's) still hear events after the page's are over: the page prevents what an
//!   app's handler would (a link's click when it has a listener: the legacy router's `<A>`; a form's submit). The app's
//!   page is its only page, so the page never follows a link inside the app: every such click is stopped there and
//!   comes here as a document event, where the router navigates in the app; a link nothing in the app handles (an
//!   external URL, a `target`, a `download`) says it can't open yet.
//! * A node lives while it is in the page or a handle names it; then it is dropped here and in the page.
//!
//! Checking an app without a screen: with `LAZULI_WEBVIEW_TEST` set to a script, the host runs it in the page once the
//! app has rendered; the script calls `__lazuliTestDone(text)`, and the host prints `lazuli-test: <text>` on stdout
//! and exits (0). The window stays hidden while it does.
#![cfg(not(limonite))]

// per platform: what the platform needs of the host (entry points, packaging hooks)
#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "ios")]
mod ios;

use lazuli_universal::{createRenderer, Renderer, RendererOptions};
use port::{Func, Key, KeyId, Object, PropertyKey, Thrown, Trace, Value};
use serde_json::{json, Value as J};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

pub type R<T> = Result<T, Thrown>;

/// The page's script: applies the host's operations, posts events back
const PAGE_JS: &str = include_str!("page.js");

/// A node of the mirror: its parent and children (ids; 0 is the page's `#app`), and an element's tag and attributes
/// (what claim handlers ask: the router's link state)
#[derive(Default)]
struct N { parent: Option<u32>, children: Vec<u32>, text: bool, tag: String, attrs: Vec<(String, String)> }

struct Page {
    nodes: RefCell<HashMap<u32, N>>,
    next: Cell<u32>,
    /// what changed since the last send
    ops: RefCell<Vec<J>>,
    /// each node's listeners, by event name
    listeners: RefCell<HashMap<(u32, String), Value>>,
    /// handles naming each node (a node no handle names and no parent holds is dropped)
    handles: RefCell<HashMap<u32, usize>>,
    /// the document's listeners (the router's), by event name
    root_listeners: RefCell<Vec<(u64, String, lazuli_universal::claims::RootListener)>>,
    next_root: Cell<u64>,
    /// the last batch of operations numbered, and the batches the page hasn't said it applied (page.js: a batch comes
    /// pushed or in an event's answer, whichever reaches it first)
    seq: Cell<u64>,
    unacked: RefCell<Vec<(u64, J)>>,
    /// measures asked of the page ([`measure`]), by number
    measures: RefCell<HashMap<u64, Box<dyn FnOnce(Option<Rect>)>>>,
    next_measure: Cell<u64>,
    /// each element's box as the page last reported it (a measure's answer, an event's `rect`)
    boxes: RefCell<HashMap<u32, Rect>>,
}
impl Page {
    fn op(&self, o: J) { self.ops.borrow_mut().push(o) }
    /// What was recorded, as the next numbered batch (`None`: nothing was)
    fn take_batch(&self) -> Option<(u64, J)> {
        let ops = std::mem::take(&mut *self.ops.borrow_mut());
        if ops.is_empty() { return None }
        let seq = self.seq.get() + 1;
        self.seq.set(seq);
        self.unacked.borrow_mut().push((seq, J::Array(ops.clone())));
        Some((seq, J::Array(ops)))
    }
    /// The page has applied every batch up to `seq`
    fn acked(&self, seq: u64) { self.unacked.borrow_mut().retain(|(s, _)| *s > seq) }
    fn add(&self, text: bool) -> u32 {
        let id = self.next.get();
        self.next.set(id + 1);
        self.nodes.borrow_mut().insert(id, N { text, ..N::default() });
        id
    }
    /// an attribute, in the mirror and the page (`None` removes it)
    fn set_attr(&self, id: u32, name: &str, value: Option<String>) {
        if let Some(n) = self.nodes.borrow_mut().get_mut(&id) {
            n.attrs.retain(|(k, _)| k != name);
            if let Some(v) = &value { n.attrs.push((name.to_string(), v.clone())) }
        }
        self.op(json!(["a", id, name, value]));
    }
    fn detach(&self, id: u32) {
        let mut ns = self.nodes.borrow_mut();
        let Some(p) = ns.get_mut(&id).and_then(|n| n.parent.take()) else { return };
        if let Some(pn) = ns.get_mut(&p) { pn.children.retain(|c| *c != id) }
    }
}

struct Handle { id: u32, page: Weak<Page> }
impl Drop for Handle {
    fn drop(&mut self) {
        let Some(page) = self.page.upgrade() else { return };
        let gone = { let mut hs = page.handles.borrow_mut(); let n = hs.get_mut(&self.id).expect("a handle is counted"); *n -= 1; if *n == 0 { hs.remove(&self.id); true } else { false } };
        // (queued, not run: no Drop runs code, port/PORT.md)
        if gone { let id = self.id; port::queue_microtask(move || collect_if_detached(&page, id)); }
    }
}
/// A node of the page as the renderer holds it
#[derive(Clone)]
pub struct WNode(Rc<Handle>);
impl PartialEq for WNode { fn eq(&self, o: &WNode) -> bool { self.0.id == o.0.id } }
impl Trace for WNode { fn is_type_tracked() -> bool { false } }
impl Key for WNode { fn key(&self) -> KeyId { KeyId::Host(self.0.id as u64) } }

fn node_value(page: &Rc<Page>, id: u32) -> Value {
    *page.handles.borrow_mut().entry(id).or_insert(0) += 1;
    Value::keyed(WNode(Rc::new(Handle { id, page: Rc::downgrade(page) })))
}
fn node_id(v: &Value) -> Option<u32> { v.is::<WNode>().then(|| v.get::<WNode>().0.id) }
fn id_of(v: &Value, what: &str) -> R<u32> { node_id(v).ok_or_else(|| Thrown::new(port::TypeError(format!("lazuli-webview {what}: not a node")))) }
fn opt(page: &Rc<Page>, id: Option<u32>) -> Value { id.map(|i| node_value(page, i)).unwrap_or_else(Value::null) }

/// No handle names it and no parent holds it: drop it and its subtree, here and in the page
fn collect_if_detached(page: &Rc<Page>, id: u32) {
    if id == 0 || page.handles.borrow().contains_key(&id) { return }
    let subtree = {
        let ns = page.nodes.borrow();
        let Some(n) = ns.get(&id) else { return };
        if n.parent.is_some() { return }
        let mut all = vec![id];
        let mut i = 0;
        while i < all.len() { if let Some(n) = ns.get(&all[i]) { all.extend(n.children.iter().copied()) } i += 1 }
        all
    };
    for n in &subtree {
        page.nodes.borrow_mut().remove(n);
        page.listeners.borrow_mut().retain(|(k, _), _| k != n);
        page.op(json!(["d", n]));
    }
}

/// What a JS-style value is as attribute text: `None` removes the attribute (the Blitz host's rule)
fn attr_text(v: &Value) -> Option<String> {
    if v.is_undefined() || v.is_null() { return None }
    if v.is::<bool>() { return v.get::<bool>().then(String::new) }
    if let Some(s) = v.as_string() { return Some(s) }
    let n = v.to_number();
    if !n.is_nan() { return Some(port::number_to_string(n)) }
    Some(String::new())
}
/// `onClick` / `onclick` / `on:click` → `click`
fn event_name(prop: &str) -> Option<String> {
    if let Some(e) = prop.strip_prefix("on:") { return Some(e.to_string()) }
    let rest = prop.strip_prefix("on")?;
    rest.chars().next().filter(|c| c.is_ascii_uppercase() || prop.len() > 2 && prop == prop.to_ascii_lowercase()).map(|_| rest.to_ascii_lowercase())
}
/// a property's value for the page (a JSON value: a boolean, a number, text)
fn js_value(v: &Value) -> J {
    if v.is_undefined() || v.is_null() { return J::Null }
    if v.is::<bool>() { return J::Bool(v.get::<bool>()) }
    if let Some(s) = v.as_string() { return J::String(s) }
    let n = v.to_number();
    if !n.is_nan() { return json!(n) }
    J::Null
}

// ---- claims and the document's events (lazuli_universal::claims): what the router's links need

/// What the mirror answers about elements
struct Elements(Rc<Page>);
impl lazuli_universal::claims::ElementHost for Elements {
    fn tag(&self, node: &Value) -> String { node_id(node).and_then(|id| self.0.nodes.borrow().get(&id).map(|n| n.tag.clone())).unwrap_or_default() }
    fn get_attribute(&self, node: &Value, name: &str) -> Option<String> {
        let id = node_id(node)?;
        self.0.nodes.borrow().get(&id)?.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone())
    }
    fn set_attribute(&self, node: &Value, name: &str, value: &str) { if let Some(id) = node_id(node) { self.0.set_attr(id, name, Some(value.to_string())) } }
    fn remove_attribute(&self, node: &Value, name: &str) { if let Some(id) = node_id(node) { self.0.set_attr(id, name, None) } }
    fn is_connected(&self, node: &Value) -> bool {
        let Some(mut id) = node_id(node) else { return false };
        let ns = self.0.nodes.borrow();
        loop {
            if id == 0 { return true }
            match ns.get(&id).and_then(|n| n.parent) { Some(p) => id = p, None => return false }
        }
    }
    /// The app's page has no address of its own (wry loads it as HTML): links resolve against `http://localhost/`, as
    /// in Blitz (an http origin, so the router manages the app's own paths; another origin is an external link)
    fn base_uri(&self) -> String { "http://localhost/".into() }
    fn origin(&self) -> String { "http://localhost".into() }
}

/// An event as the document's listeners see it: after the page's event is over (a link click inside the app the page
/// has already stopped)
struct RootEv { page: Rc<Page>, path: Vec<u32>, button: i32, modified: bool, prevented: Cell<bool>, submitter: Option<u32>, fields: Option<(Vec<(String, String)>, bool)> }
impl lazuli_universal::claims::RootEvent for RootEv {
    fn default_prevented(&self) -> bool { self.prevented.get() }
    fn button(&self) -> i32 { self.button }
    fn modified(&self) -> bool { self.modified }
    fn path(&self) -> Vec<Value> { self.path.iter().map(|id| node_value(&self.page, *id)).collect() }
    fn prevent_default(&self) { self.prevented.set(true) }
    fn submitter(&self) -> Option<Value> { self.submitter.filter(|id| self.page.nodes.borrow().contains_key(id)).map(|id| node_value(&self.page, id)) }
    fn form_data(&self) -> R<port::FormData> {
        let Some((fields, files)) = &self.fields else { return Err(port::Thrown::new(port::TypeError("lazuli-webview: this event isn't a form's submit".into()))) };
        if *files { return Err(port::Thrown::new(port::TypeError("lazuli-webview: this form has a file field, and a form's files don't cross to the app yet".into()))) }
        let d = port::FormData::new();
        for (k, v) in fields { d.append(k, v) }
        Ok(d)
    }
}

/// The page's document events, for the router. No viewport observer or idle callback crosses the bridge yet (the
/// trait's defaults: `viewportPreload` says so; the page counts as loaded; idle work runs on a timer).
struct Events(Rc<Page>);
impl lazuli_universal::claims::RootEvents for Events {
    fn listen(&self, kind: &str, handler: lazuli_universal::claims::RootListener) -> Func<dyn Fn() -> R<()>> {
        let p = &self.0;
        let id = p.next_root.get() + 1;
        p.next_root.set(id);
        let first = !p.root_listeners.borrow().iter().any(|(_, k, _)| k == kind);
        p.root_listeners.borrow_mut().push((id, kind.to_string(), handler));
        if first { p.op(json!(["dl", kind, true])) }
        let (page, kind) = (Rc::downgrade(p), kind.to_string());
        Func::from_rc(Rc::new(move || {
            let Some(p) = page.upgrade() else { return Ok(()) };
            p.root_listeners.borrow_mut().retain(|(i, _, _)| *i != id);
            if !p.root_listeners.borrow().iter().any(|(_, k, _)| *k == kind) { p.op(json!(["dl", kind, false])) }
            Ok(())
        }))
    }
    fn host(&self) -> Rc<dyn lazuli_universal::claims::ElementHost> { Rc::new(Elements(self.0.clone())) }
}

/// A document event from the page: `["dev", type, path, { button, mods, prevented }, link, listened]` (`link`: a
/// click on a link inside the app, which the page stopped; `listened`: a node's own click listener was on its path)
fn deliver_root(page: &Rc<Page>, msg: &J) {
    let Some(kind) = msg.get(1).and_then(J::as_str) else { return };
    let path: Vec<u32> = msg.get(2).and_then(J::as_array).map(|a| a.iter().filter_map(J::as_u64).map(|i| i as u32).filter(|i| page.nodes.borrow().contains_key(i)).collect()).unwrap_or_default();
    let info = msg.get(3).cloned().unwrap_or(J::Null);
    let ev = RootEv {
        page: page.clone(), path,
        button: info.get("button").and_then(J::as_i64).unwrap_or(0) as i32,
        modified: info.get("mods").and_then(J::as_bool).unwrap_or(false),
        prevented: Cell::new(info.get("prevented").and_then(J::as_bool).unwrap_or(false)),
        submitter: info.get("submitter").and_then(J::as_u64).map(|i| i as u32),
        fields: info.get("fields").and_then(J::as_array).map(|a| (a.iter().filter_map(|p| Some((p.get(0)?.as_str()?.to_string(), p.get(1)?.as_str()?.to_string()))).collect(), info.get("files").and_then(J::as_bool).unwrap_or(false))),
    };
    let ls: Vec<lazuli_universal::claims::RootListener> = page.root_listeners.borrow().iter().filter(|(_, k, _)| k == kind).map(|(_, _, f)| f.clone()).collect();
    for f in ls { if let Err(e) = f(&ev) { port::console::error("lazuli-webview: a document listener threw:", &[Value::new(e)]) } }
    let (link, listened) = (msg.get(4).and_then(J::as_bool).unwrap_or(false), msg.get(5).and_then(J::as_bool).unwrap_or(false));
    if link && !listened && !ev.prevented.get() {
        if kind == "submit" {
            port::console::error("lazuli-webview: this form can't submit from the app yet (no action handles it, and the app's page is its only page: bind it to an action, or handle on:submit)", &[]);
        } else {
            // a link out of the app opens with the system (the browser, the mail app); one of the app's own paths with
            // no router to take it, or a download, can't open
            let a = ev.path.iter().find_map(|id| page.nodes.borrow().get(id).filter(|n| n.tag == "a").map(|n| n.attrs.clone()));
            let attr = |k: &str| a.as_ref().and_then(|a| a.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()));
            match attr("href").filter(|_| attr("download").is_none()).and_then(|h| lazuli_universal::claims::outside_link(&h, "http://localhost/")) {
                Some(url) => open_outside(&url),
                None => port::console::error("lazuli-webview: this link can't open from the app (one of its own paths with no router to take it, or a `download`: the app's page is its only page)", &[]),
            }
        }
    }
}

fn renderer(page: &Rc<Page>) -> Renderer {
    // (the page's document events and the mirror's element answers, for the router's links)
    lazuli_universal::claims::set_root_events(Rc::new(Events(page.clone())));
    let p = page.clone();
    let set_property = move |node: &Value, name: &str, value: &Value, prev: &Value| -> R<()> {
        let id = id_of(node, "setProperty")?;
        if let Some(ev) = event_name(name) {
            let on = value.is_function();
            if on { p.listeners.borrow_mut().insert((id, ev.clone()), value.clone()); } else { p.listeners.borrow_mut().remove(&(id, ev.clone())); }
            p.op(json!(["l", id, ev, on]));
            return Ok(());
        }
        match name {
            "textContent" => {
                // (the page makes the text node: here the element has no children)
                let kids = std::mem::take(&mut p.nodes.borrow_mut().get_mut(&id).map(|n| std::mem::take(&mut n.children)).unwrap_or_default());
                for k in kids { if let Some(n) = p.nodes.borrow_mut().get_mut(&k) { n.parent = None } }
                p.op(json!(["c", id, attr_text(value).unwrap_or_default()]));
            }
            "value" | "checked" | "selected" => p.op(json!(["p", id, name, js_value(value)])),
            "style" if Object::from_value(value).is_some() => {
                let o = Object::from_value(value).unwrap();
                if let Some(pr) = Object::from_value(prev) {
                    for k in pr.keys()? { if !o.has(&k)? { p.op(json!(["s", id, k.as_str().unwrap_or_default(), J::Null])) } }
                }
                for k in o.keys()? { p.op(json!(["s", id, k.as_str().unwrap_or_default(), attr_text(&o.get(&k)?)])) }
            }
            _ => p.set_attr(id, if name == "className" { "class" } else { name }, attr_text(value)),
        }
        Ok(())
    };
    let set_property: Func<dyn Fn(&Value, &str, &Value, &Value) -> R<()>> = Func::from_rc(Rc::new(set_property));
    let sp = set_property.clone();
    let elements: Rc<dyn lazuli_universal::claims::ElementHost> = Rc::new(Elements(page.clone()));
    createRenderer(lazuli_universal::claims::withClaims(RendererOptions {
        createElement: Func::from_rc({ let p = page.clone(); Rc::new(move |tag: &str, static_props: Option<&Object>| {
            let id = p.add(false);
            if let Some(n) = p.nodes.borrow_mut().get_mut(&id) { n.tag = tag.to_ascii_lowercase() }
            p.op(json!(["e", id, tag]));
            let v = node_value(&p, id);
            if let Some(props) = static_props { for k in props.keys()? { sp(&v, &k.as_str().unwrap_or_default(), &props.get(&k)?, &Value::undefined())? } }
            Ok(v)
        }) }),
        createTextNode: Func::from_rc({ let p = page.clone(); Rc::new(move |text: &str| { let id = p.add(true); p.op(json!(["t", id, text])); Ok(node_value(&p, id)) }) }),
        createSentinel: None,
        replaceText: Func::from_rc({ let p = page.clone(); Rc::new(move |node: &Value, text: &str| { p.op(json!(["x", id_of(node, "replaceText")?, text])); Ok(()) }) }),
        isTextNode: Func::from_rc({ let p = page.clone(); Rc::new(move |node: &Value| Ok(node_id(node).is_some_and(|id| p.nodes.borrow().get(&id).is_some_and(|n| n.text)))) }),
        setProperty: set_property,
        insertNode: Func::from_rc({ let p = page.clone(); Rc::new(move |parent: &Value, node: &Value, anchor: &Value| {
            let (pa, n) = (id_of(parent, "insertNode")?, id_of(node, "insertNode")?);
            // (insertBefore moves a node: from where it is first)
            p.detach(n);
            let a = node_id(anchor);
            {
                let mut ns = p.nodes.borrow_mut();
                let kids = &mut ns.get_mut(&pa).ok_or_else(|| Thrown::new(port::TypeError("lazuli-webview insertNode: no parent".into())))?.children;
                match a.and_then(|a| kids.iter().position(|c| *c == a)) { Some(i) => kids.insert(i, n), None => kids.push(n) }
                if let Some(nn) = ns.get_mut(&n) { nn.parent = Some(pa) }
            }
            p.op(json!(["i", pa, n, a]));
            Ok(())
        }) }),
        removeNode: Func::from_rc({ let p = page.clone(); Rc::new(move |_parent: &Value, node: &Value| { let n = id_of(node, "removeNode")?; p.detach(n); p.op(json!(["r", n])); Ok(()) }) }),
        cleanupNodes: None,
        getParentNode: Func::from_rc({ let p = page.clone(); Rc::new(move |node: &Value| { let pa = node_id(node).and_then(|id| p.nodes.borrow().get(&id).and_then(|n| n.parent)); Ok(opt(&p, pa)) }) }),
        getFirstChild: Func::from_rc({ let p = page.clone(); Rc::new(move |node: &Value| { let c = node_id(node).and_then(|id| p.nodes.borrow().get(&id).and_then(|n| n.children.first().copied())); Ok(opt(&p, c)) }) }),
        getNextSibling: Func::from_rc({ let p = page.clone(); Rc::new(move |node: &Value| {
            let next = node_id(node).and_then(|id| {
                let ns = p.nodes.borrow();
                let pa = ns.get(&id)?.parent?;
                let kids = &ns.get(&pa)?.children;
                let i = kids.iter().position(|c| *c == id)?;
                kids.get(i + 1).copied()
            });
            Ok(opt(&p, next))
        }) }),
    }, elements))
}

port::thread_local! { static PAGE: RefCell<Option<Rc<Page>>> = const { RefCell::new(None) }; }

/// `element.focus()` for a node of this renderer (another renderer's node: nothing)
pub fn focus(node: &Value) {
    let Some(id) = node_id(node) else { return };
    PAGE.with(|p| if let Some(p) = p.borrow().as_ref() { p.op(json!(["f", id])) });
}

/// `el.style.setProperty(name, value)` (`None`: `removeProperty`) for a node of this renderer, with the page's
/// other changes
pub fn set_style(node: &Value, name: &str, value: Option<&str>) {
    let Some(id) = node_id(node) else { return };
    PAGE.with(|p| if let Some(p) = p.borrow().as_ref() { p.op(json!(["s", id, name, value])) });
}
/// The element's box as the page last reported it (a [`measure`]'s answer, or the box an event's listener had):
/// the page is another process, so a box read now is the last one known (`None`: none yet). [`measure`] asks again.
pub fn last_rect(node: &Value) -> Option<Rect> {
    let id = node_id(node)?;
    PAGE.with(|p| p.borrow().as_ref().and_then(|p| p.boxes.borrow().get(&id).copied()))
}
/// An element's box on the page (`getBoundingClientRect()`), in CSS pixels
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect { pub x: f64, pub y: f64, pub width: f64, pub height: f64 }
fn rect_of(j: &J) -> Option<Rect> {
    let n = |k: &str| j.get(k).and_then(J::as_f64);
    Some(Rect { x: n("x")?, y: n("y")?, width: n("width")?, height: n("height")? })
}
/// The element's box, measured by the page once what was changed before is on it, and handed to `then` (`None`: not
/// an element of this renderer's, or gone). The page is another process: the answer comes later, never at once (an
/// event's handler has the listening element's box in the event, `rect`).
pub fn measure(node: &Value, then: impl FnOnce(Option<Rect>) + 'static) {
    let Some(id) = node_id(node) else { return then(None) };
    PAGE.with(|p| {
        let Some(p) = p.borrow().clone() else { return then(None) };
        let n = p.next_measure.get() + 1;
        p.next_measure.set(n);
        p.measures.borrow_mut().insert(n, Box::new(then));
        p.op(json!(["m", id, n]));
    })
}

port::thread_local! { static OPENER: RefCell<Option<Rc<dyn Fn(&str)>>> = const { RefCell::new(None) }; }
/// Where a link out of the app goes: the system's browser (or mail app); a test replaces it. With
/// `LAZULI_WEBVIEW_TEST` set, the host prints what it would open instead (a check opens nothing).
pub fn set_link_opener(f: Option<Rc<dyn Fn(&str)>>) { OPENER.with(|o| *o.borrow_mut() = f) }
fn open_outside(url: &str) {
    if let Some(f) = OPENER.with(|o| o.borrow().clone()) { return f(url) }
    if std::env::var_os("LAZULI_WEBVIEW_TEST").is_some() { return println!("lazuli-webview: opens {url} outside the app") }
    if let Err(e) = webbrowser::open(url) { port::console::error(&format!("lazuli-webview: {url} could not be opened: {e}"), &[]) }
}

/// What the event loop is told: a message posted by the page, port's wake-up, or an event the page waits on (its
/// request, answered with [`wry::RequestAsyncResponder`])
enum Msg { Ipc(String), Wake, Event(String, wry::RequestAsyncResponder) }

/// An event from the page: the listener's node, the event's type, its target, and what the page read of it. Returns
/// whether the handler prevented the event's default, and whether it stopped its propagation.
fn deliver(page: &Rc<Page>, msg: &J) -> (bool, bool) {
    let (Some(node), Some(kind)) = (msg.get(1).and_then(J::as_u64), msg.get(2).and_then(J::as_str)) else { return (false, false) };
    let Some(f) = page.listeners.borrow().get(&(node as u32, kind.to_string())).cloned() else { return (false, false) };
    let o = Object::new();
    let set = |k: &str, v: Value| { let _ = o.set(&PropertyKey::str(k), v); };
    set("type", Value::with_eq(kind.to_string()));
    let target = msg.get(3).and_then(J::as_u64).map(|t| t as u32).filter(|t| page.nodes.borrow().contains_key(t)).unwrap_or(node as u32);
    set("target", node_value(page, target));
    set("currentTarget", node_value(page, node as u32));
    let data = msg.get(4).cloned().unwrap_or(J::Null);
    if let Some(v) = data.get("value").and_then(J::as_str) { set("value", Value::with_eq(v.to_string())) }
    if let Some(k) = data.get("key").and_then(J::as_str) { set("key", Value::with_eq(k.to_string())) }
    for k in ["checked", "shiftKey", "ctrlKey", "metaKey", "altKey"] { if let Some(b) = data.get(k).and_then(J::as_bool) { set(k, Value::with_eq(b)) } }
    for k in ["clientX", "clientY", "button", "deltaX", "deltaY", "scrollTop", "scrollHeight", "clientHeight"] { if let Some(n) = data.get(k).and_then(J::as_f64) { set(k, Value::with_eq(n)) } }
    // (what the page read as the event happened: the focused element, the listening element's box)
    let active = data.get("active").and_then(J::as_u64).map(|a| a as u32).filter(|a| page.nodes.borrow().contains_key(a));
    set("activeElement", opt(page, active));
    if let Some(r) = data.get("rect").and_then(rect_of) {
        page.boxes.borrow_mut().insert(node as u32, r);
        let b = Object::new();
        for (k, v) in [("x", r.x), ("y", r.y), ("width", r.width), ("height", r.height)] { let _ = b.set(&PropertyKey::str(k), Value::with_eq(v)); }
        set("rect", b.to_value());
    }
    let (prevented, stopped) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
    let flag = |c: &Rc<Cell<bool>>| { let c = c.clone(); Value::function(Func::from_rc(Rc::new(move |_: &Value, _: &[Value]| { c.set(true); Ok(Value::undefined()) }))) };
    set("preventDefault", flag(&prevented));
    set("stopPropagation", flag(&stopped));
    if let Err(err) = f.call(&Value::undefined(), &[o.to_value()]) { port::console::error("lazuli-webview: an event handler threw:", &[Value::new(err)]) }
    (prevented.get(), stopped.get())
}

/// `%XX` escapes back to their bytes (the event comes in a header, `encodeURIComponent`'s)
fn percent_decode(s: &str) -> String {
    let (b, mut out, mut i) = (s.as_bytes(), Vec::with_capacity(s.len()), 0);
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) { out.push(v); i += 3; continue }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Opens the app's window (on mobile, its screen) and runs it until it is closed. `app` builds the root view with the
/// renderer `set_renderer` is given first (the facade's `view!` renderer); `css` is the app's stylesheet (in the page's
/// head).
pub fn launch(app: fn() -> R<Value>, set_renderer: fn(&Renderer), css: &'static str) -> ! {
    use tao::event::{Event, StartCause, WindowEvent};
    use tao::event_loop::{ControlFlow, EventLoopBuilder};
    use tao::window::WindowBuilder;

    let test = std::env::var("LAZULI_WEBVIEW_TEST").ok();
    let event_loop = EventLoopBuilder::<Msg>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    // port's queued work wakes the loop
    { let proxy = proxy.clone(); port::set_waker(move || { let _ = proxy.send_event(Msg::Wake); }); }
    let page = Rc::new(Page {
        nodes: RefCell::new(HashMap::new()), next: Cell::new(1), ops: RefCell::new(vec![]), listeners: RefCell::new(HashMap::new()), handles: RefCell::new(HashMap::new()),
        root_listeners: RefCell::new(vec![]), next_root: Cell::new(0), seq: Cell::new(0), unacked: RefCell::new(vec![]), measures: RefCell::new(HashMap::new()), next_measure: Cell::new(0), boxes: RefCell::new(HashMap::new()),
    });
    page.nodes.borrow_mut().insert(0, N::default());
    PAGE.with(|p| *p.borrow_mut() = Some(page.clone()));
    let r = renderer(&page);
    set_renderer(&r);
    let root = node_value(&page, 0);
    // (the page owns the root while the window is open: the process ends with it)
    let dispose = r.render(&Func::from_rc(Rc::new(move || app())), &root).expect("lazuli::mount");
    std::mem::forget(dispose);
    let ready = Cell::new(false);
    let tested = Cell::new(false);
    let can_go_back = Cell::new(false);

    // the page has what was recorded (once it is ready for it), as the next batch
    let send = |page: &Rc<Page>, webview: &wry::WebView| {
        let Some((seq, ops)) = page.take_batch() else { return };
        let _ = webview.evaluate_script(&format!("__lz.apply({seq}, {ops})"));
    };
    // (made once the loop runs: on iOS, UIKit is there only then)
    let mut held: Option<(tao::window::Window, wry::WebView)> = None;
    let title = std::env::args().next().and_then(|a| a.rsplit('/').next().map(String::from)).unwrap_or_else(|| "Lazuli".into());
    event_loop.run(move |event, target, flow| {
        match event {
            Event::NewEvents(StartCause::Init) => {
                *flow = ControlFlow::Wait;
                let window = WindowBuilder::new().with_title(&title).with_visible(test.is_none()).build(target).expect("lazuli-webview: a window");
                let ipc = proxy.clone();
                let html = format!("<!doctype html><html><head><meta charset=utf-8><meta name=viewport content=\"width=device-width, initial-scale=1\"><style>{css}</style></head><body><div id=app></div><script>{PAGE_JS}</script></body></html>");
                // The page comes from the app's own protocol (`lazuli://localhost/`; on Android and Windows wry serves
                // it as `http://lazuli.localhost/`), so its events' requests go to the page's own origin: `/__ev`, the
                // event in the `x-lz` header, answered by the event loop once the handler has run (page.js `ask`).
                // (wry calls this on the main thread on Apple's systems, on a thread of the WebView's on Android: it
                // hands the request to the loop either way)
                let html: std::sync::Arc<Vec<u8>> = std::sync::Arc::new(html.into_bytes());
                let to_loop = std::sync::Mutex::new(proxy.clone());
                let webview = wry::WebViewBuilder::new()
                    .with_asynchronous_custom_protocol("lazuli".into(), move |_, req, responder| {
                        let respond = |status: u16, kind: &str, body: Vec<u8>| wry::http::Response::builder().status(status).header("Content-Type", kind).body(body).expect("a response");
                        match req.uri().path() {
                            "/" => responder.respond(respond(200, "text/html", (*html).clone())),
                            "/__ev" => {
                                let event = req.headers().get("x-lz").and_then(|v| v.to_str().ok()).map(percent_decode).unwrap_or_default();
                                if let Err(e) = to_loop.lock().expect("the loop's proxy").send_event(Msg::Event(event, responder)) {
                                    // (the loop is gone: the page is told nothing happened)
                                    if let tao::event_loop::EventLoopClosed(Msg::Event(_, r)) = e { r.respond(respond(200, "application/json", br#"{"ops":[]}"#.to_vec())) }
                                }
                            }
                            _ => responder.respond(respond(404, "text/plain", b"not part of the app".to_vec())),
                        }
                    })
                    .with_url("lazuli://localhost/")
                    .with_ipc_handler(move |req: wry::http::Request<String>| { let _ = ipc.send_event(Msg::Ipc(req.into_body())); })
                    .build(&window).expect("lazuli-webview: a webview");
                held = Some((window, webview));
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => { *flow = ControlFlow::Exit; return }
            Event::UserEvent(Msg::Ipc(body)) => {
                let Ok(msg) = serde_json::from_str::<J>(&body) else { return };
                match msg.get(0).and_then(J::as_str) {
                    Some("ready") => {
                        ready.set(true);
                        // (the URL the app was started with: Android's activity passes its intent's this way)
                        if let Ok(url) = std::env::var("LAZULI_OPENED_URL") { lazuli_universal::claims::app_opened(&url) }
                    }
                    // a deep link the page was handed, and the back button (Android's activity sends it only when back
                    // has somewhere to go: the page's `__lazuliCanGoBack`)
                    Some("opened") => if let Some(url) = msg.get(1).and_then(J::as_str) { lazuli_universal::claims::app_opened(url) },
                    Some("back") => { lazuli_universal::claims::app_back(); }
                    Some("dev") => deliver_root(&page, &msg),
                    Some("ack") => if let Some(s) = msg.get(1).and_then(J::as_u64) { page.acked(s) },
                    Some("rect") => {
                        let f = msg.get(1).and_then(J::as_u64).and_then(|n| page.measures.borrow_mut().remove(&n));
                        let r = msg.get(2).and_then(rect_of);
                        if let (Some(id), Some(r)) = (msg.get(3).and_then(J::as_u64), r) { page.boxes.borrow_mut().insert(id as u32, r); }
                        if let Some(f) = f { f(r) }
                    }
                    Some("done") => {
                        println!("lazuli-test: {}", msg.get(1).and_then(J::as_str).unwrap_or_default());
                        use std::io::Write;
                        let _ = std::io::stdout().flush();
                        // (on Android stdout reaches logcat through a thread: android::exit lets it catch up)
                        #[cfg(target_os = "android")]
                        crate::android::exit(0);
                        #[cfg(not(target_os = "android"))]
                        std::process::exit(0);
                    }
                    _ => {}
                }
            }
            // An event the page waits on: the handler runs, then what it set off (port's ready work: Lazuli's flushes),
            // and the answer carries whether it prevented or stopped the event, and every batch the page hasn't applied
            // (this one's changes, and any pushed batch still queued behind the event)
            Event::UserEvent(Msg::Event(body, responder)) => {
                let msg = serde_json::from_str::<J>(&body).unwrap_or(J::Null);
                if let Some(s) = msg.get(5).and_then(J::as_u64) { page.acked(s) }
                let (prevent, stop) = deliver(&page, &msg);
                let _ = port::run_ready();
                let _ = page.take_batch();
                let ops: Vec<J> = page.unacked.borrow().iter().map(|(s, o)| json!([s, o])).collect();
                let answer = json!({ "prevent": prevent, "stop": stop, "ops": ops }).to_string().into_bytes();
                responder.respond(wry::http::Response::builder().header("Content-Type", "application/json").body(answer).expect("a response"));
            }
            Event::UserEvent(Msg::Wake) => {}
            // a deep link (macOS and iOS: the system opened the app with it; Android: a new intent's, tao reports it)
            Event::Opened { urls } => for u in urls { lazuli_universal::claims::app_opened(u.as_str()) },
            _ => {}
        }
        // port's ready work (Lazuli's flushes), then what it changed to the page
        let next = port::run_ready();
        if let (true, Some((_, webview))) = (ready.get(), &held) {
            send(&page, webview);
            // whether back has somewhere to go in the app, for a page that must know ahead (Android's back)
            let can = lazuli_universal::claims::app_can_go_back();
            if can_go_back.replace(can) != can { let _ = webview.evaluate_script(&format!("window.__lazuliCanGoBack = {can};")); }
            if let (Some(t), false) = (&test, tested.get()) {
                tested.set(true);
                let _ = webview.evaluate_script(&format!("window.__lazuliTestDone = (t) => window.ipc.postMessage(JSON.stringify([\"done\", String(t)])); (async () => {{ {t} }})().catch((e) => __lazuliTestDone(\"error: \" + e));"));
            }
        }
        if *flow != ControlFlow::Exit {
            *flow = match next { Some(d) => ControlFlow::WaitUntil(std::time::Instant::now() + d), None => ControlFlow::Wait };
        }
    })
}
