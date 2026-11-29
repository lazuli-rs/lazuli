//! Lazuli's router until the port of Solid Router 2.0 replaces it (PORTING.md, phase 2), with Solid Router 0.8's
//! shape (our own implementation):
//!
//! ```text
//! view! {
//!     <Router>
//!         <nav><A href="/">"Home"</A> <A href="/todos/3">"Todo 3"</A></nav>
//!         <Routes>
//!             <Route path="/" view={Home}/>
//!             <Route path="/todos/:id" view={TodoPage}/>   // use_param("id") inside
//!             <Route path="/*rest" view={NotFound}/>
//!         </Routes>
//!     </Router>
//! }
//! ```
//!
//! * The location is a signal. On the web it is the page's path, kept with the History API (`pushState` when
//!   navigating, `popstate` for back and forward; a deep link starts where it points). Natively, with no address bar,
//!   it is an in-app history that starts at "/" (`back`, `forward`).
//! * `<A href>` is a real `<a>` whose click navigates without loading a page.
//! * `<Routes>` shows the first route whose pattern matches (`:name` takes one segment, `*name` the rest) and builds
//!   its view again only when the matched route changes; `use_param` reads the current match's parameters.
//! * Not yet: nested routes, route data, lazy (split) routes.
use lazuli::signals::core::core::untrack;
use lazuli::signals::signals::{createMemo, Accessor};
use lazuli::{component, signal, view, Children, Cond, Func, Signal, Value, R};
use std::cell::RefCell;
use std::rc::Rc;

/// The router's state: one router per app (a thread)
/// (each route's pattern, and whether it is the app's not-found page)
struct State { location: Signal<String>, patterns: RefCell<Vec<(String, bool)>>, routes: RefCell<Vec<RouteDef>> }
thread_local! { static STATE: RefCell<Option<Rc<State>>> = const { RefCell::new(None) }; }
fn state() -> Rc<State> {
    STATE.with(|s| s.borrow_mut().get_or_insert_with(|| {
        // (the location outlives any one render: made outside every owner, so disposing an app does not free it)
        let location = lazuli::signals::core::core::runWithOwner(None, || Ok(signal(history::current()))).expect("lazuli-router: the location");
        let st = Rc::new(State { location, patterns: RefCell::new(vec![]), routes: RefCell::new(vec![]) });
        let loc = st.location;
        history::on_change(move |path| loc.set(path));
        st
    }).clone())
}

/// The current path (reactive)
pub fn location() -> String { state().location.get() }
/// Goes to `path`, adding it to the history
pub fn navigate(path: &str) {
    history::push(path);
    state().location.set(path.to_string());
}
/// (a server rendering a page) The location is `path`, with no history before it: set it before rendering the page
/// for a request (`render_to_string`)
pub fn set_location(path: &str) {
    history::reset(path);
    state().location.set(path.to_string());
    // (a write is seen after the next flush, as in Solid 2: the render that follows reads this path, not the last)
    let _ = lazuli::signals::core::scheduler::flush();
}
/// Back in the history (the browser's back; natively the in-app history)
pub fn back() { history::back() }
/// Forward in the history
pub fn forward() { history::forward() }

/// `pattern` against `path`: the parameters when it matches (`/todos/:id`, `/files/*rest`, `/`)
pub fn matches(pattern: &str, path: &str) -> Option<Vec<(String, String)>> {
    let segs = |s: &str| s.split('/').filter(|x| !x.is_empty()).map(str::to_string).collect::<Vec<_>>();
    let (p, q) = (segs(pattern), segs(path.split(['?', '#']).next().unwrap_or("")));
    let mut params = vec![];
    for (i, seg) in p.iter().enumerate() {
        if let Some(name) = seg.strip_prefix('*') {
            params.push((name.to_string(), q.get(i..).map(|r| r.join("/")).unwrap_or_default()));
            return Some(params);
        }
        let got = q.get(i)?;
        match seg.strip_prefix(':') { Some(name) => params.push((name.to_string(), got.clone())), None if seg == got => {}, None => return None }
    }
    (p.len() == q.len()).then_some(params)
}
/// A parameter of the current route (`:id` in `/todos/:id`), reactive: `None` when the route has no such parameter
pub fn use_param(name: &str) -> Option<String> {
    let st = state();
    let path = st.location.get();
    let patterns = st.patterns.borrow().clone();
    patterns.iter().find_map(|p| matches(&p.0, &path)).and_then(|ps| ps.into_iter().find(|(k, _)| k == name).map(|(_, v)| v))
}

