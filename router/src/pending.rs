//! Port of `src/pending.ts` (Solid Router 2.0.1): pending navigation state, for the opt-in readers only
//! (`useIsRouting`, `useLinkState().pending`, the `pendingLinks` claims plugin).
use crate::routing::RouterContext;
use crate::types::LocationChange;
use crate::utils::linkMatcher;
use lazuli::signals::core::core::runWithOwner;
use lazuli::signals::core::error::NotReadyError;
use lazuli::signals::core::types::NodeOptions;
use lazuli::signals::core::verdict::{isPending, latest};
use lazuli::signals::core::R;
use lazuli::signals::signals::createMemo;
use port::{Func, Value};
use std::cell::RefCell;
use std::rc::Rc;

port::thread_local! { static ROUTING: RefCell<Vec<(usize, Func<dyn Fn() -> R<bool>>)>> = const { RefCell::new(vec![]) }; }

/// Whether a navigation is in flight: one memo per router, under its owner.
pub fn routingState(router: &RouterContext) -> R<Func<dyn Fn() -> R<bool>>> {
    // (one per router: keyed by its matches' identity, the TS's WeakMap key being the router)
    let key = router.matches.addr();
    if let Some((_, r)) = ROUTING.with(|m| m.borrow().iter().find(|(k, _)| *k == key).cloned()) { return Ok(r) }
    let (location, matches, source) = (router.location.clone(), router.matches.clone(), router._source.clone());
    // `transparent`: created on first use rather than at router setup, so it must not take a hydration id
    let pending = runWithOwner(router._owner.clone(), || createMemo(Func::from_rc(Rc::new(move |_| {
        Ok(Value::with_eq(isPending(|| {
            if let Err(e) = matches() { if e.is::<NotReadyError>() { return Err(e) } }
            location.search()?;
            location.hash()?;
            Ok(())
        })?))
    })), Some(&NodeOptions { transparent: true, name: Some("routingPending".into()), ..Default::default() })))?;
    let read: Func<dyn Fn() -> R<bool>> = Func::from_rc(Rc::new(move || Ok(pending.get()?.get::<bool>() || isPending(|| source().map(|_| ()))?)));
    ROUTING.with(|m| m.borrow_mut().push((key, read.clone())));
    Ok(read)
}

/// The target of the in-flight programmatic navigation, if any. A back/forward traversal (`_navigation` -1) is not a
/// link's target.
pub fn pendingTarget(router: &RouterContext) -> R<Option<LocationChange>> {
    if !routingState(router)?()? { return Ok(None) }
    let target = latest(|| (router._source)())?;
    Ok(if target._navigation.is_some_and(|n| n > 0.0) { Some(target) } else { None })
}

/// Whether `to` is the destination of the in-flight navigation.
pub fn linkPending(router: &RouterContext, to: Option<&str>, base: &str, end: Option<bool>) -> R<bool> {
    let Some(target) = pendingTarget(router)? else { return Ok(false) };
    Ok(linkMatcher(&target.value, "", base, end)(to, None).active)
}

/// Opt-in `data-pending` for plain anchors: marks claimed links whose path covers the in-flight destination of a link
/// click or `navigate()` (not back/forward), until it lands. Agrees with `useLinkState().pending`.
pub fn pendingLinks() -> crate::claims::LinksPlugin {
    Rc::new(|router: &RouterContext, base: &str| {
        let (r1, r2, b) = (router.clone(), router.clone(), base.to_string());
        let track = routingState(&r1)?;
        Ok(crate::claims::LinksPluginState { track, pending: Func::from_rc(Rc::new(move |target: Option<&str>| linkPending(&r2, target, &b, None))) })
    })
}
