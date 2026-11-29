//! What `view!` expands into (not called by hand). The macro writes one call per node; these traits decide, by the
//! type of each `{expr}`, how it is used: a plain value is set once, a [`Signal`] or a closure is re-read by a render
//! effect whenever what it reads changes, a node is inserted as it is.
use crate::signal::{Signal, SignalValue};
use lazuli_signals::signals::Accessor;
use lazuli_universal::Renderer;
use port::{Func, Value};
use std::cell::RefCell;
use std::rc::Rc;

type R<T> = Result<T, port::Thrown>;

port::thread_local! { static RENDERER: RefCell<Option<Renderer>> = const { RefCell::new(None) }; }
/// The renderer `view!` builds with: the one the app was mounted with
pub fn renderer() -> Renderer {
    RENDERER.with(|r| r.borrow().clone()).expect("lazuli: view! used outside a mounted app (lazuli::mount)")
}
/// Sets the renderer `view!` builds with. `lazuli::mount` does it; call it yourself only where Lazuli's views render
/// inside a host that mounts them itself (a JS edge whose components Solid's own tests render: signals-js)
pub fn set_renderer(r: &Renderer) { RENDERER.with(|c| *c.borrow_mut() = Some(r.clone())) }

// ---- hydration. The server (`render_to_string`) writes each template root's key (`data-hk`: its owner's next child
// id, `getNextChildId`) and marks each dynamic region (`<!--[-->..<!--]-->`); the client (`mount` over a server's
// page) takes those nodes instead of making new ones. Both run the same `view!` code in the same order, so the keys
// agree. A page that does not match (a key or a region missing) is an error: the client throws rather than guess.

/// How `view!` is building: for a host (the DOM, Blitz), for a server's HTML, or adopting a server's nodes
#[derive(Clone, Copy, PartialEq)]
#[allow(dead_code)]
pub(crate) enum Mode { Plain, Server, Hydrate }
port::thread_local! { static MODE: std::cell::Cell<Mode> = const { std::cell::Cell::new(Mode::Plain) }; }
#[allow(dead_code)]
pub(crate) fn set_mode(m: Mode) { MODE.with(|c| c.set(m)) }
fn mode() -> Mode { MODE.with(|c| c.get()) }
/// `isHydrating()`: whether `view!` is adopting a server's nodes now (solid-js's; the router's scroll restoration
/// leaves a server-rendered arrival to the browser)
#[allow(non_snake_case)]
pub fn isHydrating() -> bool { mode() == Mode::Hydrate }
/// `isServer`: whether this is a server's render (`render_to_string`): solid-js's (there a build constant)
#[allow(non_snake_case)]
pub fn isServer() -> bool { mode() == Mode::Server }
/// Whether `view!` is building a server's HTML (`render_to_string`)
pub(crate) fn rendering_for_server() -> bool { mode() == Mode::Server }

/// A page that does not match what the client renders
pub struct HydrationError(pub String);
impl std::fmt::Debug for HydrationError { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("lazuli: hydration mismatch: ")?; f.write_str(&self.0) } }
#[allow(dead_code)]
fn mismatch(m: String) -> port::Thrown { port::Thrown::new(HydrationError(m)) }
#[allow(dead_code)]
fn next_key() -> R<String> {
    let o = lazuli_signals::core::owner::getOwner().ok_or_else(|| mismatch("a view built outside the app's root".into()))?;
    lazuli_signals::core::owner::getNextChildId(&o)
}
/// (the server) A template root's key, as an attribute: where the web build clones a template, so the client finds
/// this node again
pub fn hydration_key(r: &Renderer, node: &Value) -> R<()> {
    if mode() == Mode::Server { r.setProp(node, "data-hk", text(next_key()?), &Value::undefined())?; }
    Ok(())
}

