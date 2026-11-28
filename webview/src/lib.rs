//! Lazuli drawn by a webview (wry): the app runs natively, as with Blitz; the page is the webview's. lazuli's facade
//! calls [`launch`] from `mount` when the build says so (`--cfg lazuli_renderer="webview"`: `lazuli run`).
//!
//! * The renderer keeps a mirror of the page's tree here (the universal renderer asks for a node's parent, first
//!   child, next sibling, and needs the answer at once) and records each change as an operation; after each event and
//!   each turn of port's loop, what was recorded goes to the page in one `evaluate_script` (`__lz.apply(ops)`).
//! * The page's script (`page.js`) applies them with the DOM, and for each listener posts what happened over wry's IPC:
//!   the node, the event's type, its target, and the target's `value`, `checked` and the event's `key`. Here, the
//!   listener gets the object the Blitz host gives (`type`, `target`, `currentTarget`, `value`, `key`).
//! * A handler runs here after the page's event is over, too late to prevent its default: the page prevents what an
//!   app's handler would (a link's click when it has a listener: the router's `<A>`; a form's submit).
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

/// A node of the mirror: its parent and children (ids; 0 is the page's `#app`)
#[derive(Default)]
struct N { parent: Option<u32>, children: Vec<u32>, text: bool }

struct Page {
    nodes: RefCell<HashMap<u32, N>>,
    next: Cell<u32>,
    /// what changed since the last send
    ops: RefCell<Vec<J>>,
    /// each node's listeners, by event name
    listeners: RefCell<HashMap<(u32, String), Value>>,
    /// handles naming each node (a node no handle names and no parent holds is dropped)
    handles: RefCell<HashMap<u32, usize>>,
}
impl Page {
    fn op(&self, o: J) { self.ops.borrow_mut().push(o) }
    fn add(&self, text: bool) -> u32 {
        let id = self.next.get();
        self.next.set(id + 1);
        self.nodes.borrow_mut().insert(id, N { parent: None, children: vec![], text });
        id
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

fn renderer(page: &Rc<Page>) -> Renderer {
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
            _ => p.op(json!(["a", id, if name == "className" { "class" } else { name }, attr_text(value)])),
        }
        Ok(())
    };
    let set_property: Func<dyn Fn(&Value, &str, &Value, &Value) -> R<()>> = Func::from_rc(Rc::new(set_property));
    let sp = set_property.clone();
    createRenderer(RendererOptions {
        createElement: Func::from_rc({ let p = page.clone(); Rc::new(move |tag: &str, static_props: Option<&Object>| {
            let id = p.add(false);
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
    })
}

thread_local! { static PAGE: RefCell<Option<Rc<Page>>> = const { RefCell::new(None) }; }

/// `element.focus()` for a node of this renderer (another renderer's node: nothing)
pub fn focus(node: &Value) {
    let Some(id) = node_id(node) else { return };
    PAGE.with(|p| if let Some(p) = p.borrow().as_ref() { p.op(json!(["f", id])) });
}

/// What the event loop is told
enum Msg { Ipc(String), Wake }

/// An event from the page: the listener's node, the event's type, its target, and what the page read of it
fn deliver(page: &Rc<Page>, msg: &J) {
    let (Some(node), Some(kind)) = (msg.get(1).and_then(J::as_u64), msg.get(2).and_then(J::as_str)) else { return };
    let Some(f) = page.listeners.borrow().get(&(node as u32, kind.to_string())).cloned() else { return };
    let o = Object::new();
    let _ = o.set(&PropertyKey::str("type"), Value::with_eq(kind.to_string()));
    let target = msg.get(3).and_then(J::as_u64).map(|t| t as u32).filter(|t| page.nodes.borrow().contains_key(t)).unwrap_or(node as u32);
    let _ = o.set(&PropertyKey::str("target"), node_value(page, target));
    let _ = o.set(&PropertyKey::str("currentTarget"), node_value(page, node as u32));
    let data = msg.get(4).cloned().unwrap_or(J::Null);
    if let Some(v) = data.get("value").and_then(J::as_str) { let _ = o.set(&PropertyKey::str("value"), Value::with_eq(v.to_string())); }
    if let Some(k) = data.get("key").and_then(J::as_str) { let _ = o.set(&PropertyKey::str("key"), Value::with_eq(k.to_string())); }
    if let Some(c) = data.get("checked").and_then(J::as_bool) { let _ = o.set(&PropertyKey::str("checked"), Value::with_eq(c)); }
    if let Err(err) = f.call(&Value::undefined(), &[o.to_value()]) { port::console::error("lazuli-webview: an event handler threw:", &[Value::new(err)]) }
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
    let page = Rc::new(Page { nodes: RefCell::new(HashMap::new()), next: Cell::new(1), ops: RefCell::new(vec![]), listeners: RefCell::new(HashMap::new()), handles: RefCell::new(HashMap::new()) });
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

    // the page has what was recorded (once it is ready for it)
    let send = |page: &Rc<Page>, webview: &wry::WebView| {
        let ops = std::mem::take(&mut *page.ops.borrow_mut());
        if ops.is_empty() { return }
        let _ = webview.evaluate_script(&format!("__lz.apply({})", J::Array(ops)));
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
                let webview = wry::WebViewBuilder::new()
                    .with_html(html)
                    .with_ipc_handler(move |req: wry::http::Request<String>| { let _ = ipc.send_event(Msg::Ipc(req.into_body())); })
                    .build(&window).expect("lazuli-webview: a webview");
                held = Some((window, webview));
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => { *flow = ControlFlow::Exit; return }
            Event::UserEvent(Msg::Ipc(body)) => {
                let Ok(msg) = serde_json::from_str::<J>(&body) else { return };
                match msg.get(0).and_then(J::as_str) {
                    Some("ready") => ready.set(true),
                    Some("ev") => deliver(&page, &msg),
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
            Event::UserEvent(Msg::Wake) => {}
            _ => {}
        }
        // port's ready work (Lazuli's flushes), then what it changed to the page
        let next = port::run_ready();
        if let (true, Some((_, webview))) = (ready.get(), &held) {
            send(&page, webview);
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
