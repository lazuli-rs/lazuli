//! Port of `src/routers/scrollRestoration.ts` (Solid Router 2.0.1): explicit scroll restoration for back/forward
//! navigation in the browser. The browser's native same-document heuristic is unreliable for suspense-driven
//! rendering: if the destination route forces a layout while the document is still short, the saved offset for the
//! previous entry is clamped and lost (#577).
//!
//! Positions are captured continuously from the scroll event, keyed by the `_depth` the router stamps on every
//! history entry, and persist to `sessionStorage` on `pagehide`. Restoration is a single scroll once the traversal
//! settles. A server-rendered document load is left to the browser's own restore (the entry is handed back, `auto`,
//! whenever its document may unload); see the TS for the browser behaviors this works around.
//!
//! It is the browser's: natively there is no browser history or page scroll, and asking for it says so (a native
//! app's history is in-app, phase 4's platform adapters).
use super::history::RouterHistory;
use lazuli::signals::core::R;
use std::rc::Rc;

/// `ScrollRestoration`: what the router and the history wrapper call
#[derive(Clone)]
pub struct ScrollRestoration {
    /// When the adapter notifies a traversal: mark the target and restore once the transition carrying it settles.
    pub onPop: Rc<dyn Fn() -> R<()>>,
    /// The initial page settled: restore a reload/back_forward arrival.
    pub settled: Rc<dyn Fn()>,
    /// Before a client navigation writes history: the entry it creates copies the current mode.
    pub beforeWrite: Rc<dyn Fn()>,
    /// After a push: forward entries died, and this depth may be reused.
    pub onPush: Rc<dyn Fn()>,
    pub create: Rc<dyn Fn() -> R<()>>,
}

/// `createScrollRestoration(hydrating?)` (natively: there is no browser to restore scroll in)
#[cfg(not(limonite))]
pub fn createScrollRestoration(_hydrating: bool) -> R<ScrollRestoration> {
    Err(port::Thrown::new(port::TypeError("lazuli-router: scroll restoration is the browser's (its history and page scroll), and a native build has no browser: leave `scrollRestoration` unset".into())))
}

#[cfg(limonite)]
pub use web::createScrollRestoration;

#[cfg(limonite)]
mod web {
    #![allow(improper_ctypes)]
    use super::super::history::{browser, saveCurrentDepth};
    use super::ScrollRestoration;
    use lazuli::signals::core::core::runWithOwner;
    use lazuli::signals::core::R;
    use lazuli::signals::signals::{onCleanup, onSettled};
    use port::{clear_timeout, set_timeout, Func, Map, Timeout, Value};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    unsafe extern "C" {
        #[link_name = "js:= globalThis.history.scrollRestoration"] fn mode_() -> String;
        #[link_name = "js:= (globalThis.history.scrollRestoration = $0, undefined)"] fn set_mode_(m: &str);
        // (`sessionStorage` can throw: a blocked one reads as empty, and a write that fails is dropped, as the TS's
        // try/catch; a record crosses as `k=v,k=v`)
        #[link_name = "js:= (() => { try { const o = JSON.parse(sessionStorage.getItem($0)) || {}; return Object.entries(o).map(([k, v]) => k + \"=\" + v).join(\",\"); } catch { return \"\"; } })()"] fn read_(key: &str) -> String;
        #[link_name = "js:= (() => { try { sessionStorage.setItem($0, $1); } catch {} })()"] fn write_(key: &str, json: &str);
        #[link_name = "js:= globalThis.scrollY"] fn scroll_y_() -> f64;
        #[link_name = "js:= (globalThis.scrollTo(0, $0), undefined)"] fn scroll_to_(y: f64);
        #[link_name = "js:= document.readyState === \"complete\""] fn complete_() -> bool;
        #[link_name = "js:= ((n) => n ? n.type : \"\")((performance.getEntriesByType ? performance.getEntriesByType(\"navigation\") : [])[0])"] fn nav_type_() -> String;
        #[link_name = "js:= !!$0.persisted"] fn persisted_(e: port::web::Js) -> bool;
    }

    const STORAGE_KEY: &str = "solid-router:scroll";
    const AUTO_KEY: &str = "solid-router:scroll-auto";

    /// a depth as JS writes it as a key (`String(d)`)
    fn key(d: f64) -> String { format!("{d}") }
    fn read(k: &str) -> Map<String, f64> {
        let m = Map::new();
        for e in unsafe { read_(k) }.split(',').filter(|e| !e.is_empty()) {
            if let Some((k, v)) = e.split_once('=') { if let Ok(v) = v.parse::<f64>() { m.set(k.to_string(), v) } }
        }
        m
    }
    fn write(k: &str, m: &Map<String, f64>) {
        let mut parts = vec![];
        // (the keys are depths, as JS writes them: `"3":120`)
        m.for_each(|k, v| parts.push(format!("\"{}\":{}", k.replace('\\', "\\\\").replace('"', "\\\""), v)));
        unsafe { write_(k, &format!("{{{}}}", parts.join(","))) }
    }
    fn bind(t: &str, f: impl Fn(&[Value]) + 'static) -> Value {
        browser::bind(t, &Value::function(Func::from_rc(Rc::new(move |_this: &Value, args: &[Value]| { f(args); Ok(Value::undefined()) }))))
    }