fn text(s: String) -> Value { Value::with_eq(s) }
fn thunk(f: impl Fn() -> R<Value> + 'static) -> Value { Value::new::<Accessor>(Func::from_rc(Rc::new(f))) }

/// Text a view shows. Numbers as JS shows them (`String(n)`: `1.5`, `3`, `1e+21`), so both targets show the same text
/// and the web needs no Rust float formatting; implement it for your own types.
pub trait ToText { fn to_text(&self) -> String; }
impl ToText for str { fn to_text(&self) -> String { self.to_string() } }
impl ToText for &str { fn to_text(&self) -> String { self.to_string() } }
impl ToText for String { fn to_text(&self) -> String { self.clone() } }
impl ToText for bool { fn to_text(&self) -> String { if *self { "true" } else { "false" }.into() } }
impl ToText for char { fn to_text(&self) -> String { self.to_string() } }
macro_rules! int_text { ($($t:ty)*) => { $( impl ToText for $t { fn to_text(&self) -> String { self.to_string() } } )* } }
int_text!(i8 i16 i32 i64 i128 isize u8 u16 u32 u64 u128 usize);
impl ToText for f64 { fn to_text(&self) -> String { port::number_to_string(*self) } }
impl ToText for f32 { fn to_text(&self) -> String { port::number_to_string(*self as f64) } }

/// A child of an element: `"text"`, a number, a node (`view!` result), a signal, a closure
pub trait Child { fn insert_into(self, r: &Renderer, parent: &Value) -> R<()>; }
impl Child for &str { fn insert_into(self, r: &Renderer, p: &Value) -> R<()> { r.insertNode(p, &r.createTextNode(self)?, &Value::undefined()) } }
impl Child for String { fn insert_into(self, r: &Renderer, p: &Value) -> R<()> { r.insertNode(p, &r.createTextNode(&self)?, &Value::undefined()) } }
macro_rules! number_children { ($($t:ty)*) => { $( impl Child for $t { fn insert_into(self, r: &Renderer, p: &Value) -> R<()> { r.insertNode(p, &r.createTextNode(&self.to_text())?, &Value::undefined()) } } )* } }
number_children!(i8 i16 i32 i64 u8 u16 u32 u64 usize isize f32 f64 bool);
/// a nested `view!` (an error in building it is this view's error)
impl Child for R<Value> {
    fn insert_into(self, r: &Renderer, p: &Value) -> R<()> {
        let v = self?;
        // a component's result may be reactive (an accessor: `<Show>`, `<For>`) or several nodes (a fragment): the
        // renderer's insert keeps those up to date; a single node is inserted as it is
        if v.is::<Accessor>() || v.is::<port::Array<Value>>() { r.insert(p, v, Value::null(), Value::undefined(), None) } else { r.insertNode(p, &v, &Value::undefined()) }
    }
}
/// a component's children (built where they are placed)
impl Child for crate::flow::Children { fn insert_into(self, r: &Renderer, p: &Value) -> R<()> { (self)().insert_into(r, p) } }
impl Child for Option<crate::flow::Children> { fn insert_into(self, r: &Renderer, p: &Value) -> R<()> { match self { Some(c) => c.insert_into(r, p), None => Ok(()) } } }
/// a node
impl Child for Value { fn insert_into(self, r: &Renderer, p: &Value) -> R<()> { r.insertNode(p, &self, &Value::undefined()) } }
/// a signal: its text, kept up to date
impl<T: SignalValue + ToText> Child for Signal<T> {
    fn insert_into(self, r: &Renderer, p: &Value) -> R<()> { r.insert(p, thunk(move || Ok(text(self.get().to_text()))), Value::null(), Value::undefined(), None) }
}
/// a closure: re-run whenever what it reads changes; its result's text is shown
impl<F: Fn() -> T + 'static, T: ToText> Child for F {
    fn insert_into(self, r: &Renderer, p: &Value) -> R<()> { r.insert(p, thunk(move || Ok(text(self().to_text()))), Value::null(), Value::undefined(), None) }
}
pub fn child(r: &Renderer, parent: &Value, c: impl Child) -> R<()> { c.insert_into(r, parent) }

