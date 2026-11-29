//! The universal renderer's `RendererOptions` over a [`Host`]: Lazuli components render into the Blitz document.
//!
//! * A node crosses as a `Value` holding a [`BNode`], a handle keyed by Blitz's node id (two handles for one node are
//!   the same node, as in JS).
//! * Lifetime, as in the DOM: a node lives while it is in the tree or a handle names it. When the last handle goes, a
//!   job is queued (queued, not run: no `Drop` calls code, port/PORT.md); if the node is still detached then, it and
//!   its subtree are dropped from the document with their listeners.
//! * `setProperty`: `on*` props (`onClick`, `on:click`) are listeners (one per event name, replaced on change);
//!   `class`/`className` the class attribute; `style` a string attribute or an object of properties; `textContent`
//!   the node's text; anything else an attribute (`null`/`undefined`/`false` remove it, `true` is empty).
use crate::{Event, Host, HostInner};
use blitz_dom::{LocalName, NodeId, QualName};
use lazuli_universal::{createRenderer, Renderer, RendererOptions};
use port::{Func, Key, KeyId, Object, PropertyKey, Thrown, Trace, Value};
use std::rc::{Rc, Weak};

type R<T> = Result<T, Thrown>;

struct Handle { id: NodeId, host: Weak<HostInner> }
impl Drop for Handle {
    fn drop(&mut self) {
        let Some(inner) = self.host.upgrade() else { return };
        let gone = {
            let mut hs = inner.handles.borrow_mut();
            let n = hs.get_mut(&self.id).expect("a handle is counted");
            *n -= 1;
            if *n == 0 { hs.remove(&self.id); true } else { false }
        };
        if gone {
            let (id, host) = (self.id, Host(inner));
            port::queue_microtask(move || collect_if_detached(&host, id));
        }
    }
}
/// A Blitz node as the renderer holds it
#[derive(Clone)]
pub struct BNode(Rc<Handle>);
impl BNode {
    fn new(host: &Host, id: NodeId) -> BNode {
        *host.0.handles.borrow_mut().entry(id).or_insert(0) += 1;
        BNode(Rc::new(Handle { id, host: Rc::downgrade(&host.0) }))
    }
    pub fn id(&self) -> NodeId { self.0.id }
}
impl PartialEq for BNode { fn eq(&self, o: &BNode) -> bool { self.0.id == o.0.id } }
impl Trace for BNode { fn is_type_tracked() -> bool { false } }
impl Key for BNode { fn key(&self) -> KeyId { KeyId::Host(self.0.id.as_u64()) } }

/// A node, as the renderer's `Value`
pub fn node_value(host: &Host, id: NodeId) -> Value { Value::keyed(BNode::new(host, id)) }
/// The node a renderer `Value` names (`None`: `null`/`undefined`)
pub fn node_id(v: &Value) -> Option<NodeId> { v.is::<BNode>().then(|| v.get::<BNode>().id()) }
fn id_of(v: &Value, what: &str) -> R<NodeId> {
    node_id(v).ok_or_else(|| Thrown::new(port::TypeError(format!("lazuli-blitz {what}: not a node"))))
}
fn opt(host: &Host, id: Option<NodeId>) -> Value { id.map(|i| node_value(host, i)).unwrap_or_else(Value::null) }

/// No handle names it and no parent holds it: drop it and its subtree, with their listeners
fn collect_if_detached(host: &Host, id: NodeId) {
    if host.0.handles.borrow().contains_key(&id) || id == host.root() { return }
    let subtree = {
        let doc = host.read();
        let Some(n) = doc.get_node(id) else { return };
        if n.parent.is_some() { return }
        let mut all = vec![id];
        let mut i = 0;
        while i < all.len() { if let Some(n) = doc.get_node(all[i]) { all.extend(n.children.iter().copied()) } i += 1 }
        all
    };
    for n in &subtree { host.forget(*n) }
    host.document().mutate().remove_and_drop_node(id);
}

/// What a JS-style value is as attribute text: `None` removes the attribute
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
/// an element's name: in the HTML namespace
fn qual(tag: &str) -> QualName { QualName::new(None, blitz_dom::ns!(html), LocalName::from(tag)) }
/// an attribute's name: in no namespace, as an HTML document's attributes are (in the HTML namespace, selectors such
/// as `.class` and `[type]` would not see it)
fn attr_name(name: &str) -> QualName { QualName::new(None, blitz_dom::ns!(), LocalName::from(name)) }