/// The app's router: its children see the location
#[component]
pub fn Router(children: Children) -> R<Value> {
    let _ = state();
    children()
}

/// One route: `path` and the view shown while it matches (used inside `<Routes>`).
/// * `not_found`: the app's page for a path nothing else matches (its `status` is 404, as is a path no route matches);
/// * `when`: a condition checked when the app runs (`|| supports(Capability::Bluetooth)`): while it is false the route
///   shows its `fallback`, or, without one, is as if it were not there (matching goes on to the next route);
/// * (a route only some platforms have: `platform="..."`, decided when the app is compiled)
#[component]
pub fn Route(path: String, view: Children, #[prop(optional)] not_found: Option<bool>, #[prop(optional)] when: Option<Cond>, #[prop(optional)] fallback: Option<Children>) -> R<Value> {
    Ok(Value::untraced_eq(RouteDef { path, view, not_found: not_found.unwrap_or(false), when, fallback }))
}
#[derive(Clone)]
struct RouteDef { path: String, view: Children, not_found: bool, when: Option<Cond>, fallback: Option<Children> }
impl PartialEq for RouteDef { fn eq(&self, o: &RouteDef) -> bool { self.path == o.path && self.not_found == o.not_found && Rc::ptr_eq(&self.view, &o.view) } }
impl RouteDef {
    /// whether it takes the path: it matches, and its condition holds (or it has a fallback to show)
    fn takes(&self, path: &str) -> bool { matches(&self.path, path).is_some() && (self.fallback.is_some() || self.when.as_ref().is_none_or(|w| w())) }
    /// whether it shows its view (not its fallback)
    fn on(&self) -> bool { self.when.as_ref().is_none_or(|w| w()) }
}

/// The HTTP status of the location (a server sends it with the page it rendered): 404 when no route matches, or
/// the one that does is the app's not-found page; else 200. (A route only some platforms have is not there on the
/// others: on the web, its path is not found.)
pub fn status() -> u16 {
    let st = state();
    let path = st.location.get();
    let found = st.routes.borrow().iter().find(|d| d.takes(&path)).map(|d| d.not_found);
    match found { Some(false) => 200, _ => 404 }
}

/// Shows the first `<Route>` that matches the location; its view is built again only when the matched route changes
#[component]
pub fn Routes(children: Children) -> R<Value> {
    let defs: Vec<RouteDef> = {
        let v = untrack(|| children(), None)?;
        let parts = if v.is::<lazuli::port::Array<Value>>() { v.get::<lazuli::port::Array<Value>>() } else { let a = lazuli::port::Array::new(); a.push(v); a };
        (0..parts.len()).filter_map(|i| parts.get(i)).filter(|p| p.is::<RouteDef>()).map(|p| p.get::<RouteDef>()).collect()
    };
    let st = state();
    *st.patterns.borrow_mut() = defs.iter().map(|d| (d.path.clone(), d.not_found)).collect();
    *st.routes.borrow_mut() = defs.clone();
    let loc = st.location;
    let routes = defs.clone();
    // which route takes the path, and whether it shows its view: index * 2 + 1 for the view, + 0 for its fallback (-1:
    // none), so moving between paths of one route keeps its view; a route's condition is read here, so it is followed
    let which = createMemo(Func::from_rc(Rc::new(move |_: Option<Value>| {
        let path = loc.get();
        Ok(Value::with_eq(routes.iter().position(|d| d.takes(&path)).map_or(-1, |i| i as i64 * 2 + routes[i].on() as i64)))
    })), None)?;
    let shown = createMemo(Func::from_rc(Rc::new(move |_: Option<Value>| {
        let w = which.get()?.get::<i64>();
        let def = (w >= 0).then(|| (defs[(w / 2) as usize].clone(), w % 2 == 1));
        untrack(move || match def { Some((d, true)) => (d.view)(), Some((d, false)) => (d.fallback.expect("a route shows its fallback only when it has one"))(), None => Ok(Value::undefined()) }, None)
    })), None)?;
    Ok(Value::new::<Accessor>(Func::from_rc(Rc::new(move || shown.get()))))
}

