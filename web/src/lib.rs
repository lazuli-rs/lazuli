//! Lazuli on the web: the universal renderer's `RendererOptions` over the browser's DOM (compiled by limonite; natively
//! this crate is empty, and `lazuli-blitz` is the host).
//!
//! * A node crosses as the DOM node itself (a `JsAny` value): `===` is node identity, and the browser's collector
//!   frees what nothing references.
//! * `setProperty`, the same rules as `lazuli-blitz`'s: `on*` props (`onClick`, `on:click`) are event listeners (one
//!   per event name, replaced on change); `class`/`className` the class attribute; `style` a string attribute or an
//!   object of properties; `textContent`, `value`, `checked`, `selected` properties; anything else an attribute
//!   (`null`/`undefined`/`false` remove it, `true` is empty).
#![cfg(limonite)]
#![allow(improper_ctypes)]
use lazuli_universal::{createRenderer, Renderer, RendererOptions};
use port::web::{value_from_js, value_to_js, Js};
use port::{Func, Object, Thrown, Value};
use std::rc::Rc;

type R<T> = Result<T, Thrown>;

unsafe extern "C" {
    #[link_name = "js:= document.createElement($0)"] fn create_element(tag: Js) -> Js;
    #[link_name = "js:= document.createTextNode($0)"] fn create_text(text: Js) -> Js;
    #[link_name = "js:= ($0.data = $1, undefined)"] fn set_data(node: Js, text: Js);
    #[link_name = "js:= $0 !== null && typeof $0 === \"object\" && $0.nodeType === 3"] fn is_text(node: Js) -> bool;
    #[link_name = "js:= ($0.insertBefore($1, $2 ?? null), undefined)"] fn insert_before(parent: Js, node: Js, anchor: Js);
    #[link_name = "js:= ($0.parentNode === $1 && $1.removeChild($0), undefined)"] fn remove_child(node: Js, parent: Js);
    #[link_name = "js:= $0.parentNode ?? null"] fn parent_node(node: Js) -> Js;
    #[link_name = "js:= $0.firstChild ?? null"] fn first_child(node: Js) -> Js;
    #[link_name = "js:= $0.nextSibling ?? null"] fn next_sibling(node: Js) -> Js;
    // one listener per event name, kept on the node so a new value replaces the old one. For the events Solid
    // delegates, a disabled element's own handler doesn't run, as in Solid (@solidjs/web's eventHandler:
    // `handler && !node.disabled`): a script's click on a disabled button reaches no handler of the button's
    #[link_name = "js:= ((n, e, f) => { const D = globalThis.__lazuliDelegated ??= new Set([\"beforeinput\", \"click\", \"dblclick\", \"contextmenu\", \"focusin\", \"focusout\", \"input\", \"keydown\", \"keyup\", \"mousedown\", \"mousemove\", \"mouseout\", \"mouseover\", \"mouseup\", \"pointerdown\", \"pointermove\", \"pointerout\", \"pointerover\", \"pointerup\", \"touchend\", \"touchmove\", \"touchstart\"]); const m = n.__lazuliEvents ??= {}; if (m[e]) n.removeEventListener(e, m[e]); if (typeof f === \"function\") n.addEventListener(e, m[e] = D.has(e) ? (ev) => { if (!n.disabled) return f(ev); } : f); else delete m[e]; })($0, $1, $2)"]
    fn set_listener(node: Js, event: Js, f: Js);
    #[link_name = "js:= ($1 === null ? $0.removeAttribute($2) : $0.setAttribute($2, $1), undefined)"] fn set_attr(node: Js, text: Js, name: Js);
    #[link_name = "js:= ($0[$1] = $2, undefined)"] fn set_prop(node: Js, name: Js, value: Js);
    #[link_name = "js:= ($1 === null ? $0.style.removeProperty($2) : $0.style.setProperty($2, $1), undefined)"] fn set_style(node: Js, text: Js, name: Js);
    #[link_name = "js:= document.querySelector($0)"] fn query(selector: Js) -> Js;
    #[link_name = "js:= ((t) => (t.innerHTML = $0, t.content.firstChild))(document.createElement(\"template\"))"] fn parse_template(html: Js) -> Js;
    #[link_name = "js:= $0.cloneNode(true)"] fn clone_deep(node: Js) -> Js;
    #[link_name = "js:= ($0.focus(), undefined)"] fn focus_el(node: Js);
    #[link_name = "js:= (($0) => { if (typeof $0?.getBoundingClientRect !== \"function\") return null; const r = $0.getBoundingClientRect(); return [r.x, r.y, r.width, r.height]; })($0)"] fn bounding(node: Js) -> Js;
    #[link_name = "js:= requestAnimationFrame($0)"] fn raf(f: Js) -> f64;
    #[link_name = "js:= (cancelAnimationFrame($0), undefined)"] fn caf(id: f64);
    #[link_name = "js:= (document.body.offsetHeight, undefined)"] fn reflow();
    #[link_name = "js:= ($0.replaceChildren(), undefined)"] fn clear_el(node: Js);
    // hydration
    #[link_name = "js:= ((m) => m.size ? m : null)(new Map(Array.from($0.querySelectorAll(\"[data-hk]\"), (e) => [e.getAttribute(\"data-hk\"), e])))"] fn registry_of(root: Js) -> Js;
    #[link_name = "js:= ((m, k) => { const e = m.get(k); if (e === undefined) return null; m.delete(k); return e; })($0, $1)"] fn take(map: Js, key: Js) -> Js;
    #[link_name = "js:= $0.nodeType === 8 ? $0.data : null"] fn comment_data(node: Js) -> Js;
    #[link_name = "js:= $0.previousSibling ?? null"] fn previous_sibling(node: Js) -> Js;
    #[link_name = "js:= $0.lastChild ?? null"] fn last_child(node: Js) -> Js;
    #[link_name = "js:= ($0.remove(), undefined)"] fn remove_node(node: Js);
    #[link_name = "js:= $0.localName ?? \"\""] fn local_name(node: Js) -> String;
    // capabilities, permissions, the OS (lazuli::platform)
    #[link_name = "js:= ((n) => { const g = globalThis, nav = g.navigator ?? {}; switch (n) { case \"location\": return \"geolocation\" in nav; case \"camera\": case \"microphone\": return !!nav.mediaDevices?.getUserMedia; case \"notifications\": return \"Notification\" in g; case \"bluetooth\": return \"bluetooth\" in nav; case \"nfc\": return \"NDEFReader\" in g; case \"usb\": return \"usb\" in nav; case \"serial\": return \"serial\" in nav; case \"hid\": return \"hid\" in nav; case \"clipboard\": return !!nav.clipboard; case \"share\": return \"share\" in nav; case \"file_system\": return \"showOpenFilePicker\" in g; case \"contacts\": return \"contacts\" in nav; case \"motion\": return \"DeviceMotionEvent\" in g; case \"biometrics\": return \"PublicKeyCredential\" in g; default: return false; } })($0)"] fn has_capability(name: &str) -> bool;
    #[link_name = "js:= ((n, cb) => { const p = globalThis.navigator?.permissions; if (!p) return cb(\"unknown\"); p.query({ name: n }).then((s) => { cb(s.state); s.onchange = () => cb(s.state); }, () => cb(\"unknown\")); })($0, $1)"] fn permission_query(name: &str, cb: Js);
    #[link_name = "js:= ((n, cb) => { const nav = navigator; const media = (c) => nav.mediaDevices.getUserMedia(c).then((s) => { s.getTracks().forEach((t) => t.stop()); cb(\"granted\"); }, (e) => cb(e.name === \"NotAllowedError\" ? \"denied\" : \"prompt\")); switch (n) { case \"geolocation\": return nav.geolocation.getCurrentPosition(() => cb(\"granted\"), (e) => cb(e.code === 1 ? \"denied\" : \"prompt\")); case \"notifications\": return Notification.requestPermission().then((s) => cb(s === \"default\" ? \"prompt\" : s)); case \"camera\": return media({ video: true }); case \"microphone\": return media({ audio: true }); default: return cb(\"unknown\"); } })($0, $1)"] fn permission_request(name: &str, cb: Js);
    #[link_name = "js:= (globalThis.navigator?.userAgentData?.platform || globalThis.navigator?.platform || \"\") + \" \" + (globalThis.navigator?.userAgent ?? \"\")"] fn os_text() -> String;
    // installing in this browser (lazuli-cli's service worker, sw.js)
    #[link_name = "js:= (\"serviceWorker\" in navigator) ? (navigator.serviceWorker.controller ? 2 : 1) : 0"] fn sw_state() -> u32;
    #[link_name = "js:= ((cb) => { const sw = navigator.serviceWorker; sw.addEventListener(\"message\", (e) => { const d = e.data; if (d && d.lazuli) cb(d.lazuli, d.done ?? 0, d.total ?? 0, d.message ?? \"\"); }); sw.getRegistration().then((reg) => { if (!reg) return; const watch = (w) => { if (w) w.addEventListener(\"statechange\", () => { if (w.state === \"installed\" && sw.controller) cb(\"update\", 0, 0, \"\"); }); }; if (reg.waiting && sw.controller) cb(\"update\", 0, 0, \"\"); watch(reg.installing); reg.addEventListener(\"updatefound\", () => watch(reg.installing)); }); })($0)"] fn sw_listen(cb: Js);
    #[link_name = "js:= (navigator.serviceWorker.register(\"/sw.js\").catch((e) => $0(\"failed\", 0, 0, String((e && e.message) || e))), undefined)"] fn sw_register(cb: Js);
    #[link_name = "js:= (navigator.serviceWorker.getRegistration().then((r) => { if (!r || !r.waiting) return; navigator.serviceWorker.addEventListener(\"controllerchange\", () => location.reload(), { once: true }); r.waiting.postMessage(\"lazuli:update\"); }), undefined)"] fn sw_update();
    #[link_name = "js:= (fetch(\"/lazuli.json\").then((r) => (r.ok ? r.json() : null)).then((j) => $0(j ? j.bytes : -1), () => $0(-1)), undefined)"] fn sw_bytes(cb: Js);
    #[link_name = "js:= ((r) => { const e = r.querySelector(\"script#lazuli-data\"); if (!e) return \"\"; e.remove(); return e.textContent; })($0)"] fn data_text(root: Js) -> String;
    #[link_name = "js:= ((r) => { const e = r.querySelector(\"script#lazuli-lazy\"); if (!e) return \"\"; e.remove(); return e.textContent; })($0)"] fn lazy_keys(root: Js) -> String;
}

