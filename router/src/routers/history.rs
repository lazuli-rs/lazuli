//! Port of `src/routers/history.ts` (Solid Router 2.0.1): the history adapters.
//!
//! `browserHistory` and `hashHistory` are the browser's history: on the web each call to `window.history`,
//! `location` and the page's events is the browser's own (`browser`, below). Natively there is no browser, and they
//! say so where they are made: a native app uses `memoryHistory`, or its platform's adapter (PORTING.md, phase 4).
//! Scrolling to a `#hash` is the page's on the web; natively it is the renderer's, through [`set_scroller`].
use crate::types::{HistoryNotify, HistoryValue, LocationChange, RouterUtilsPartial};
#[cfg(limonite)]
use crate::types::{BeforeLeaveSlot, NavigateOptions, NavigateTo};
use lazuli::signals::core::R;
use port::{set_timeout, Func, RegExp};
#[cfg(not(limonite))]
use port::{Thrown, TypeError};
#[cfg(limonite)]
use port::{decode_uri_component, Value};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// `RouterHistory`: the source of truth for the current URL and how navigations write back to it
#[derive(Clone)]
pub struct RouterHistory {
    pub get: Func<dyn Fn() -> R<HistoryValue>>,
    pub set: Func<dyn Fn(&LocationChange) -> R<()>>,
    /// `init?(notify)`: listens for changes from outside (the browser's back and forward), and the function that stops
    pub init: Option<Func<dyn Fn(HistoryNotify) -> R<Func<dyn Fn() -> R<()>>>>>,
    pub utils: Option<RouterUtilsPartial>,
}

/// What scrolls to a `#hash` natively: a renderer that can installs it (`(hash, fallbackTop)`)
pub type Scroller = Rc<dyn Fn(&str, bool)>;
port::thread_local! { static SCROLLER: RefCell<Option<Scroller>> = const { RefCell::new(None) }; }
/// (natively) what scrolls the page to a `#hash` (with `fallbackTop`, to the top when no element has that id)
pub fn set_scroller(f: Scroller) { SCROLLER.with(|s| *s.borrow_mut() = Some(f)) }

#[cfg(not(limonite))]
fn noBrowser(what: &str) -> Thrown {
    Thrown::new(TypeError(format!("lazuli-router: {what} is the browser's history, and a native build has no browser: use memoryHistory() (or the platform's history)")))
}

/// The browser: `window.history`, `location`, the page's events and scrolling (the web build only)
#[cfg(limonite)]
pub(crate) mod browser {
    #![allow(improper_ctypes)]
    use port::web::{value_from_js, value_to_js, Js};
    use port::Value;
    unsafe extern "C" {
        #[link_name = "js:= globalThis.history.state"] fn state_() -> Js;
        #[link_name = "js:= globalThis.history.length"] fn length_() -> f64;
        #[link_name = "js:= ((s) => s == null || s._depth == null ? NaN : s._depth)(globalThis.history.state)"] fn depth_() -> f64;
        #[link_name = "js:= (globalThis.history.replaceState({ ...globalThis.history.state, _depth: $0 }, \"\"), undefined)"] fn stamp_(d: f64);
        #[link_name = "js:= (globalThis.history.replaceState({ ...$0, _depth: globalThis.history.state && globalThis.history.state._depth }, \"\", $1), undefined)"] fn replace_(state: Js, url: &str);
        #[link_name = "js:= (globalThis.history.pushState({ ...$0, _depth: $1 }, \"\", $2), undefined)"] fn push_(state: Js, depth: f64, url: &str);
        #[link_name = "js:= (globalThis.history.go($0), undefined)"] fn go_(d: f64);
        #[link_name = "js:= globalThis.location.pathname + globalThis.location.search + globalThis.location.hash"] fn path_() -> String;
        #[link_name = "js:= globalThis.location.hash"] fn hash_() -> String;
        #[link_name = "js:= ((s) => !!(s && s._depth && Object.keys(s).length === 1))(globalThis.history.state)"] fn depth_only_() -> bool;
        #[link_name = "js:= ((t, f) => (globalThis.addEventListener(t, f), () => globalThis.removeEventListener(t, f)))($0, $1)"] fn bind_(t: &str, f: Js) -> Js;
        #[link_name = "js:= ((hash, top) => { const el = hash && document.getElementById(hash); if (el) el.scrollIntoView(); else if (top) window.scrollTo(0, 0); })($0, $1)"] fn scroll_(hash: &str, top: bool);
    }
    pub fn state() -> Value { value_from_js(unsafe { state_() }) }
    pub fn length() -> f64 { unsafe { length_() } }
    /// `history.state?._depth`
    pub fn depth() -> Option<f64> { let d = unsafe { depth_() }; if d.is_nan() { None } else { Some(d) } }
    /// `history.replaceState({ ...history.state, _depth: d }, "")`
    pub fn stamp(d: f64) { unsafe { stamp_(d) } }
    /// `history.replaceState(keepDepth(state), "", url)`
    pub fn replace(state: &Value, url: &str) { unsafe { replace_(value_to_js(state), url) } }
    /// `history.pushState({ ...state, _depth: depth }, "", url)`
    pub fn push(state: &Value, depth: f64, url: &str) { unsafe { push_(value_to_js(state), depth, url) } }
    pub fn go(d: f64) { unsafe { go_(d) } }
    pub fn path() -> String { unsafe { path_() } }
    pub fn hash() -> String { unsafe { hash_() } }
    /// whether `history.state` holds the depth stamp alone
    pub fn depth_only() -> bool { unsafe { depth_only_() } }
    /// `bindEvent(window, type, handler)`: and the function that unbinds it
    pub fn bind(t: &str, handler: &Value) -> Value { value_from_js(unsafe { bind_(t, value_to_js(handler)) }) }
    pub fn scroll(hash: &str, top: bool) { unsafe { scroll_(hash, top) } }
}