// ---- claims and the document's events (lazuli_universal::claims): what the router's links need

/// What the document answers about its elements (claim handlers: the router's link state)
struct Elements(Host);
impl lazuli_universal::claims::ElementHost for Elements {
    fn tag(&self, node: &Value) -> String {
        node_id(node).and_then(|id| self.0.read().get_node(id).and_then(|n| n.element_data().map(|e| e.name.local.to_string()))).unwrap_or_default()
    }
    fn get_attribute(&self, node: &Value, name: &str) -> Option<String> {
        let id = node_id(node)?;
        let doc = self.0.read();
        doc.get_node(id)?.element_data()?.attr(LocalName::from(name)).map(str::to_string)
    }
    fn set_attribute(&self, node: &Value, name: &str, value: &str) {
        if let Some(id) = node_id(node) { self.0.document().mutate().set_attribute(id, attr_name(name), value) }
    }
    fn remove_attribute(&self, node: &Value, name: &str) {
        if let Some(id) = node_id(node) { self.0.document().mutate().clear_attribute(id, attr_name(name)) }
    }
    fn is_connected(&self, node: &Value) -> bool {
        let Some(mut id) = node_id(node) else { return false };
        let doc = self.0.read();
        let root = doc.root_node().id;
        loop {
            if id == root { return true }
            match doc.get_node(id).and_then(|n| n.parent) { Some(p) => id = p, None => return false }
        }
    }
    /// A native app's document has no address of its own: its links resolve against `http://localhost/` (an http
    /// origin, so the router manages the app's own paths; another origin is an external link)
    fn base_uri(&self) -> String { "http://localhost/".into() }
    fn origin(&self) -> String { "http://localhost".into() }
}

/// An event as the document's listeners see it
/// A document event as the router hears it: Blitz's (a click, a key), or a form's submit, which the host makes from
/// Blitz's submission (`submit`: the submitter, and the fields Blitz read from the form)
pub(crate) struct RootEv {
    pub(crate) host: Host,
    pub(crate) chain: Vec<NodeId>,
    pub(crate) dom: Option<blitz_traits::events::DomEvent>,
    pub(crate) prevented: Rc<std::cell::Cell<bool>>,
    pub(crate) submit: Option<crate::Submit>,
}
impl RootEv {
    fn pointer(&self) -> Option<&blitz_traits::events::BlitzPointerEvent> {
        use blitz_traits::events::DomEventData as D;
        match &self.dom.as_ref()?.data {
            D::Click(p) | D::DoubleClick(p) | D::ContextMenu(p) | D::PointerDown(p) | D::PointerUp(p) | D::PointerMove(p)
            | D::MouseDown(p) | D::MouseUp(p) | D::MouseMove(p) | D::TouchStart(p) => Some(p),
            _ => None,
        }
    }
}
impl lazuli_universal::claims::RootEvent for RootEv {
    fn default_prevented(&self) -> bool { self.prevented.get() }
    fn button(&self) -> i32 { self.pointer().map(|p| p.button as i32).unwrap_or(0) }
    fn modified(&self) -> bool {
        use keyboard_types::Modifiers as M;
        self.pointer().is_some_and(|p| p.mods.intersects(M::META | M::ALT | M::CONTROL | M::SHIFT))
    }
    fn path(&self) -> Vec<Value> { self.chain.iter().map(|id| node_value(&self.host, *id)).collect() }
    fn prevent_default(&self) { self.prevented.set(true) }
    fn submitter(&self) -> Option<Value> { self.submit.as_ref()?.submitter.map(|id| node_value(&self.host, id)) }
    fn form_data(&self) -> R<port::FormData> {
        let Some(s) = &self.submit else { return Err(port::Thrown::new(port::TypeError("lazuli-blitz: this event isn't a form's submit".into()))) };
        if s.files { return Err(port::Thrown::new(port::TypeError("lazuli-blitz: this form has a file field, and a form's files don't reach the app yet".into()))) }
        let d = port::FormData::new();
        for (k, v) in &s.fields { d.append(k, v) }
        Ok(d)
    }
}