/// `element.focus()`
pub fn focus(node: &Value) { unsafe { focus_el(js(node)) } }
/// `el.style.setProperty(name, value)`, or `removeProperty(name)` for `None` (`name` as CSS writes it:
/// `transition-duration`, `--x`)
pub fn set_style_property(node: &Value, name: &str, value: Option<&str>) {
    let v = match value { Some(t) => s(t), None => value_to_js(&Value::null()) };
    unsafe { set_style(js(node), v, s(name)) }
}
/// `el.getBoundingClientRect()` as `[x, y, width, height]` (`None`: not an element)
pub fn bounding_rect(node: &Value) -> Option<[f64; 4]> {
    let a = value_from_js(unsafe { bounding(js(node)) });
    let o = Object::from_value(&a)?;
    let at = |i: u32| o.get(&port::PropertyKey::index(i)).map(|v| v.to_number()).unwrap_or(f64::NAN);
    Some([at(0), at(1), at(2), at(3)])
}
/// `requestAnimationFrame(f)`: its id
pub fn request_animation_frame(f: impl FnOnce() + 'static) -> f64 {
    let f = std::cell::RefCell::new(Some(f));
    unsafe { raf(js_fn(move |_| { if let Some(f) = f.borrow_mut().take() { f() } Ok(()) })) }
}
/// `cancelAnimationFrame(id)`
pub fn cancel_animation_frame(id: f64) { unsafe { caf(id) } }
/// `document.body.offsetHeight`: the layout brought up to date (a style written before is in it)
pub fn force_layout() { unsafe { reflow() } }
/// removes an element's children (a server-rendered page's content, before the app renders)
pub fn clear(node: &Value) { unsafe { clear_el(js(node)) } }
/// A template's root node, parsed once from its HTML (`view!`'s static structure)
pub fn template(html: &str) -> Value { value_from_js(unsafe { parse_template(s(html)) }) }
/// A deep copy of a template node (one render's nodes)
pub fn clone_node(node: &Value) -> Value { value_from_js(unsafe { clone_deep(js(node)) }) }
/// `node.firstChild`, `node.nextSibling` (`view!`'s walk to the dynamic parts of a cloned template)
pub fn first_child_of(node: &Value) -> Value { value_from_js(unsafe { first_child(js(node)) }) }
pub fn next_sibling_of(node: &Value) -> Value { value_from_js(unsafe { next_sibling(js(node)) }) }