// Depth stamping supports blocking browser-initiated navigation (back/forward) for `useBeforeLeave`. It stays
// always-on (a couple of history.state writes) so blocking stays exact no matter when the first guard subscribes,
// while the guard machinery itself lives behind the lazy `beforeLeave` slot.

port::thread_local! { static depth: Cell<Option<f64>> = const { Cell::new(None) }; }

/// `saveCurrentDepth()`
#[cfg(limonite)]
pub fn saveCurrentDepth() {
    let mut d = browser::depth();
    if d.is_none() {
        // an entry the router didn't push (e.g. a `#anchor` jump) sits one above the last known one; `length` only
        // counts once nothing is known (#694)
        let n = match depth.with(|x| x.get()) { None => browser::length() - 1.0, Some(x) => x + 1.0 };
        d = Some(n);
        browser::stamp(n);
    }
    depth.with(|x| x.set(browser::depth().or(d)));
}
/// `saveCurrentDepth()` (natively there is no browser history to stamp)
#[cfg(not(limonite))]
pub fn saveCurrentDepth() {}

// A pushed entry sits one above the current one. Stamp it from `depth`, not `history.length`: once the browser's
// session history is full (50 entries in Chromium and Firefox) a push drops the oldest entry and `length` stays the
// same, so `length - 1` would give every new entry the depth of the one below.
#[cfg(limonite)]
fn nextDepth() -> f64 { depth.with(|x| x.get()).unwrap_or_else(|| browser::length() - 1.0) + 1.0 }

/// `notifyIfNotBlocked(notify, block)`: the history event's handler
#[cfg(limonite)]
fn notifyIfNotBlocked(notify: HistoryNotify, block: Rc<dyn Fn(Option<f64>) -> R<bool>>) -> Value {
    let ignore = Rc::new(Cell::new(false));
    Value::function(Func::from_rc(Rc::new(move |_: &Value, _: &[Value]| {
        let prevDepth = depth.with(|x| x.get());
        saveCurrentDepth();
        let delta = prevDepth.map(|p| depth.with(|x| x.get()).unwrap_or(p) - p);
        if ignore.get() {
            ignore.set(false);
            return Ok(Value::undefined());
        }
        if delta.is_some_and(|d| d != 0.0) && block(delta)? {
            ignore.set(true);
            browser::go(-delta.unwrap_or(0.0));
        } else {
            notify(None)?;
        }
        Ok(Value::undefined())
    })))
}

/// `scrollToHash(hash, fallbackTop?)`
fn scrollToHash(hash: &str, fallbackTop: bool) {
    #[cfg(limonite)]
    browser::scroll(hash, fallbackTop);
    #[cfg(not(limonite))]
    if let Some(s) = SCROLLER.with(|s| s.borrow().clone()) { s(hash, fallbackTop) }
}

/// `bindEvent(window, type, handler)` as an `init` result
#[cfg(limonite)]
fn unbinder(unbind: Value) -> Func<dyn Fn() -> R<()>> {
    Func::from_rc(Rc::new(move || unbind.call(&Value::undefined(), &[]).map(|_| ())))
}

