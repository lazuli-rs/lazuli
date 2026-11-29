//! Port of `src/preload.ts` (Solid Router 2.0.1): link preload strategies for the router's `preloadLinks`. They
//! listen through the renderer's root events and ask it what the TS asks the page (an element in view, the page
//! loaded, idle time, data saving: `lazuli_universal::claims::RootEvents`), so they work wherever a renderer answers.
use crate::data::events::setLinkPreloader;
use crate::preloadRoute::preloadRoute;
use crate::types::{LinkPreload, LinkPreloadContext};
use lazuli::signals::core::owner::getOwner;
use lazuli::signals::core::R;
use lazuli::signals::signals::onCleanup;
use lazuli::universal::claims::{registerElementClaim, root_events, Element, RootEvent, RootEvents, ViewportObserver};
use port::{clear_timeout, set_timeout, Func, Map, Thrown, Timeout, TypeError, Value, WeakSet};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// A throw out of a timer or an idle callback has no caller: JS reports it as uncaught. Same here.
fn reportUncaught(e: Thrown) -> ! { panic!("uncaught (in a preload timer): {e:?}") }

fn events() -> R<Rc<dyn RootEvents>> {
    root_events().ok_or_else(|| Thrown::new(TypeError("lazuli-router: this renderer delivers no root events, so links cannot preload (lazuli_universal::claims::set_root_events)".into())))
}
fn installPreloader() { setLinkPreloader(Some(Rc::new(preloadRoute))) }
fn cleanup(f: impl Fn() + 'static) -> R<()> { onCleanup(Func::from_rc(Rc::new(move || { f(); Ok(()) })))?; Ok(()) }

/// Anchors as the renderer claims them: at creation and again on `href` writes. `disarm` runs when the creating
/// owner is disposed. Whether a link is opted in, and where it points, is read when it preloads.
fn claimAnchors(arm: Rc<dyn Fn(&Element) -> R<()>>, disarm: Rc<dyn Fn(&Element)>) -> R<()> {
    let seen: WeakSet<Value> = WeakSet::new();
    installPreloader();
    let stop = registerElementClaim(Rc::new(move |node: &Element| {
        if node.tag() != "a" { return Ok(()) }
        arm(node)?;
        // a re-claim runs under the owner writing `href`, not the anchor's
        if seen.has(&node.node) { return Ok(()) }
        seen.add(node.node.clone());
        if getOwner().is_some() {
            let (d, n) = (disarm.clone(), node.clone());
            cleanup(move || d(&n))?;
        }
        Ok(())
    }));
    onCleanup(stop)?;
    Ok(())
}

/// requests made before the page is idle run together once it is
fn whenIdle(events: Rc<dyn RootEvents>, f: Rc<dyn Fn() -> R<()>>) -> Rc<dyn Fn()> {
    let scheduled = Rc::new(Cell::new(false));
    Rc::new(move || {
        if scheduled.get() { return }
        scheduled.set(true);
        let (s, f) = (scheduled.clone(), f.clone());
        events.when_idle(Box::new(move || { s.set(false); if let Err(e) = f() { reportUncaught(e) } }));
    })
}

/// Preloads an ambient strategy's anchor: one that names the strategy in its `preload` attribute, or with `all` any
/// but `preload="false"`. Skipped when the user asked to save data or the connection is 2g.
fn ambientPreload(ctx: &LinkPreloadContext, events: Rc<dyn RootEvents>, name: &'static str, all: bool, data: bool) -> Rc<dyn Fn(&Element) -> R<()>> {
    let ctx = ctx.clone();
    Rc::new(move |a: &Element| {
        let value = a.getAttribute("preload");
        let opted = value.as_deref() == Some(name) || (all && value.as_deref() != Some("false"));
        if !opted || events.save_data() { return Ok(()) }
        match (ctx.url)(a) { Some(href) => (ctx.preload)(&href, data), None => Ok(()) }
    })
}

/// `intentPreload({ delay, data })`: options
#[derive(Clone, Copy)]
pub struct IntentOptions { pub delay: f64, pub data: bool }
impl Default for IntentOptions { fn default() -> Self { IntentOptions { delay: 20.0, data: true } } }

/// Preload a link when the pointer rests on it for `delay` ms (default 20), when it takes focus, and on touchstart,
/// once per link: a link that already preloaded (by any of these) does not preload again until the pointer or focus
/// moves elsewhere, and a focus or touch cancels a pending hover preload. These listeners do not check modifier keys
/// or `defaultPrevented`; clicks still do. Warms route code and, unless `data` is false (default true), runs the
/// matched routes' `preload` functions.
pub fn intentPreload(IntentOptions { delay, data }: IntentOptions) -> LinkPreload {
    Func::from_rc(Rc::new(move |ctx: &LinkPreloadContext| {
        let events = events()?;
        let timeout: Rc<RefCell<Option<Timeout>>> = Rc::new(RefCell::new(None));
        let lastElement: Rc<RefCell<Option<Value>>> = Rc::new(RefCell::new(None));
        installPreloader();
        let clear = { let t = timeout.clone(); move || { if let Some(t) = t.borrow_mut().take() { clear_timeout(&t) } } };
        let onIntent = |r#move: bool| {
            let (ctx, timeout, last, clear) = (ctx.clone(), timeout.clone(), lastElement.clone(), clear.clone());
            Rc::new(move |evt: &dyn RootEvent| -> R<()> {
                // clear before resolving: a throw must not leave the rest timer armed
                if r#move { clear() }
                let link = (ctx.anchor)(evt).filter(|(a, _)| a.getAttribute("preload").as_deref() != Some("false"));
                let Some((a, url)) = link else { *last.borrow_mut() = None; return Ok(()) };
                // one preload per link per visit, whichever intent comes first
                if last.borrow().as_ref().is_some_and(|l| l.same(&a.node)) { return Ok(()) }
                if !r#move {
                    clear();
                    *last.borrow_mut() = Some(a.node.clone());
                    return (ctx.preload)(&url, data);
                }
                let (ctx, last2) = (ctx.clone(), last.clone());
                *timeout.borrow_mut() = Some(set_timeout(move || {
                    if let Err(e) = (ctx.preload)(&url, data) { reportUncaught(e) }
                    *last2.borrow_mut() = Some(a.node.clone());
                }, delay));
                Ok(())
            }) as lazuli::universal::claims::RootListener
        };
        let stops = [
            events.listen("focusin", onIntent(false)),
            events.listen("touchstart", onIntent(false)),
            events.listen("mousemove", onIntent(true)),
        ];
        cleanup(move || { clear(); for s in &stops { let _ = s(); } })
    }))
}