// ---- hydration: adopting the nodes a server rendered (lazuli-ssr's HTML) instead of making new ones. A template
// root the server wrote carries `data-hk`, its owner's next child id (the same on both sides); a dynamic region is
// `<!--[-->..<!--]-->`, and the `]` stands where the client's template has its `<!>` marker.

port::thread_local! { static REGISTRY: std::cell::RefCell<Option<Value>> = const { std::cell::RefCell::new(None) }; }
/// Starts hydrating `root` when a server rendered it (it holds `data-hk` elements); `false` when there is nothing to adopt
pub fn hydration_start(root: &Value) -> bool {
    let m = value_from_js(unsafe { registry_of(js(root)) });
    let found = !m.is_null();
    REGISTRY.with(|r| *r.borrow_mut() = found.then_some(m));
    found
}
pub fn hydration_end() { REGISTRY.with(|r| *r.borrow_mut() = None) }
/// The server's element for a template with hydration key `key`, taken (each is adopted once)
pub fn claim(key: &str) -> Option<Value> {
    let m = REGISTRY.with(|r| r.borrow().clone())?;
    let e = value_from_js(unsafe { take(js(&m), s(key)) });
    (!e.is_null()).then_some(e)
}
/// An element's tag (`div`)
pub fn tag_of(node: &Value) -> String { unsafe { local_name(js(node)) } }
fn data(n: Js) -> Option<String> { value_from_js(unsafe { comment_data(n) }).as_string() }
fn is_null_js(n: Js) -> bool { value_from_js(n).is_null() }
/// past a server region: `n` itself, or when it opens a region (`<!--[-->`), the comment closing it
fn past_region(mut n: Js) -> Js {
    if is_null_js(n) || data(n).as_deref() != Some("[") { return n }
    let mut depth = 0;
    loop {
        match data(n).as_deref() { Some("[") => depth += 1, Some("]") => { depth -= 1; if depth == 0 { return n } } _ => {} }
        n = unsafe { next_sibling(n) };
        if is_null_js(n) { return n }
    }
}
/// `firstChild` / `nextSibling` over a server's nodes: a region counts as one node, the comment closing it (where
/// the template has its `<!>`)
pub fn first_child_hydrating(node: &Value) -> Value { value_from_js(past_region(unsafe { first_child(js(node)) })) }
pub fn next_sibling_hydrating(node: &Value) -> Value { value_from_js(past_region(unsafe { next_sibling(js(node)) })) }
/// The server's region ending at `marker` (`null`: the last one in `parent`): the comment closing it, which stays as
/// the region's marker, and the nodes in it, which the insert adopts. The opening comment and the text separators
/// (`<!--!-->`) are removed.
pub fn region(parent: &Value, marker: &Value) -> Result<(Value, port::Array<Value>), String> {
    let m = if marker.is_null() || marker.is_undefined() { unsafe { last_child(js(parent)) } } else { js(marker) };
    if is_null_js(m) || data(m).as_deref() != Some("]") { return Err(["no server region in <", &tag_of(parent), "> here"].concat()) }
    let (mut nodes, mut depth) = (vec![], 0);
    let mut n = unsafe { previous_sibling(m) };
    loop {
        if is_null_js(n) { return Err(["a server region in <", &tag_of(parent), "> has no start"].concat()) }
        match data(n).as_deref() {
            Some("]") => depth += 1,
            Some("[") if depth == 0 => break,
            Some("[") => depth -= 1,
            Some("!") => { let p = unsafe { previous_sibling(n) }; unsafe { remove_node(n) }; n = p; continue }
            _ => {}
        }
        nodes.push(value_from_js(n));
        n = unsafe { previous_sibling(n) };
    }
    unsafe { remove_node(n) };
    let a = port::Array::new();
    for v in nodes.into_iter().rev() { a.push(v) }
    Ok((value_from_js(m), a))
}
/// Whether the browser has the feature behind a capability (lazuli::platform's names: `bluetooth`, `location`, ..)
pub fn capability(name: &str) -> bool { unsafe { has_capability(name) } }
/// `f(state)` with a permission's state (`granted`, `denied`, `prompt`, or `unknown` where the browser cannot say),
/// now and whenever it changes
pub fn permission_watch(name: &str, f: impl Fn(&str) + 'static) {
    let h = Value::function(Func::from_rc(Rc::new(move |_this: &Value, a: &[Value]| { f(&a.first().and_then(|v| v.as_string()).unwrap_or_default()); Ok(Value::undefined()) })));
    unsafe { permission_query(name, js(&h)) }
}
/// Asks for a permission where the browser asks by using the feature (location, notifications, camera,
/// microphone); `f(state)` with the answer
pub fn permission_ask(name: &str, f: impl Fn(&str) + 'static) {
    let h = Value::function(Func::from_rc(Rc::new(move |_this: &Value, a: &[Value]| { f(&a.first().and_then(|v| v.as_string()).unwrap_or_default()); Ok(Value::undefined()) })));
    unsafe { permission_request(name, js(&h)) }
}
/// What the browser says it runs on (its platform and user agent)
pub fn os_hint() -> String { unsafe { os_text() } }