/// `browserHistory()`
pub fn browserHistory() -> R<RouterHistory> {
    #[cfg(not(limonite))]
    { Err(noBrowser("browserHistory()")) }
    #[cfg(limonite)]
    {
        let getSource = || LocationChange { value: browser::path(), state: if browser::depth_only() { None } else { Some(browser::state()) }, ..Default::default() };
        let beforeLeave: BeforeLeaveSlot = Rc::new(RefCell::new(None));
        if !crate::utils::isServer() { saveCurrentDepth() }
        let slot = beforeLeave.clone();
        Ok(RouterHistory {
            get: Func::from_rc(Rc::new(move || Ok(HistoryValue::Change(getSource())))),
            set: Func::from_rc(Rc::new(|next: &LocationChange| {
                let state = next.state.clone().unwrap_or_else(Value::undefined);
                if next.replace == Some(true) { browser::replace(&state, &next.value) } else { browser::push(&state, nextDepth(), &next.value) }
                let hash = browser::hash();
                scrollToHash(&decode_uri_component(hash.get(1..).unwrap_or(""))?, next.scroll == Some(true));
                saveCurrentDepth();
                Ok(())
            })),
            init: Some(Func::from_rc(Rc::new(move |notify: HistoryNotify| {
                let slot = slot.clone();
                let block = Rc::new(move |delta: Option<f64>| -> R<bool> {
                    let Some(guard) = slot.borrow().clone() else { return Ok(false) };
                    match delta {
                        Some(d) if d != 0.0 => Ok(!guard.confirm(NavigateTo::Delta(d), None)?),
                        _ => {
                            let s = getSource();
                            Ok(!guard.confirm(NavigateTo::Path(s.value), Some(NavigateOptions { state: s.state, ..Default::default() }))?)
                        }
                    }
                });
                Ok(unbinder(browser::bind("popstate", &notifyIfNotBlocked(notify, block))))
            }))),
            utils: Some(RouterUtilsPartial { go: Some(Func::from_rc(Rc::new(|d| { browser::go(d); Ok(()) }))), beforeLeave: Some(beforeLeave), ..Default::default() }),
        })
    }
}

/// `hashParser(str)`
pub fn hashParser(s: &str) -> R<String> {
    port::thread_local! { static TO_HASH: RegExp = RegExp::new("^.*?#", "").expect("history.rs: hashParser's expression"); }
    let to = TO_HASH.with(|re| re.replace(s, ""));
    // Hash-only hrefs like `#foo` from plain anchors will come in as `/#foo` whereas a link to `/foo` will be
    // `/#/foo`. Check if the to starts with a `/` and if not append it as a hash to the current path so we can handle
    // these in-page anchors correctly.
    if !to.starts_with('/') {
        #[cfg(not(limonite))]
        return Err(noBrowser("hashParser() of an in-page anchor"));
        #[cfg(limonite)]
        {
            // (`window.location.hash.split("#", 2)`: the part after the first `#`, up to a second)
            let hash = browser::hash();
            let path = hash.split('#').nth(1).filter(|p| !p.is_empty()).unwrap_or("/");
            return Ok(format!("{path}#{to}"));
        }
    }
    Ok(to)
}

/// `hashHistory()`
pub fn hashHistory() -> R<RouterHistory> {
    #[cfg(not(limonite))]
    { Err(noBrowser("hashHistory()")) }
    #[cfg(limonite)]
    {
        let getSource = || browser::hash().get(1..).unwrap_or("").to_string();
        let beforeLeave: BeforeLeaveSlot = Rc::new(RefCell::new(None));
        if !crate::utils::isServer() { saveCurrentDepth() }
        let slot = beforeLeave.clone();
        Ok(RouterHistory {
            get: Func::from_rc(Rc::new(move || Ok(HistoryValue::Path(getSource())))),
            set: Func::from_rc(Rc::new(|next: &LocationChange| {
                let state = next.state.clone().unwrap_or_else(Value::undefined);
                let url = format!("#{}", next.value);
                if next.replace == Some(true) { browser::replace(&state, &url) } else { browser::push(&state, nextDepth(), &url) }
                let hash = next.value.find('#').map(|i| next.value[i + 1..].to_string()).unwrap_or_default();
                scrollToHash(&hash, next.scroll == Some(true));
                saveCurrentDepth();
                Ok(())
            })),
            init: Some(Func::from_rc(Rc::new(move |notify: HistoryNotify| {
                let slot = slot.clone();
                let block = Rc::new(move |delta: Option<f64>| -> R<bool> {
                    let Some(guard) = slot.borrow().clone() else { return Ok(false) };
                    let to = match delta { Some(d) if d < 0.0 => NavigateTo::Delta(d), _ => NavigateTo::Path(getSource()) };
                    Ok(!guard.confirm(to, None)?)
                });
                Ok(unbinder(browser::bind("hashchange", &notifyIfNotBlocked(notify, block))))
            }))),
            utils: Some(RouterUtilsPartial {
                go: Some(Func::from_rc(Rc::new(|d| { browser::go(d); Ok(()) }))),
                renderPath: Some(Func::from_rc(Rc::new(|path: &str| format!("#{path}")))),
                parsePath: Some(Func::from_rc(Rc::new(hashParser))),
                beforeLeave: Some(beforeLeave),
            }),
        })
    }
}