/// An attribute's value: text or a number (set once), a signal or a closure (kept up to date)
pub trait Attr { fn set_on(self, r: &Renderer, node: &Value, name: &'static str) -> R<()>; }
impl Attr for &str { fn set_on(self, r: &Renderer, n: &Value, name: &'static str) -> R<()> { r.setProp(n, name, text(self.into()), &Value::undefined()).map(|_| ()) } }
impl Attr for String { fn set_on(self, r: &Renderer, n: &Value, name: &'static str) -> R<()> { r.setProp(n, name, text(self), &Value::undefined()).map(|_| ()) } }
impl Attr for bool { fn set_on(self, r: &Renderer, n: &Value, name: &'static str) -> R<()> { r.setProp(n, name, Value::with_eq(self), &Value::undefined()).map(|_| ()) } }
/// `None`: no attribute
impl<T: AttrValue> Attr for Option<T> { fn set_on(self, r: &Renderer, n: &Value, name: &'static str) -> R<()> { match self { Some(v) => r.setProp(n, name, v.to_attr(), &Value::undefined()).map(|_| ()), None => Ok(()) } } }
/// An attribute's value as the host takes it: a boolean adds or removes the attribute (`checked`, `disabled`), text
/// and numbers are its text
pub trait AttrValue { fn to_attr(&self) -> Value; }
impl AttrValue for bool { fn to_attr(&self) -> Value { Value::with_eq(*self) } }
impl AttrValue for &str { fn to_attr(&self) -> Value { text(self.to_string()) } }
impl AttrValue for String { fn to_attr(&self) -> Value { text(self.clone()) } }
macro_rules! number_attrs { ($($t:ty)*) => { $( impl AttrValue for $t { fn to_attr(&self) -> Value { text(self.to_text()) } } )* } }
number_attrs!(i8 i16 i32 i64 isize u8 u16 u32 u64 usize f32 f64);
/// `None` removes the attribute
impl<T: AttrValue> AttrValue for Option<T> { fn to_attr(&self) -> Value { match self { Some(v) => v.to_attr(), None => Value::null() } } }

fn reactive(r: &Renderer, n: &Value, name: &'static str, read: impl Fn() -> Value + 'static) -> R<()> {
    let (r2, node) = (r.clone(), n.clone());
    let prev = Rc::new(RefCell::new(Value::undefined()));
    r.effect(
        Func::from_rc(Rc::new(move |_: Option<Value>| Ok(read()))),
        Func::from_rc(Rc::new(move |v: Value, _: Value| { let p = prev.replace(v.clone()); r2.setProp(&node, name, v, &p)?; Ok(None) })),
        None,
    )
}
impl<T: SignalValue + AttrValue> Attr for Signal<T> { fn set_on(self, r: &Renderer, n: &Value, name: &'static str) -> R<()> { reactive(r, n, name, move || self.get().to_attr()) } }
impl<F: Fn() -> T + 'static, T: AttrValue> Attr for F { fn set_on(self, r: &Renderer, n: &Value, name: &'static str) -> R<()> { reactive(r, n, name, move || self().to_attr()) } }
pub fn attr(r: &Renderer, node: &Value, name: &'static str, v: impl Attr) -> R<()> { v.set_on(r, node, name) }

/// What an event handler gets: the same questions on both targets (a JS Event on the web; natively the object the
/// Blitz host builds, with `type`, `target`, `currentTarget`, and `value`/`key` where they apply)
#[derive(Clone)]
pub struct Event(pub Value);
impl Event {
    fn get(o: &Value, k: &str) -> Value { port::Object::from_value(o).and_then(|o| o.get(&port::PropertyKey::str(k)).ok()).unwrap_or_default() }
    /// `event.type`: `"click"`, `"input"`, ...
    pub fn kind(&self) -> String { Self::get(&self.0, "type").as_string().unwrap_or_default() }
    /// The field's current text: `event.target.value` (an `<input>`, a `<textarea>`)
    pub fn value(&self) -> String {
        let v = Self::get(&self.0, "value");
        if let Some(s) = v.as_string() { return s }
        Self::get(&Self::get(&self.0, "target"), "value").as_string().unwrap_or_default()
    }
    /// `event.key`: `"a"`, `"Enter"`, `"ArrowLeft"`, ...
    pub fn key(&self) -> String { Self::get(&self.0, "key").as_string().unwrap_or_default() }
    /// `event.preventDefault()`: the host's default action does not happen (a link's navigation, a form's submit).
    /// Natively the Blitz host runs no default action for these, so there is nothing to prevent.
    pub fn prevent_default(&self) {
        if let Some(o) = port::Object::from_value(&self.0) {
            if let Ok(f) = o.get(&port::PropertyKey::str("preventDefault")) {
                if f.is_function() { let _ = f.call(&self.0, &[]); }
            }
        }
    }
    /// the event as the host gave it
    pub fn raw(&self) -> &Value { &self.0 }
}

/// An event prop's handler (`on:click={move |e| ..}`), called with the [`Event`]
pub fn handler(r: &Renderer, node: &Value, name: &'static str, f: impl Fn(Event) + 'static) -> R<()> {
    r.setProp(node, name, handler_value(f), &Value::undefined()).map(|_| ())
}
fn handler_value(f: impl Fn(Event) + 'static) -> Value {
    Value::function(Func::from_rc(Rc::new(move |_this: &Value, args: &[Value]| { f(Event(args.first().cloned().unwrap_or_default())); Ok(Value::undefined()) })))
}

// ---- spreads. An element with a spread (`<div class="a" {..rest} id={x}>`) is one `spread(el, [sources])`, as Solid's
// compiler makes it (`spread(el, mergeProps({class: "a"}, rest, {get id() {..}}))`): its attributes and spreads in
// the order written, a later source winning per key, a dynamic attribute a function source the spread's effect calls
// (so it stays up to date), and the element's markup children, when it has any, instead of a spread's `children`.

/// `{name: value}`
fn one(name: &str, v: Value) -> Value {
    let o = port::Object::new();
    let _ = o.set(&port::PropertyKey::str(name), v);
    o.to_value()
}
/// A function source: the spread's effect calls it, so what it reads keeps the spread up to date
fn source_fn(f: impl Fn() -> Value + 'static) -> Value { Value::new::<Accessor>(Func::from_rc(Rc::new(move || Ok(f())))) }
/// An attribute of an element with a spread, as one of its sources
pub trait SpreadAttr { fn source(self, name: &'static str) -> Value; }
impl SpreadAttr for &str { fn source(self, name: &'static str) -> Value { one(name, text(self.into())) } }
impl SpreadAttr for String { fn source(self, name: &'static str) -> Value { one(name, text(self)) } }
impl SpreadAttr for bool { fn source(self, name: &'static str) -> Value { one(name, Value::with_eq(self)) } }
/// `None`: no attribute (an empty source: an earlier source's value for it stays)
impl<T: AttrValue> SpreadAttr for Option<T> { fn source(self, name: &'static str) -> Value { match self { Some(v) => one(name, v.to_attr()), None => Value::null() } } }
impl<T: SignalValue + AttrValue> SpreadAttr for Signal<T> { fn source(self, name: &'static str) -> Value { source_fn(move || one(name, self.get().to_attr())) } }
impl<F: Fn() -> T + 'static, T: AttrValue> SpreadAttr for F { fn source(self, name: &'static str) -> Value { source_fn(move || one(name, self().to_attr())) } }
pub fn spread_attr(name: &'static str, v: impl SpreadAttr) -> Value { v.source(name) }
/// An event handler of an element with a spread, as one of its sources
pub fn spread_handler(name: &'static str, f: impl Fn(Event) + 'static) -> Value { one(name, handler_value(f)) }
/// What `{..rest}` spreads: a props object (a plain object, a `merge`/`omit` view, a store), or a function returning
/// one (called by the spread's effect)
pub trait Rest { fn rest_source(self) -> Value; }
impl Rest for Value { fn rest_source(self) -> Value { self } }
impl Rest for &Value { fn rest_source(self) -> Value { self.clone() } }
impl Rest for port::Object { fn rest_source(self) -> Value { self.to_value() } }
impl Rest for &port::Object { fn rest_source(self) -> Value { self.to_value() } }
pub fn spread_rest(v: impl Rest) -> Value { v.rest_source() }
/// `<Dynamic component="hr" ..>`'s element (`@solidjs/web`'s `staticElement(tag, props)`): made, keyed like a template
/// root (a server writes its key; hydrating takes the server's node, as `getNextElement` does), with its props spread on
/// it, children too
pub(crate) fn dynamic_element(tag: &str, props: Value) -> R<Value> {
    let r = renderer();
    #[cfg(all(limonite, feature = "hydrate"))]
    if mode() == Mode::Hydrate {
        let key = next_key()?;
        let el = lazuli_web::claim(&key).ok_or_else(|| mismatch(["the server rendered no <", tag, "> with key \"", &key, "\""].concat()))?;
        r.spread(&el, props, false, None)?;
        return Ok(el);
    }
    let el = r.createElement(tag, None)?;
    hydration_key(&r, &el)?;
    r.spread(&el, props, false, None)?;
    Ok(el)
}
/// The element's spread (`skip_children`: it has markup children of its own)
pub fn spread(r: &Renderer, node: &Value, sources: Vec<Value>, skip_children: bool) -> R<()> {
    let a: port::Array<Value> = port::Array::new();
    for s in sources { a.push(s) }
    r.spread(node, Value::new(a), skip_children, None).map(|_| ())
}

// ---- the web's template cloning (`view!` on the web): parse once per call site, clone per render, walk to the
// dynamic parts. Natively `view!` uses the renderer calls above.

/// A clone of the call site's template, parsing `html` the first time
/// (hydrating: the server's node for this template instead)
#[cfg(limonite)]
pub fn template(cell: &'static port::LocalKey<std::cell::OnceCell<Value>>, html: &'static str) -> R<Value> {
    cell.with(|c| {
        let t = c.get_or_init(|| lazuli_web::template(html));
        #[cfg(not(feature = "hydrate"))]
        return Ok(lazuli_web::clone_node(t));
        #[cfg(feature = "hydrate")]
        {
        if mode() != Mode::Hydrate { return Ok(lazuli_web::clone_node(t)) }
        let key = next_key()?;
        let tag = lazuli_web::tag_of(t);
        let el = lazuli_web::claim(&key).ok_or_else(|| mismatch(["the server rendered no <", &tag, "> with key \"", &key, "\""].concat()))?;
        let got = lazuli_web::tag_of(&el);
        if got != tag { return Err(mismatch(["key \"", &key, "\" is a <", &got, "> on the page, a <", &tag, "> here"].concat())) }
        Ok(el)
        }
    })
}
/// (hydrating, a server region counts as the one node closing it: where the template has its marker)
#[cfg(limonite)]
pub fn first_child(node: &Value) -> Value { if cfg!(feature = "hydrate") && mode() == Mode::Hydrate { lazuli_web::first_child_hydrating(node) } else { lazuli_web::first_child_of(node) } }
#[cfg(limonite)]
pub fn next_sibling(node: &Value) -> Value { if cfg!(feature = "hydrate") && mode() == Mode::Hydrate { lazuli_web::next_sibling_hydrating(node) } else { lazuli_web::next_sibling_of(node) } }
/// A dynamic child placed before `marker` (`null`: last), kept up to date when it is reactive. The server marks where
/// it starts and ends; hydrating, the nodes between are what it adopts.
pub fn insert_at(r: &Renderer, parent: &Value, v: impl crate::flow::IntoView, marker: Value) -> R<()> {
    let v = v.into_view()?;
    match mode() {
        #[cfg(all(not(limonite), feature = "ssr"))]
        Mode::Server => {
            let (open, close) = (lazuli_ssr::comment("["), lazuli_ssr::comment("]"));
            let at = if marker.is_null() { Value::undefined() } else { marker };
            r.insertNode(parent, &open, &at)?;
            r.insertNode(parent, &close, &at)?;
            r.insert(parent, v, close, Value::undefined(), None)
        }
        #[cfg(all(limonite, feature = "hydrate"))]
        Mode::Hydrate => {
            let (close, nodes) = lazuli_web::region(parent, &marker).map_err(mismatch)?;
            r.insert(parent, v, close, Value::new(nodes), None)
        }
        _ => r.insert(parent, v, marker, Value::undefined(), None),
    }
}

/// An element, as a `ref` gets it (`ref={|el: Element| el.focus()}`)
#[derive(Clone)]
pub struct Element(pub Value);
impl Element {
    /// `element.focus()`: on the web the DOM's; natively the Blitz document's focus (a text field then takes typing)
    pub fn focus(&self) {
        #[cfg(limonite)]
        lazuli_web::focus(&self.0);
        #[cfg(all(not(limonite), feature = "blitz", not(lazuli_renderer = "webview")))]
        lazuli_blitz::render::focus(&self.0);
        #[cfg(all(not(limonite), lazuli_renderer = "webview"))]
        lazuli_webview::focus(&self.0);
    }
    /// the node as the renderer holds it
    pub fn node(&self) -> &Value { &self.0 }
}
/// `ref={f}`: `f` gets the element once it is in the document (a microtask after the render that made it, so
/// `focus()` works)
pub fn node_ref(_r: &Renderer, node: &Value, f: impl FnOnce(Element) + 'static) -> R<()> {
    let el = Element(node.clone());
    port::queue_microtask(move || f(el));
    Ok(())
}

/// An element's tag, lower-case (`el.tagName.toLowerCase()`; `""`: not an element of a renderer here): the DOM's on
/// the web, natively the renderer's element host's
pub fn tag_name(node: &Value) -> String {
    #[cfg(limonite)]
    return lazuli_web::tag_of(node).to_ascii_lowercase();
    #[cfg(not(limonite))]
    lazuli_universal::claims::root_events().map(|r| r.host().tag(node).to_ascii_lowercase()).unwrap_or_default()
}
/// An element's attribute (`el.getAttribute(name)`; `None`: it has none, or isn't an element of a renderer here)
pub fn get_attribute(node: &Value, name: &str) -> Option<String> {
    #[cfg(limonite)]
    return lazuli_web::dom_host().get_attribute(node, name);
    #[cfg(not(limonite))]
    lazuli_universal::claims::root_events().and_then(|r| r.host().get_attribute(node, name))
}