/// Installing in this browser: 0 not possible (no service workers), 1 not installed, 2 installed (a service worker
/// controls the page)
pub fn install_state() -> u32 { unsafe { sw_state() } }
/// `f(kind, done, total, message)` for what the service worker says: `progress`, `installed`, `failed`, `update` (a
/// new version waits)
pub fn install_listen(f: impl Fn(&str, f64, f64, &str) + 'static) {
    let h = Value::function(Func::from_rc(Rc::new(move |_this: &Value, a: &[Value]| {
        let g = |i: usize| a.get(i).cloned().unwrap_or_default();
        f(&g(0).as_string().unwrap_or_default(), g(1).to_number(), g(2).to_number(), &g(3).as_string().unwrap_or_default());
        Ok(Value::undefined())
    })));
    unsafe { sw_listen(js(&h)) }
}
/// Registers the service worker (it installs the app); a failure is `f("failed", .., message)`
pub fn install_start(f: impl Fn(&str, f64, f64, &str) + 'static) {
    let h = Value::function(Func::from_rc(Rc::new(move |_this: &Value, a: &[Value]| {
        let g = |i: usize| a.get(i).cloned().unwrap_or_default();
        f(&g(0).as_string().unwrap_or_default(), g(1).to_number(), g(2).to_number(), &g(3).as_string().unwrap_or_default());
        Ok(Value::undefined())
    })));
    unsafe { sw_register(js(&h)) }
}
/// Switches to the waiting version (the page reloads)
pub fn install_update() { unsafe { sw_update() } }
/// `f(bytes)`: what installing downloads (lazuli.json; -1 when there is none)
pub fn install_bytes(f: impl Fn(f64) + 'static) {
    let h = Value::function(Func::from_rc(Rc::new(move |_this: &Value, a: &[Value]| { f(a.first().map(|v| v.to_number()).unwrap_or(-1.0)); Ok(Value::undefined()) })));
    unsafe { sw_bytes(js(&h)) }
}