/// Preload a link on `pointerdown` (mouse, touch, or pen), ahead of its click. Does not check modifier keys or
/// `defaultPrevented`. Warms route code and, unless `data` is false (default true), route data.
pub fn tapPreload(data: bool) -> LinkPreload {
    Func::from_rc(Rc::new(move |ctx: &LinkPreloadContext| {
        let events = events()?;
        installPreloader();
        let ctx = ctx.clone();
        let stop = events.listen("pointerdown", Rc::new(move |evt: &dyn RootEvent| {
            match (ctx.anchor)(evt) {
                Some((a, url)) if a.getAttribute("preload").as_deref() != Some("false") => (ctx.preload)(&url, data),
                _ => Ok(()),
            }
        }));
        onCleanup(stop)?;
        Ok(())
    }))
}

/// `viewportPreload({ all, data, delay, rootMargin })`: options
#[derive(Clone)]
pub struct ViewportOptions { pub all: bool, pub data: bool, pub delay: f64, pub rootMargin: Option<String> }
impl Default for ViewportOptions { fn default() -> Self { ViewportOptions { all: false, data: false, delay: 100.0, rootMargin: None } } }

/// a visible anchor: a pending dwell timer, or due
#[derive(Clone)]
enum Visible { Dwell(Rc<Timeout>), Due }
#[cfg(not(limonite))]
impl port::Trace for Visible { fn is_type_tracked() -> bool { false } }