/// The document's events, for the router: listeners after bubbling, the document's element answers. Blitz has no
/// viewport observer, idle callback or page load to report here yet (the trait's defaults: `viewportPreload` says
/// so; the document counts as loaded; idle work runs on a timer).
struct Events(Host);
impl lazuli_universal::claims::RootEvents for Events {
    fn listen(&self, kind: &str, handler: lazuli_universal::claims::RootListener) -> Func<dyn Fn() -> R<()>> {
        let inner = &self.0.0;
        let id = inner.next_root.get() + 1;
        inner.next_root.set(id);
        inner.root_listeners.borrow_mut().push((id, kind.to_string(), handler));
        let host = Rc::downgrade(inner);
        Func::from_rc(Rc::new(move || { if let Some(h) = host.upgrade() { h.root_listeners.borrow_mut().retain(|(i, _, _)| *i != id) } Ok(()) }))
    }
    fn host(&self) -> Rc<dyn lazuli_universal::claims::ElementHost> { Rc::new(Elements(self.0.clone())) }
}

/// The universal renderer over `host`'s document
pub fn renderer(host: &Host) -> Renderer {
    // (the document's events and element answers, for the router's links)
    lazuli_universal::claims::set_root_events(Rc::new(Events(host.clone())));
    let h = host.clone();
    let set_property = {
        let h = host.clone();
        move |node: &Value, name: &str, value: &Value, prev: &Value| -> R<()> {
            let id = id_of(node, "setProperty")?;
            if let Some(ev) = event_name(name) {
                h.remove_listeners(id, &ev);
                if value.is_function() {
                    let (f, h2) = (value.clone(), h.clone());
                    h.add_listener(id, &ev, Rc::new(move |e: &Event| {
                        let o = Object::new();
                        let _ = o.set(&PropertyKey::str("type"), Value::with_eq(e.name.to_string()));
                        let _ = o.set(&PropertyKey::str("target"), node_value(&h2, e.target));
                        let _ = o.set(&PropertyKey::str("currentTarget"), node_value(&h2, e.current));
                        // what the DOM's event and its target would answer: the field's text, the key pressed
                        match &e.dom.data {
                            blitz_traits::events::DomEventData::Input(i) => { let _ = o.set(&PropertyKey::str("value"), Value::with_eq(i.value.clone())); }
                            blitz_traits::events::DomEventData::KeyDown(k) | blitz_traits::events::DomEventData::KeyUp(k) | blitz_traits::events::DomEventData::KeyPress(k) => {
                                let _ = o.set(&PropertyKey::str("key"), Value::with_eq(k.key.to_string()));
                            }
                            _ => {}
                        }
                        if let Err(err) = f.call(&Value::undefined(), &[o.to_value()]) { port::console::error("lazuli-blitz: an event handler threw:", &[Value::new(err)]) }
                    }));
                }
                return Ok(());
            }
            let mut doc = h.document();
            let mut m = doc.mutate();
            match name {
                "textContent" => m.set_node_text(id, &attr_text(value).unwrap_or_default()),
                "style" if Object::from_value(value).is_some() => {
                    let o = Object::from_value(value).unwrap();
                    if let Some(p) = Object::from_value(prev) {
                        for k in p.keys()? { if !o.has(&k)? { m.remove_style_property(id, &k.as_str().unwrap_or_default()) } }
                    }
                    for k in o.keys()? {
                        let key = k.as_str().unwrap_or_default();
                        match attr_text(&o.get(&k)?) { Some(t) => m.set_style_property(id, &key, &t), None => m.remove_style_property(id, &key) }
                    }
                }
                _ => {
                    let attr = if name == "className" { "class" } else { name };
                    match attr_text(value) { Some(t) => m.set_attribute(id, attr_name(attr), &t), None => m.clear_attribute(id, attr_name(attr)) }
                }
            }
            Ok(())
        }
    };
    let set_property: Func<dyn Fn(&Value, &str, &Value, &Value) -> R<()>> = Func::from_rc(Rc::new(set_property));
    let sp = set_property.clone();
    let elements: Rc<dyn lazuli_universal::claims::ElementHost> = Rc::new(Elements(host.clone()));
    createRenderer(lazuli_universal::claims::withClaims(RendererOptions {
        createElement: Func::from_rc({ let h = h.clone(); Rc::new(move |tag: &str, static_props: Option<&Object>| {
            let id = h.document().mutate().create_element(qual(tag), vec![]);
            let v = node_value(&h, id);
            if let Some(p) = static_props { for k in p.keys()? { sp(&v, &k.as_str().unwrap_or_default(), &p.get(&k)?, &Value::undefined())? } }
            Ok(v)
        }) }),
        createTextNode: Func::from_rc({ let h = h.clone(); Rc::new(move |text: &str| { let id = h.document().mutate().create_text_node(text); Ok(node_value(&h, id)) }) }),
        createSentinel: None,
        replaceText: Func::from_rc({ let h = h.clone(); Rc::new(move |node: &Value, text: &str| { h.document().mutate().set_node_text(id_of(node, "replaceText")?, text); Ok(()) }) }),
        isTextNode: Func::from_rc({ let h = h.clone(); Rc::new(move |node: &Value| Ok(node_id(node).is_some_and(|id| h.read().get_node(id).is_some_and(|n| n.is_text_node())))) }),
        setProperty: set_property,
        insertNode: Func::from_rc({ let h = h.clone(); Rc::new(move |parent: &Value, node: &Value, anchor: &Value| {
            let (p, n) = (id_of(parent, "insertNode")?, id_of(node, "insertNode")?);
            let mut doc = h.document();
            let mut m = doc.mutate();
            // the DOM's insertBefore moves a node: detach it from where it is first
            if m.parent_id(n).is_some() { m.remove_node(n) }
            match node_id(anchor) { Some(a) => m.insert_nodes_before(a, &[n]), None => m.append_children(p, &[n]) }
            Ok(())
        }) }),
        removeNode: Func::from_rc({ let h = h.clone(); Rc::new(move |_parent: &Value, node: &Value| { h.document().mutate().remove_node(id_of(node, "removeNode")?); Ok(()) }) }),
        cleanupNodes: None,
        getParentNode: Func::from_rc({ let h = h.clone(); Rc::new(move |node: &Value| { let p = node_id(node).and_then(|id| h.read().get_node(id).and_then(|n| n.parent)); Ok(opt(&h, p)) }) }),
        getFirstChild: Func::from_rc({ let h = h.clone(); Rc::new(move |node: &Value| { let c = node_id(node).and_then(|id| h.read().get_node(id).and_then(|n| n.children.first().copied())); Ok(opt(&h, c)) }) }),
        getNextSibling: Func::from_rc({ let h = h.clone(); Rc::new(move |node: &Value| {
            let next = node_id(node).and_then(|id| {
                let doc = h.read();
                let p = doc.get_node(id)?.parent?;
                let kids = &doc.get_node(p)?.children;
                let i = kids.iter().position(|c| *c == id)?;
                kids.get(i + 1).copied()
            });
            Ok(opt(&h, next))
        }) }),
    }, elements))
}