/// The data a server's page was rendered with (lazuli's `render_to_string_async` puts it in a script), and the
/// script taken out of the page
pub fn take_data(root: &Value) -> String { unsafe { data_text(js(root)) } }
/// The lazy components a server's page was rendered with (lazuli's `render_to_string` lists them in a script): their
/// keys, and the list taken out of the page
pub fn take_lazy_keys(root: &Value) -> Vec<String> { unsafe { lazy_keys(js(root)) }.split('\n').filter(|k| !k.is_empty()).map(String::from).collect() }
/// `node.childNodes`, as an array
pub fn child_nodes(node: &Value) -> port::Array<Value> {
    let a = port::Array::new();
    let mut n = unsafe { first_child(js(node)) };
    while !is_null_js(n) { a.push(value_from_js(n)); n = unsafe { next_sibling(n) } }
    a
}

fn js(v: &Value) -> Js { value_to_js(v) }
fn s(text: &str) -> Js { value_to_js(&Value::with_eq(text.to_string())) }
fn null() -> Js { value_to_js(&Value::null()) }

/// What a JS-style value is as attribute text: `None` removes the attribute
fn attr_text(v: &Value) -> Option<String> {
    if v.is_undefined() || v.is_null() { return None }
    if v.type_of() == "boolean" { return v.truthy().then(String::new) }
    if let Some(t) = v.as_string() { return Some(t) }
    let n = v.to_number();
    if !n.is_nan() { return Some(port::number_to_string(n)) }
    Some(String::new())
}
fn text_js(v: &Value) -> Js { match attr_text(v) { Some(t) => s(&t), None => null() } }
/// `onClick` / `onclick` / `on:click` → `click`
fn event_name(prop: &str) -> Option<String> {
    if let Some(e) = prop.strip_prefix("on:") { return Some(e.to_string()) }
    let rest = prop.strip_prefix("on")?;
    rest.chars().next().filter(|c| c.is_ascii_uppercase() || prop.len() > 2 && prop == prop.to_ascii_lowercase()).map(|_| rest.to_ascii_lowercase())
}

