//! The test host: a tiny in-memory tree (a `RendererOptions` over a Rust node type), and the app the tests render.
#![allow(dead_code, non_snake_case)]
use lazuli_signals::core::scheduler::flush;
use lazuli_signals::core::types::WriteArg;
use lazuli_signals::core::R;
use lazuli_signals::signals::{Accessor, Setter};
use lazuli_universal::{Component, Renderer, RendererOptions};
use port::{Array, Func, Map, Obj, Object, Slot, Thrown, TypeError, Value};
use std::rc::Rc;

// ---- the host: a tree of `TreeNode`s; a node crosses as `Value::keyed(Obj<TreeNode>)`

pub struct TreeNode {
    /// the element's tag; `#text` for a text node
    pub tag: String,
    pub text: Slot<String>,
    pub props: Map<String, Value>,
    pub parent: Slot<Option<Obj<TreeNode>>>,
    pub children: Array<Obj<TreeNode>>,
}
impl port::WeakKeyed for TreeNode {}
#[cfg(not(limonite))]
impl gcmodule::Trace for TreeNode {
    fn trace(&self, t: &mut gcmodule::Tracer) { self.props.trace(t); self.parent.trace(t); self.children.trace(t) }
    fn is_type_tracked() -> bool { true }
}
pub type Node = Obj<TreeNode>;

pub fn make(tag: &str, text: &str) -> Value {
    Value::keyed(Obj::new(TreeNode { tag: tag.into(), text: Slot::new(text.into()), props: Map::new(), parent: Slot::new(None), children: Array::new() }))
}
pub fn node(v: &Value) -> R<Node> {
    if v.is::<Node>() { Ok(v.get::<Node>()) } else { Err(Thrown::new(TypeError("not a tree node".into()))) }
}
fn opt(n: Option<Node>) -> Value { n.map(Value::keyed).unwrap_or_else(Value::null) }
fn index_of(parent: &Node, child: &Node) -> Option<usize> { (0..parent.children.len()).find(|&i| parent.children.get(i).is_some_and(|c| c.same(child))) }
fn detach(n: &Node) {
    if let Some(p) = n.parent.get() {
        if let Some(i) = index_of(&p, n) { p.children.splice(i, 1, []); }
        n.parent.set(None);
    }
}
fn text_of(v: &Value) -> String {
    v.as_string().unwrap_or_else(|| lazuli_universal::universal::numberToString(v.to_number()))
}
/// `innerHTML`, roughly: text as it is, an element as `<tag k="v">children</tag>`
fn html_of(n: &Node) -> String {
    let mut s = String::new();
    for i in 0..n.children.len() {
        let c = n.children.get(i).unwrap();
        if c.tag == "#text" { s.push_str(&c.text.get()); continue }
        s.push('<');
        s.push_str(&c.tag);
        c.props.for_each(|k, v| s.push_str(&format!(" {k}=\"{}\"", text_of(&v))));
        s.push('>');
        s.push_str(&html_of(&c));
        s.push_str(&format!("</{}>", c.tag));
    }
    s
}
pub fn html(v: &Value) -> String { html_of(&node(v).unwrap()) }

pub fn tree_options() -> RendererOptions {
    RendererOptions {
        createElement: Func::from_rc(Rc::new(|tag: &str, _staticProps: Option<&Object>| Ok(make(tag, "")))),
        createTextNode: Func::from_rc(Rc::new(|value: &str| Ok(make("#text", value)))),
        createSentinel: None,
        replaceText: Func::from_rc(Rc::new(|n: &Value, value: &str| { node(n)?.text.set(value.into()); Ok(()) })),
        isTextNode: Func::from_rc(Rc::new(|n: &Value| Ok(node(n)?.tag == "#text"))),
        setProperty: Func::from_rc(Rc::new(|n: &Value, name: &str, value: &Value, _prev: &Value| {
            let n = node(n)?;
            if value.is_undefined() || value.is_null() { n.props.delete(&name.to_string()); } else { n.props.set(name.into(), value.clone()) }
            Ok(())
        })),
        // DOM's insertBefore: a node moves; an anchor that is the node itself means its next sibling
        insertNode: Func::from_rc(Rc::new(|p: &Value, n: &Value, anchor: &Value| {
            let (p, n) = (node(p)?, node(n)?);
            let mut anchor = if anchor.is_undefined() || anchor.is_null() { None } else { Some(node(anchor)?) };
            if anchor.as_ref().is_some_and(|a| a.same(&n)) { anchor = index_of(&p, &n).and_then(|i| p.children.get(i + 1)) }
            detach(&n);
            let at = match &anchor { Some(a) => index_of(&p, a).ok_or_else(|| Thrown::new(TypeError("anchor is not a child".into())))?, None => p.children.len() };
            p.children.splice(at, 0, [n.clone()]);
            n.parent.set(Some(p));
            Ok(())
        })),
        removeNode: Func::from_rc(Rc::new(|p: &Value, n: &Value| {
            let (p, n) = (node(p)?, node(n)?);
            if index_of(&p, &n).is_none() { return Err(Thrown::new(TypeError("removeNode: not a child".into()))) }
            detach(&n);
            Ok(())
        })),
        cleanupNodes: None,
        getParentNode: Func::from_rc(Rc::new(|n: &Value| Ok(opt(node(n)?.parent.get())))),
        getFirstChild: Func::from_rc(Rc::new(|n: &Value| Ok(opt(node(n)?.children.get(0))))),
        getNextSibling: Func::from_rc(Rc::new(|n: &Value| {
            let n = node(n)?;
            Ok(opt(n.parent.get().and_then(|p| index_of(&p, &n).and_then(|i| p.children.get(i + 1)))))
        })),
    }
}

// ---- the app

pub fn thunk(f: impl Fn() -> R<Value> + 'static) -> Value { Value::new::<Accessor>(Func::from_rc(Rc::new(f))) }
pub fn items(nodes: &[Value]) -> Value { let a = Array::new(); for n in nodes { a.push(n.clone()) } Value::new(a) }
pub fn write(set: &Setter, v: Value) { set(WriteArg::Value(v)).unwrap(); flush().unwrap(); }

/// `function App(props) { return <div class={props.class}><span>{count()}</span><p>n={count()}</p><ul>{list()}</ul></div> }`,
/// written as compiled output would call the renderer
pub fn app(r: &Renderer, count: Accessor, list: Accessor) -> Component {
    let r = r.clone();
    Func::from_rc(Rc::new(move |props: Value| {
        let div = r.createElement("div", None)?;
        let span = r.createElement("span", None)?;
        let c = count.clone();
        r.insert(&span, thunk(move || c()), Value::undefined(), Value::undefined(), None)?;
        r.insertNode(&div, &span, &Value::undefined())?;
        // a region after static text (a `null` marker: the end of the parent)
        let p = r.createElement("p", None)?;
        r.insertNode(&p, &r.createTextNode("n=")?, &Value::undefined())?;
        let c = count.clone();
        r.insert(&p, thunk(move || c()), Value::null(), Value::undefined(), None)?;
        r.insertNode(&div, &p, &Value::undefined())?;
        let ul = r.createElement("ul", None)?;
        let l = list.clone();
        r.insert(&ul, thunk(move || l()), Value::undefined(), Value::undefined(), None)?;
        r.insertNode(&div, &ul, &Value::undefined())?;
        r.spread(&div, props, true, None)?;
        Ok(div)
    }))
}

