//! Lazuli on the server: the universal renderer's `RendererOptions` over a small in-memory tree, serialized to HTML.
//! The same `view!` code that runs in the browser and in Blitz renders here (natively it is renderer calls).
//!
//! * Attributes follow the browser and Blitz backends' rules: `class`/`className` the class attribute, `style` a
//!   string or an object of properties, `textContent` the text, a boolean adds or removes the attribute (`checked`),
//!   `null`/`undefined` removes it. Event handlers (`on*`) are not written: there is nothing to run on the server.
//! * HTML: text and attribute values escaped, void elements (`<input>`, `<br>`, ..) without a closing tag, the text
//!   of `<style>` and `<script>` as it is.
//! * Hydration (lazuli's facade, `render_to_string`): a comment node (`#comment`, [`comment`]) marks where each
//!   dynamic region starts and ends (`<!--[-->`, `<!--]-->`); inside a region, two text nodes in a row are kept apart
//!   by `<!--!-->` (the browser's parser would join them, and the client adopts them one by one).
//! * Not yet: streaming, waiting for async data.
#![cfg(not(limonite))]
use lazuli_universal::{createRenderer, Renderer, RendererOptions};
use port::{Array, Func, Map, Obj, Object, Slot, Thrown, TypeError, Value};
use std::rc::Rc;

type R<T> = Result<T, Thrown>;

/// A node of the tree: an element (`tag`), text (`tag` is `#text`) or a comment (`#comment`)
pub struct SNode { tag: String, text: Slot<String>, attrs: Map<String, String>, parent: Slot<Option<Node>>, children: Array<Node> }
impl port::WeakKeyed for SNode {}
impl gcmodule::Trace for SNode {
    fn trace(&self, t: &mut gcmodule::Tracer) { self.parent.trace(t); self.children.trace(t) }
    fn is_type_tracked() -> bool { true }
}
type Node = Obj<SNode>;

fn make(tag: &str, text: &str) -> Value {
    Value::keyed(Obj::new(SNode { tag: tag.into(), text: Slot::new(text.into()), attrs: Map::new(), parent: Slot::new(None), children: Array::new() }))
}
/// A comment node (`<!--data-->`): hydration's region markers
pub fn comment(data: &str) -> Value { make("#comment", data) }
fn node(v: &Value) -> R<Node> { if v.is::<Node>() { Ok(v.get::<Node>()) } else { Err(Thrown::new(TypeError("lazuli-ssr: not a node".into()))) } }
fn opt(n: Option<Node>) -> Value { n.map(Value::keyed).unwrap_or_else(Value::null) }
fn index_of(p: &Node, c: &Node) -> Option<usize> { (0..p.children.len()).find(|&i| p.children.get(i).is_some_and(|x| x.same(c))) }
fn detach(n: &Node) {
    if let Some(p) = n.parent.get() {
        if let Some(i) = index_of(&p, n) { p.children.splice(i, 1, []); }
        n.parent.set(None);
    }
}

/// What a JS-style value is as attribute text: `None` removes the attribute (the browser and Blitz backends' rule)
fn attr_text(v: &Value) -> Option<String> {
    if v.is_undefined() || v.is_null() { return None }
    if v.type_of() == "boolean" { return v.truthy().then(String::new) }
    if let Some(t) = v.as_string() { return Some(t) }
    let n = v.to_number();
    if !n.is_nan() { return Some(port::number_to_string(n)) }
    Some(String::new())
}

fn set_property(n: &Value, name: &str, value: &Value, _prev: &Value) -> R<()> {
    let n = node(n)?;
    // an event handler: nothing to run on the server
    if name.starts_with("on:") || (name.starts_with("on") && name.len() > 2 && name[2..].starts_with(|c: char| c.is_ascii_uppercase())) || value.is_function() { return Ok(()) }
    match name {
        "textContent" => {
            while n.children.len() > 0 { detach(&n.children.get(0).unwrap()) }
            if let Some(t) = attr_text(value) { let tn = node(&make("#text", &t))?; tn.parent.set(Some(n.clone())); n.children.push(tn); }
        }
        "style" if Object::from_value(value).is_some() => {
            let o = Object::from_value(value).unwrap();
            let mut css = String::new();
            for k in o.keys()? { if let Some(t) = attr_text(&o.get(&k)?) { css.push_str(&format!("{}: {t}; ", k.as_str().unwrap_or_default())) } }
            n.attrs.set("style".into(), css.trim_end().to_string());
        }
        _ => {
            let attr = if name == "className" { "class" } else { name };
            match attr_text(value) { Some(t) => n.attrs.set(attr.into(), t), None => { n.attrs.delete(&attr.to_string()); } }
        }
    }
    Ok(())
}