fn set_property(node: &Value, name: &str, value: &Value, prev: &Value) -> R<()> {
    let n = js(node);
    if let Some(ev) = event_name(name) {
        // a function value is a real JS function on the web (`Value::function`): the browser calls it with the Event
        unsafe { set_listener(n, s(&ev), if value.is_function() { js(value) } else { null() }) }
        return Ok(());
    }
    match name {
        "textContent" | "value" | "checked" | "selected" => unsafe { set_prop(n, s(name), if name == "textContent" { text_js(value) } else { js(value) }) },
        "style" if Object::from_value(value).is_some() => {
            let o = Object::from_value(value).unwrap();
            if let Some(p) = Object::from_value(prev) {
                for k in p.keys()? { if !o.has(&k)? { unsafe { set_style(n, null(), s(&k.as_str().unwrap_or_default())) } } }
            }
            for k in o.keys()? { unsafe { set_style(n, text_js(&o.get(&k)?), s(&k.as_str().unwrap_or_default())) } }
        }
        _ => unsafe { set_attr(n, text_js(value), s(if name == "className" { "class" } else { name })) },
    }
    Ok(())
}

/// The DOM's answers about elements, for claims (the router's link state)
struct DomHost;
#[allow(improper_ctypes)]
unsafe extern "C" {
    #[link_name = "js:= $0.localName || \"\""] fn local_name_(n: Js) -> String;
    #[link_name = "js:= $0.hasAttribute($1)"] fn has_attr_(n: Js, k: &str) -> bool;
    #[link_name = "js:= $0.getAttribute($1) ?? \"\""] fn get_attr_(n: Js, k: &str) -> String;
    #[link_name = "js:= ($0.setAttribute($1, $2), undefined)"] fn set_attr_(n: Js, k: &str, v: &str);
    #[link_name = "js:= ($0.removeAttribute($1), undefined)"] fn remove_attr_(n: Js, k: &str);
    #[link_name = "js:= !!$0.isConnected"] fn connected_(n: Js) -> bool;
    #[link_name = "js:= $0.namespaceURI === \"http://www.w3.org/2000/svg\""] fn svg_(n: Js) -> bool;
    #[link_name = "js:= document.baseURI"] fn base_uri_() -> String;
    #[link_name = "js:= location.origin"] fn origin_() -> String;
}
impl lazuli_universal::claims::ElementHost for DomHost {
    fn tag(&self, node: &Value) -> String { unsafe { local_name_(js(node)) } }
    fn get_attribute(&self, node: &Value, name: &str) -> Option<String> { let n = js(node); if unsafe { has_attr_(n, name) } { Some(unsafe { get_attr_(n, name) }) } else { None } }
    fn set_attribute(&self, node: &Value, name: &str, value: &str) { unsafe { set_attr_(js(node), name, value) } }
    fn remove_attribute(&self, node: &Value, name: &str) { unsafe { remove_attr_(js(node), name) } }
    fn is_connected(&self, node: &Value) -> bool { unsafe { connected_(js(node)) } }
    fn is_svg(&self, node: &Value) -> bool { unsafe { svg_(js(node)) } }
    fn base_uri(&self) -> String { unsafe { base_uri_() } }
    fn origin(&self) -> String { unsafe { origin_() } }
}