    /// `createScrollRestoration(hydrating?)`
    pub fn createScrollRestoration(hydrating: bool) -> R<ScrollRestoration> {
        // the current entry needs its depth stamp for captures to have a key, even if something replaced
        // history.state after the adapter stamped it
        saveCurrentDepth();
        let depth = browser::depth;
        let positions = read(STORAGE_KEY);
        let handedBack = read(AUTO_KEY);

        let manual = { let hb = handedBack.clone(); Rc::new(move || {
            unsafe { set_mode_("manual") }
            if let Some(d) = depth() { hb.delete(&key(d)); }
        }) };
        let d = depth();
        let deferred = Rc::new(Cell::new(hydrating && (unsafe { mode_() } == "auto" || d.is_some_and(|d| handedBack.has(&key(d))))));
        if !deferred.get() { manual() }
        let claim = { let (df, m) = (deferred.clone(), manual.clone()); Rc::new(move || {
            if !df.get() { return }
            df.set(false);
            m();
        }) };
        let timer: Rc<RefCell<Option<Timeout>>> = Rc::new(RefCell::new(None));
        let programmatic = Rc::new(Cell::new(false));
        let pending: Rc<Cell<Option<f64>>> = Rc::new(Cell::new(None));

        let unbind: Rc<RefCell<Vec<Value>>> = Rc::new(RefCell::new(vec![]));
        {
            let (ps, pr, pe) = (positions.clone(), programmatic.clone(), pending.clone());
            let (ps2, hb2) = (positions.clone(), handedBack.clone());
            let m2 = manual.clone();
            let (df, t, c) = (deferred.clone(), timer.clone(), claim.clone());
            let mut u = unbind.borrow_mut();
            u.push(bind("scroll", move |_| {
                if let Some(d) = depth() { ps.set(key(d), unsafe { scroll_y_() }) }
                // the user took over: a pending restore would yank them
                if !pr.get() { pe.set(None) }
            }));
            u.push(bind("pagehide", move |_| {
                unsafe { set_mode_("auto") }
                if let Some(d) = depth() { hb2.set(key(d), 1.0) }
                write(STORAGE_KEY, &ps2);
                write(AUTO_KEY, &hb2);
            }));
            u.push(bind("pageshow", move |args| {
                if args.first().is_some_and(|e| unsafe { persisted_(port::web::value_to_js(e)) }) { m2() }
            }));
            u.push(bind("load", move |_| {
                if df.get() { let c = c.clone(); *t.borrow_mut() = Some(set_timeout(move || c(), 0.0)) }
            }));
        }

        let restore = { let (ps, pr, pe) = (positions.clone(), programmatic.clone(), pending.clone()); Rc::new(move || {
            let Some(p) = pe.get() else { return };
            pe.set(None);
            let Some(y) = ps.get(&key(p)) else { return };
            // flagged so the resulting scroll event is not mistaken for the user taking over (which cancels a
            // pending restore)
            pr.set(true);
            unsafe { scroll_to_(y) }
            pr.set(false);
        }) };

        let (c1, pe1, r1) = (claim.clone(), pending.clone(), restore.clone());
        let (ps3, hb3) = (positions.clone(), handedBack.clone());
        let (df4, c4, pe4) = (deferred.clone(), claim.clone(), pending.clone());
        let r2 = restore.clone();
        Ok(ScrollRestoration {
            onPop: Rc::new(move || {
                c1();
                pe1.set(depth());
                let r = r1.clone();
                runWithOwner(None, || onSettled(Func::from_rc(Rc::new(move || { r(); Ok(None) }))))?;
                Ok(())
            }),
            settled: Rc::new(move || r2()),
            beforeWrite: claim.clone(),
            onPush: Rc::new(move || {
                if let Some(d) = depth() {
                    for m in [&ps3, &hb3] {
                        let mut dead = vec![];
                        m.for_each(|k, _| if k.parse::<f64>().is_ok_and(|k| k >= d) { dead.push(k) });
                        for k in dead { m.delete(&k); }
                    }
                }
            }),
            create: Rc::new(move || {
                let (u, t) = (unbind.clone(), timer.clone());
                onCleanup(Func::from_rc(Rc::new(move || {
                    for f in u.borrow().iter() { let _ = f.call(&Value::undefined(), &[]); }
                    if let Some(t) = t.borrow_mut().take() { clear_timeout(&t) }
                    Ok(())
                })))?;
                // reload/back_forward document loads land on an existing entry (a fresh navigation starts a new one
                // and belongs at the top); the router calls `settled` once the initial page has; a deferred arrival
                // is the browser's
                if df4.get() {
                    if unsafe { complete_() } { c4() }
                    return Ok(());
                }
                let t = unsafe { nav_type_() };
                if !t.is_empty() && t != "navigate" { pe4.set(depth()) }
                Ok(())
            }),
        })
    }
}

/// `withScrollRestoration(history, restoration)`: threads restoration through a history adapter: pushes prune dead
/// forward entries, and adapter notifications (unblocked pops) mark the traversal target. Notification runs after the
/// adapter's depth bookkeeping, so the marked depth is the entry being restored to.
pub fn withScrollRestoration(history: RouterHistory, restoration: ScrollRestoration) -> RouterHistory {
    use crate::types::{HistoryNotify, HistoryValue, LocationChange};
    use port::Func;
    let (set, r1) = (history.set.clone(), restoration.clone());
    let init = history.init.clone().map(|init| {
        let r2 = restoration.clone();
        let f: Func<dyn Fn(HistoryNotify) -> R<Func<dyn Fn() -> R<()>>>> = Func::from_rc(Rc::new(move |notify: HistoryNotify| {
            let r3 = r2.clone();
            let n: HistoryNotify = Func::from_rc(Rc::new(move |value: Option<HistoryValue>| { (r3.onPop)()?; notify(value) }));
            init(n)
        }));
        f
    });
    RouterHistory {
        set: Func::from_rc(Rc::new(move |next: &LocationChange| {
            (r1.beforeWrite)();
            set(next)?;
            if !next.replace.unwrap_or(false) { (r1.onPush)() }
            Ok(())
        })),
        init,
        ..history
    }
}