/// The tree's answers about elements, for claims (a server render marks its links: the router's server claims)
struct TreeHost;
impl lazuli_universal::claims::ElementHost for TreeHost {
    fn tag(&self, n: &Value) -> String { node(n).map(|n| n.tag.to_string()).unwrap_or_default() }
    fn get_attribute(&self, n: &Value, name: &str) -> Option<String> { node(n).ok().and_then(|n| n.attrs.get(&name.to_string())) }
    fn set_attribute(&self, n: &Value, name: &str, value: &str) { if let Ok(n) = node(n) { n.attrs.set(name.into(), value.into()) } }
    fn remove_attribute(&self, n: &Value, name: &str) { if let Ok(n) = node(n) { n.attrs.delete(&name.to_string()); } }
    fn is_connected(&self, n: &Value) -> bool { node(n).is_ok_and(|n| n.parent.get().is_some()) }
    // (the router's server claims resolve against the request's page, not these)
    fn base_uri(&self) -> String { String::new() }
    fn origin(&self) -> String { String::new() }
}

/// A renderer over a new tree, and the tree's root (render into it; [`html`] serializes it)
pub fn renderer() -> (Renderer, Value) {
    let set_property: Func<dyn Fn(&Value, &str, &Value, &Value) -> R<()>> = Func::from_rc(Rc::new(set_property));
    let sp = set_property.clone();
    let r = createRenderer(lazuli_universal::claims::withClaims(RendererOptions {
        createElement: Func::from_rc(Rc::new(move |tag: &str, props: Option<&Object>| {
            let v = make(tag, "");
            if let Some(p) = props { for k in p.keys()? { sp(&v, &k.as_str().unwrap_or_default(), &p.get(&k)?, &Value::undefined())? } }
            Ok(v)
        })),
        createTextNode: Func::from_rc(Rc::new(|t: &str| Ok(make("#text", t)))),
        createSentinel: None,
        replaceText: Func::from_rc(Rc::new(|n: &Value, t: &str| { node(n)?.text.set(t.into()); Ok(()) })),
        isTextNode: Func::from_rc(Rc::new(|n: &Value| Ok(node(n)?.tag == "#text"))),
        setProperty: set_property,
        insertNode: Func::from_rc(Rc::new(|p: &Value, n: &Value, anchor: &Value| {
            let (p, n) = (node(p)?, node(n)?);
            detach(&n);
            let at = match anchor.is::<Node>() { true => index_of(&p, &anchor.get::<Node>()).unwrap_or(p.children.len()), false => p.children.len() };
            p.children.splice(at, 0, [n.clone()]);
            n.parent.set(Some(p));
            Ok(())
        })),
        removeNode: Func::from_rc(Rc::new(|_p: &Value, n: &Value| { detach(&node(n)?); Ok(()) })),
        cleanupNodes: None,
        getParentNode: Func::from_rc(Rc::new(|n: &Value| Ok(opt(node(n)?.parent.get())))),
        getFirstChild: Func::from_rc(Rc::new(|n: &Value| Ok(opt(node(n)?.children.get(0))))),
        getNextSibling: Func::from_rc(Rc::new(|n: &Value| {
            let n = node(n)?;
            Ok(opt(n.parent.get().and_then(|p| index_of(&p, &n).and_then(|i| p.children.get(i + 1)))))
        })),
    }, Rc::new(TreeHost)));
    (r, make("#root", ""))
}

const VOID: &[&str] = &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr"];
fn esc_text(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") }
fn esc_attr(s: &str) -> String { s.replace('&', "&amp;").replace('"', "&quot;") }

/// The HTML of a node's children (its `innerHTML`)
pub fn html(root: &Value) -> String {
    let mut out = String::new();
    if let Ok(n) = node(root) { children_html(&n, &mut out) }
    out
}
fn children_html(n: &Node, out: &mut String) {
    let raw = n.tag == "style" || n.tag == "script";
    // regions open among these children, and whether the last thing written was text (in a region, text after text
    // is kept apart)
    let (mut depth, mut after_text) = (0usize, false);
    for i in 0..n.children.len() {
        let c = n.children.get(i).unwrap();
        if c.tag == "#text" {
            let t = c.text.get();
            if t.is_empty() { continue }
            if after_text && depth > 0 { out.push_str("<!--!-->") }
            out.push_str(&if raw { t } else { esc_text(&t) });
            after_text = true;
            continue
        }
        after_text = false;
        if c.tag == "#comment" {
            let d = c.text.get();
            match d.as_str() { "[" => depth += 1, "]" => depth = depth.saturating_sub(1), _ => {} }
            out.push_str(&format!("<!--{}-->", d.replace("--", "- -")));
            continue
        }
        out.push('<');
        out.push_str(&c.tag);
        c.attrs.for_each(|k, v| { out.push(' '); out.push_str(&k); if !v.is_empty() { out.push_str(&format!("=\"{}\"", esc_attr(&v))) } });
        out.push('>');
        if VOID.contains(&c.tag.as_str()) { continue }
        children_html(&c, out);
        out.push_str(&format!("</{}>", c.tag));
    }
}