/// The page's root events (the router's link clicks): listeners on `document`
struct DomEvents;
struct DomEvent(Js);
#[allow(improper_ctypes)]
unsafe extern "C" {
    #[link_name = "js:= !!$0.defaultPrevented"] fn ev_prevented(e: Js) -> bool;
    #[link_name = "js:= $0.button ?? 0"] fn ev_button(e: Js) -> f64;
    #[link_name = "js:= !!($0.metaKey || $0.altKey || $0.ctrlKey || $0.shiftKey)"] fn ev_modified(e: Js) -> bool;
    #[link_name = "js:= ($0.preventDefault(), undefined)"] fn ev_prevent(e: Js);
    #[link_name = "js:= $0.target"] fn ev_target(e: Js) -> Js;
    #[link_name = "js:= $0.submitter ?? undefined"] fn ev_submitter(e: Js) -> Js;
    #[link_name = "js:= $0.composedPath().filter((n) => n instanceof Node)"] fn ev_path(e: Js) -> Js;
    #[link_name = "js:= ((t, f) => (document.addEventListener(t, f), () => document.removeEventListener(t, f)))($0, $1)"] fn listen_(t: &str, f: Js) -> Js;
    // (link preloading: `focusin`, `touchstart`, `mousemove`, `pointerdown` listen passive, as the TS's)
    #[link_name = "js:= ((t, f) => (document.addEventListener(t, f, { passive: true }), () => document.removeEventListener(t, f)))($0, $1)"] fn listen_passive_(t: &str, f: Js) -> Js;
    // (`rootMargin` passed through, `undefined` when not given: the observer's own "0px")
    #[link_name = "js:= typeof IntersectionObserver === \"undefined\" ? null : new IntersectionObserver((es) => es.forEach((e) => $0(e.target, e.isIntersecting)), { rootMargin: $2 ? $1 : undefined })"] fn io_new(f: Js, margin: &str, has_margin: bool) -> Js;
    #[link_name = "js:= ($0.observe($1), undefined)"] fn io_observe(o: Js, n: Js);
    #[link_name = "js:= ($0.unobserve($1), undefined)"] fn io_unobserve(o: Js, n: Js);
    #[link_name = "js:= ($0.disconnect(), undefined)"] fn io_disconnect(o: Js);
    #[link_name = "js:= ((c) => !!(c && (c.saveData || /2g/.test(c.effectiveType))))(navigator.connection)"] fn save_data_() -> bool;
    #[link_name = "js:= ((globalThis.requestIdleCallback || setTimeout)($0), undefined)"] fn when_idle_(f: Js);
    #[link_name = "js:= document.readyState === \"complete\""] fn loaded_() -> bool;
    #[link_name = "js:= ((f) => (addEventListener(\"load\", f, { once: true }), () => removeEventListener(\"load\", f)))($0)"] fn on_load_(f: Js) -> Js;
}
struct DomViewport(Js);
impl lazuli_universal::claims::ViewportObserver for DomViewport {
    fn observe(&self, node: &Value) { unsafe { io_observe(self.0, js(node)) } }
    fn unobserve(&self, node: &Value) { unsafe { io_unobserve(self.0, js(node)) } }
    fn disconnect(&self) { unsafe { io_disconnect(self.0) } }
}
fn js_fn(f: impl Fn(&[Value]) -> R<()> + 'static) -> Js {
    port::web::value_to_js(&Value::function(Func::from_rc(Rc::new(move |_this: &Value, args: &[Value]| { f(args)?; Ok(Value::undefined()) }))))
}
fn stopper(stop: Js) -> Func<dyn Fn() -> R<()>> {
    let stop = value_from_js(stop);
    Func::from_rc(Rc::new(move || stop.call(&Value::undefined(), &[]).map(|_| ())))
}
impl lazuli_universal::claims::RootEvent for DomEvent {
    fn default_prevented(&self) -> bool { unsafe { ev_prevented(self.0) } }
    fn button(&self) -> i32 { unsafe { ev_button(self.0) as i32 } }
    fn modified(&self) -> bool { unsafe { ev_modified(self.0) } }
    fn path(&self) -> Vec<Value> {
        let a = value_from_js(unsafe { ev_path(self.0) });
        port::Object::from_value(&a).map(|o| (0..o.get(&port::PropertyKey::str("length")).map(|l| l.to_number()).unwrap_or(0.0) as u32).filter_map(|i| o.get(&port::PropertyKey::index(i)).ok()).collect()).unwrap_or_default()
    }
    fn prevent_default(&self) { unsafe { ev_prevent(self.0) } }
    fn target(&self) -> Option<Value> { let t = value_from_js(unsafe { ev_target(self.0) }); (!t.is_undefined() && !t.is_null()).then_some(t) }
    fn submitter(&self) -> Option<Value> { let t = value_from_js(unsafe { ev_submitter(self.0) }); (!t.is_undefined() && !t.is_null()).then_some(t) }
    fn form_data(&self) -> R<port::FormData> {
        let form = unsafe { ev_target(self.0) };
        let submitter = self.submitter().map(|s| value_to_js(&s));
        port::FormData::from_form(form, submitter)
    }
}
impl lazuli_universal::claims::RootEvents for DomEvents {
    fn listen(&self, kind: &str, handler: lazuli_universal::claims::RootListener) -> Func<dyn Fn() -> R<()>> {
        let f = Value::function(Func::from_rc(Rc::new(move |_this: &Value, args: &[Value]| {
            if let Some(e) = args.first() { handler(&DomEvent(port::web::value_to_js(e)))?; }
            Ok(Value::undefined())
        })));
        let passive = matches!(kind, "focusin" | "touchstart" | "mousemove" | "pointerdown");
        let f = port::web::value_to_js(&f);
        stopper(unsafe { if passive { listen_passive_(kind, f) } else { listen_(kind, f) } })
    }
    fn host(&self) -> Rc<dyn lazuli_universal::claims::ElementHost> { Rc::new(DomHost) }
    fn viewport_observer(&self, on: lazuli_universal::claims::ViewportCallback, root_margin: Option<&str>) -> R<Option<Rc<dyn lazuli_universal::claims::ViewportObserver>>> {
        let f = js_fn(move |args| { if let (Some(n), Some(i)) = (args.first(), args.get(1)) { on(vec![(n.clone(), i.truthy())]) } Ok(()) });
        let o = value_from_js(unsafe { io_new(f, root_margin.unwrap_or(""), root_margin.is_some()) });
        Ok(if o.is_null() { None } else { Some(Rc::new(DomViewport(port::web::value_to_js(&o)))) })
    }
    fn save_data(&self) -> bool { unsafe { save_data_() } }
    fn when_idle(&self, f: Box<dyn FnOnce()>) {
        let once = std::cell::RefCell::new(Some(f));
        unsafe { when_idle_(js_fn(move |_| { if let Some(f) = once.borrow_mut().take() { f() } Ok(()) })) }
    }
    fn loaded(&self) -> bool { unsafe { loaded_() } }
    fn on_load(&self, f: Rc<dyn Fn()>) -> Func<dyn Fn() -> R<()>> { stopper(unsafe { on_load_(js_fn(move |_| { f(); Ok(()) })) }) }
}