/// A link: a real `<a href>`, whose click navigates in the app (no page load)
#[component]
pub fn A(href: String, #[prop(optional)] class: Option<String>, children: Children) -> R<Value> {
    let to = href.clone();
    view! {
        <a href={href} class={class} on:click={move |e| { e.prevent_default(); navigate(&to) }}>{children}</a>
    }
}

#[cfg(limonite)]
mod history {
    #![allow(improper_ctypes)]
    use lazuli::port::web::{value_to_js, Js};
    use lazuli::{Func, Value};
    use std::rc::Rc;
    unsafe extern "C" {
        #[link_name = "js:= globalThis.location.pathname + globalThis.location.search + globalThis.location.hash"] fn path_now() -> String;
        #[link_name = "js:= (globalThis.history.pushState(null, \"\", $0), undefined)"] fn push_state(p: Js);
        #[link_name = "js:= (globalThis.history.back(), undefined)"] fn back_();
        #[link_name = "js:= (globalThis.history.forward(), undefined)"] fn forward_();
        #[link_name = "js:= (globalThis.addEventListener(\"popstate\", $0), undefined)"] fn on_popstate(f: Js);
    }
    pub fn current() -> String { unsafe { path_now() } }
    /// (the page's path is the browser's: a server sets it, not the page)
    pub fn reset(_path: &str) {}
    pub fn push(path: &str) { unsafe { push_state(value_to_js(&Value::with_eq(path.to_string()))) } }
    pub fn back() { unsafe { back_() } }
    pub fn forward() { unsafe { forward_() } }
    /// back and forward (the browser's buttons, `back()`): the new path
    pub fn on_change(f: impl Fn(String) + 'static) {
        let h = Value::function(Func::from_rc(Rc::new(move |_this: &Value, _args: &[Value]| { f(current()); Ok(Value::undefined()) })));
        unsafe { on_popstate(value_to_js(&h)) }
    }
}
#[cfg(not(limonite))]
mod history {
    use std::cell::RefCell;
    /// the in-app history: the paths visited, and where in them the app is
    struct H { stack: Vec<String>, at: usize, on_change: Option<Box<dyn Fn(String)>> }
    thread_local! { static H_: RefCell<H> = RefCell::new(H { stack: vec!["/".into()], at: 0, on_change: None }); }
    pub fn current() -> String { H_.with(|h| { let h = h.borrow(); h.stack[h.at].clone() }) }
    pub fn reset(path: &str) { H_.with(|h| { let mut h = h.borrow_mut(); h.stack = vec![path.into()]; h.at = 0; }) }
    pub fn push(path: &str) { H_.with(|h| { let mut h = h.borrow_mut(); let at = h.at; h.stack.truncate(at + 1); h.stack.push(path.into()); h.at += 1; }) }
    fn go(d: isize) {
        let path = H_.with(|h| { let mut h = h.borrow_mut(); let n = h.at as isize + d; if n < 0 || n as usize >= h.stack.len() { return None } h.at = n as usize; Some(h.stack[h.at].clone()) });
        if let Some(p) = path { H_.with(|h| if let Some(f) = &h.borrow().on_change { f(p) }) }
    }
    pub fn back() { go(-1) }
    pub fn forward() { go(1) }
    pub fn on_change(f: impl Fn(String) + 'static) { H_.with(|h| h.borrow_mut().on_change = Some(Box::new(f))) }
}