/// `render(code, host.root())`: mounts what `code` returns under the document's root; returns the dispose (natively
/// a root must be disposed: lazuli/README.md)
pub fn mount(host: &Host, code: impl Fn() -> R<Value> + 'static) -> R<lazuli_signals::core::types::Disposable> {
    let r = renderer(host);
    let root = node_value(host, host.root());
    let dispose = r.render(&Func::from_rc(Rc::new(code)), &root)?;
    Ok(dispose)
}

/// `element.focus()`: the node becomes the document's focused node (text fields take typing)
/// `el.style.setProperty(name, value)` (`None`: `removeProperty`) for a node of this renderer
pub fn set_style(node: &Value, name: &str, value: Option<&str>) {
    if !node.is::<BNode>() { return }
    let b = node.get::<BNode>();
    let Some(inner) = b.0.host.upgrade() else { return };
    let mut doc = inner.doc.borrow_mut();
    let mut m = doc.mutate();
    match value { Some(v) => m.set_style_property(b.id(), name, v), None => m.remove_style_property(b.id(), name) }
}
/// `el.getBoundingClientRect()` as `[x, y, width, height]`: the layout resolved first, as a browser does when asked
pub fn bounding_rect(node: &Value) -> Option<[f64; 4]> {
    if !node.is::<BNode>() { return None }
    let b = node.get::<BNode>();
    let inner = b.0.host.upgrade()?;
    let mut doc = inner.doc.borrow_mut();
    doc.resolve(0.0);
    let r = doc.get_client_bounding_rect(b.id())?;
    Some([r.x, r.y, r.width, r.height])
}
/// The layout brought up to date, for every host of this thread's nodes (`document.body.offsetHeight`): a node's
/// host resolves when its box is read (`bounding_rect`), so this has nothing more to do
pub fn force_layout() {}
pub fn focus(node: &Value) {
    if !node.is::<BNode>() { return }
    let b = node.get::<BNode>();
    if let Some(inner) = b.0.host.upgrade() { inner.doc.borrow_mut().set_focus_to(b.id()); }
}