/// The page's root events and the DOM's element answers, installed (the renderer does it; so does a JS edge that
/// renders with another DOM renderer, as Solid Router's tests do)
pub fn install_root_events() { lazuli_universal::claims::set_root_events(Rc::new(DomEvents)) }
/// The DOM's answers about elements, for claims
pub fn dom_host() -> Rc<dyn lazuli_universal::claims::ElementHost> { Rc::new(DomHost) }

/// The universal renderer over the browser's DOM (with element claims and root events: lazuli_universal::claims)
pub fn renderer() -> Renderer {
    install_root_events();
    let set_property: Func<dyn Fn(&Value, &str, &Value, &Value) -> R<()>> = Func::from_rc(Rc::new(set_property));
    let sp = set_property.clone();
    createRenderer(lazuli_universal::claims::withClaims(RendererOptions {
        createElement: Func::from_rc(Rc::new(move |tag: &str, static_props: Option<&Object>| {
            let v = value_from_js(unsafe { create_element(s(tag)) });
            if let Some(p) = static_props { for k in p.keys()? { sp(&v, &k.as_str().unwrap_or_default(), &p.get(&k)?, &Value::undefined())? } }
            Ok(v)
        })),
        createTextNode: Func::from_rc(Rc::new(|text: &str| Ok(value_from_js(unsafe { create_text(s(text)) })))),
        createSentinel: None,
        replaceText: Func::from_rc(Rc::new(|node: &Value, text: &str| { unsafe { set_data(js(node), s(text)) }; Ok(()) })),
        isTextNode: Func::from_rc(Rc::new(|node: &Value| Ok(unsafe { is_text(js(node)) }))),
        setProperty: set_property,
        insertNode: Func::from_rc(Rc::new(|parent: &Value, node: &Value, anchor: &Value| {
            let a = if anchor.is_undefined() || anchor.is_null() { null() } else { js(anchor) };
            unsafe { insert_before(js(parent), js(node), a) };
            Ok(())
        })),
        removeNode: Func::from_rc(Rc::new(|parent: &Value, node: &Value| { unsafe { remove_child(js(node), js(parent)) }; Ok(()) })),
        cleanupNodes: None,
        getParentNode: Func::from_rc(Rc::new(|node: &Value| Ok(value_from_js(unsafe { parent_node(js(node)) })))),
        getFirstChild: Func::from_rc(Rc::new(|node: &Value| Ok(value_from_js(unsafe { first_child(js(node)) })))),
        getNextSibling: Func::from_rc(Rc::new(|node: &Value| Ok(value_from_js(unsafe { next_sibling(js(node)) })))),
    }, Rc::new(DomHost)))
}

/// The element `selector` names (`document.querySelector`), as a renderer node; `None` when there is none
pub fn element(selector: &str) -> Option<Value> {
    let v = value_from_js(unsafe { query(s(selector)) });
    (!v.is_null()).then_some(v)
}