/// `MemoryHistoryAdapter`: a history of its own (tests, native apps), with `go`, `back`, `forward` and `listen`
#[derive(Clone)]
pub struct MemoryHistoryAdapter {
    pub history: RouterHistory,
    pub go: Func<dyn Fn(f64) -> R<()>>,
    pub back: Func<dyn Fn() -> R<()>>,
    pub forward: Func<dyn Fn() -> R<()>>,
    /// `listen(listener)`: and the function that stops it
    pub listen: Func<dyn Fn(Func<dyn Fn(&str) -> R<()>>) -> Func<dyn Fn() -> R<()>>>,
    /// (Lazuli's) whether there is an entry before this one: what Android's back button asks
    pub canGoBack: Func<dyn Fn() -> bool>,
}

/// `memoryHistory(initial = "/")`
pub fn memoryHistory(initial: &str) -> MemoryHistoryAdapter {
    struct M { entries: Vec<String>, index: usize, listeners: Vec<Func<dyn Fn(&str) -> R<()>>> }
    let m = Rc::new(RefCell::new(M { entries: vec![initial.to_string()], index: 0, listeners: vec![] }));
    let notify = |m: &Rc<RefCell<M>>, value: &str| -> R<()> {
        let ls = m.borrow().listeners.clone();
        for l in ls { l(value)? }
        Ok(())
    };

    let mm = m.clone();
    let go: Func<dyn Fn(f64) -> R<()>> = Func::from_rc(Rc::new(move |n: f64| {
        // https://github.com/remix-run/react-router/blob/682810ca929d0e3c64a76f8d6e465196b7a2ac58/packages/router/history.ts#L245
        let value = {
            let mut s = mm.borrow_mut();
            let last = s.entries.len() as f64 - 1.0;
            s.index = (s.index as f64 + n).min(last).max(0.0) as usize;
            s.entries[s.index].clone()
        };
        notify(&mm, &value)
    }));

    let mm = m.clone();
    let listen: Func<dyn Fn(Func<dyn Fn(&str) -> R<()>>) -> Func<dyn Fn() -> R<()>>> = Func::from_rc(Rc::new(move |listener: Func<dyn Fn(&str) -> R<()>>| {
        mm.borrow_mut().listeners.push(listener.clone());
        let mm = mm.clone();
        Func::from_rc(Rc::new(move || {
            let mut s = mm.borrow_mut();
            // (`listeners.splice(listeners.indexOf(listener), 1)`: -1, not there, takes the last)
            let i = s.listeners.iter().position(|l| l.same(&listener)).unwrap_or(s.listeners.len().saturating_sub(1));
            if i < s.listeners.len() { s.listeners.remove(i); }
            Ok(())
        }))
    }));

    let (mg, ms) = (m.clone(), m.clone());
    let history = RouterHistory {
        get: Func::from_rc(Rc::new(move || { let s = mg.borrow(); Ok(HistoryValue::Path(s.entries[s.index].clone())) })),
        set: Func::from_rc(Rc::new(move |next: &LocationChange| {
            let value = next.value.clone();
            {
                let mut s = ms.borrow_mut();
                if next.replace == Some(true) {
                    let i = s.index;
                    s.entries[i] = value.clone();
                } else {
                    let i = s.index + 1;
                    s.entries.truncate(i);
                    s.entries.push(value.clone());
                    s.index += 1;
                }
            }
            notify(&ms, &value)?;
            let scroll = next.scroll == Some(true);
            set_timeout(move || if scroll { scrollToHash(value.split('#').nth(1).unwrap_or(""), true) }, 0.0);
            Ok(())
        })),
        init: {
            let listen = listen.clone();
            Some(Func::from_rc(Rc::new(move |notify: HistoryNotify| {
                let stop = listen(Func::from_rc(Rc::new(move |v: &str| notify(Some(HistoryValue::Path(v.to_string()))))));
                Ok(stop)
            })))
        },
        utils: Some(RouterUtilsPartial { go: Some(go.clone()), ..Default::default() }),
    };
    let (gb, gf, mc) = (go.clone(), go.clone(), m.clone());
    MemoryHistoryAdapter {
        history,
        go,
        back: Func::from_rc(Rc::new(move || gb(-1.0))),
        forward: Func::from_rc(Rc::new(move || gf(1.0))),
        listen,
        canGoBack: Func::from_rc(Rc::new(move || mc.borrow().index > 0)),
    }
}