/// Preload a link once it has stayed in the viewport for `delay` ms (default 100), when the page is next idle. Each
/// link preloads once, and again after its `href` changes; a link that leaves before then is dropped. One observer
/// is shared. `rootMargin` is passed through to it. Applies to links with `preload="viewport"`, or with `all`
/// (default false) to every link except `preload="false"`. Skips Save-Data and 2g connections. Warms route code only
/// unless `data` is true (default false).
pub fn viewportPreload(options: ViewportOptions) -> LinkPreload {
    Func::from_rc(Rc::new(move |ctx: &LinkPreloadContext| {
        let ViewportOptions { all, data, delay, rootMargin } = options.clone();
        let events = events()?;
        let warm = ambientPreload(ctx, events.clone(), "viewport", all, data);
        let visible: Map<Value, Visible> = Map::new();
        let observer: Rc<RefCell<Option<Rc<dyn ViewportObserver>>>> = Rc::new(RefCell::new(None));
        let leave = { let v = visible.clone(); Rc::new(move |a: &Value| {
            if let Some(Visible::Dwell(t)) = v.get(a) { clear_timeout(&t) }
            v.delete(a);
        }) };
        let flush = { let (v, o, ev) = (visible.clone(), observer.clone(), events.clone()); whenIdle(events.clone(), Rc::new(move || {
            let mut due = vec![];
            v.for_each(|a, s| if matches!(s, Visible::Due) { due.push(a) });
            for a in due {
                if let Some(o) = o.borrow().as_ref() { o.unobserve(&a) }
                v.delete(&a);
                warm(&Element { node: a, host: ev.host() })?;
            }
            Ok(())
        })) };
        let intersect: lazuli::universal::claims::ViewportCallback = { let (v, l, f) = (visible.clone(), leave.clone(), flush.clone()); Rc::new(move |entries| {
            for (a, isIntersecting) in entries {
                if !isIntersecting { l(&a); continue }
                let (v2, f2, a2) = (v.clone(), f.clone(), a.clone());
                v.set(a, Visible::Dwell(Rc::new(set_timeout(move || { v2.set(a2, Visible::Due); f2() }, delay))));
            }
        }) };
        // (`typeof IntersectionObserver === "undefined"`: the page has none, and this strategy preloads nothing)
        let Some(first) = events.viewport_observer(intersect.clone(), rootMargin.as_deref())? else { return Ok(()) };
        // (the TS makes its observer on the first anchor; asking up front is what lets a renderer without one say so)
        *observer.borrow_mut() = Some(first);
        let (o1, o2, l2) = (observer.clone(), observer.clone(), leave.clone());
        claimAnchors(
            Rc::new(move |a: &Element| {
                if let Some(o) = o1.borrow().as_ref() { o.observe(&a.node) }
                Ok(())
            }),
            Rc::new(move |a: &Element| {
                if let Some(o) = o2.borrow().as_ref() { o.unobserve(&a.node) }
                l2(&a.node);
            }),
        )?;
        let (o3, v3) = (observer.clone(), visible.clone());
        cleanup(move || {
            if let Some(o) = o3.borrow().as_ref() { o.disconnect() }
            let mut all = vec![];
            v3.for_each(|a, _| all.push(a));
            for a in all { leave(&a) }
        })
    }))
}

/// `eagerPreload({ all, data })`: options
#[derive(Clone, Copy, Default)]
pub struct EagerOptions { pub all: bool, pub data: bool }

/// Preload links as soon as the page has loaded and is idle, including links mounted later. A link removed before
/// the flush is dropped. Applies to links with `preload="eager"`, or with `all` (default false) to every link except
/// `preload="false"`. Skips Save-Data and 2g connections. Warms route code only unless `data` is true (default false).
pub fn eagerPreload(EagerOptions { all, data }: EagerOptions) -> LinkPreload {
    Func::from_rc(Rc::new(move |ctx: &LinkPreloadContext| {
        let events = events()?;
        let warm = ambientPreload(ctx, events.clone(), "eager", all, data);
        // (a `Set` of anchors, in insertion order)
        let queue: Map<Value, bool> = Map::new();
        let flush = { let (q, ev) = (queue.clone(), events.clone()); whenIdle(events.clone(), Rc::new(move || {
            let mut items = vec![];
            q.for_each(|a, _| items.push(a));
            let host = ev.host();
            let r = items.into_iter().try_for_each(|node| warm(&Element { node, host: host.clone() }));
            q.clear();
            r
        })) };
        let f2 = flush.clone();
        let stopLoad = events.on_load(Rc::new(move || f2()));
        let (q1, q2, f3, ev) = (queue.clone(), queue.clone(), flush.clone(), events.clone());
        claimAnchors(
            Rc::new(move |a: &Element| {
                q1.set(a.node.clone(), true);
                if ev.loaded() { f3() }
                Ok(())
            }),
            Rc::new(move |a: &Element| { q2.delete(&a.node); }),
        )?;
        cleanup(move || { let _ = stopLoad(); queue.clear(); })
    }))
}
