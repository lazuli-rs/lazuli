//! Port of `src/data/events.ts` (Solid Router 2.0.1): the router's native events. Clicks on the anchors the router
//! manages navigate in the app, through the renderer's root events (`lazuli_universal::claims::root_events`). Form
//! submits are the data layer's (actions, phase 3); link preload strategies come with `preload.ts`.
use crate::routing::RouterContext;
use crate::types::{NavigateOptions, NavigateTo};
use crate::utils::isUnderBase;
use lazuli::signals::core::R;
use lazuli::signals::signals::onCleanup;
use lazuli::universal::claims::{root_events, Element, RootEvent};
use port::{Thrown, TypeError, URL};
use std::rc::Rc;

/// `setupNativeEvents({ explicitLinks })(router)`
pub fn setupNativeEvents(explicitLinks: bool, router: &RouterContext) -> R<()> {
    let Some(events) = root_events() else {
        return Err(Thrown::new(TypeError("lazuli-router: this renderer delivers no root events, so links cannot navigate in the app (lazuli_universal::claims::set_root_events)".into())));
    };
    let basePath = (router.base.path)()?;
    let navigateFromRoute = (router.navigatorFactory)(Some(router.base.clone()))?;
    let host = events.host();

    // The anchor's URL when the router manages it
    let (h, bp) = (host.clone(), basePath.clone());
    let anchorUrl = move |a: &Element| -> Option<URL> {
        if explicitLinks && !a.hasAttribute("link") { return None }
        let href = a.getAttribute("href");
        let target = a.getAttribute("target").unwrap_or_default();
        if !target.is_empty() || (href.as_deref().unwrap_or("").is_empty() && !a.hasAttribute("state")) { return None }
        let rel = a.getAttribute("rel").unwrap_or_default();
        if a.hasAttribute("download") || rel.split_whitespace().any(|r| r == "external") { return None }
        let url = URL::new(&href.unwrap_or_default(), Some(&h.base_uri())).ok()?;
        if url.protocol() != "https:" && url.protocol() != "http:" { return None }
        if url.origin() != h.origin() || !isUnderBase(&url.pathname(), &bp) { return None }
        Some(url)
    };
    let h2 = host.clone();
    let findAnchor = move |evt: &dyn RootEvent| -> Option<(Element, URL)> {
        let a = evt.path().into_iter().map(|n| Element { node: n, host: h2.clone() }).find(|e| e.tag() == "a")?;
        let url = anchorUrl(&a)?;
        Some((a, url))
    };
    let (rs, nav) = (router.clone(), navigateFromRoute.clone());
    let handleAnchorClick = Rc::new(move |evt: &dyn RootEvent| -> R<()> {
        if evt.default_prevented() || evt.button() != 0 || evt.modified() { return Ok(()) }
        let Some((a, url)) = findAnchor(evt) else { return Ok(()) };
        let to = (rs.parsePath)(&(url.pathname() + &url.search() + &url.hash()))?;
        let state = a.getAttribute("state");
        evt.prevent_default();
        // (`dispatchAsInteraction(evt, fn)`: in production builds `fn()`; the interaction record is the dev tier's)
        nav(NavigateTo::Path(to), Some(NavigateOptions {
            resolve: Some(false),
            replace: Some(a.hasAttribute("replace")),
            scroll: Some(!a.hasAttribute("noscroll")),
            state: match state { Some(s) => Some(port::json::parse(&s)?), None => None },
        }))
    });
    let stop = events.listen("click", handleAnchorClick);
    // (submit: `formHandler`, the data layer's, phase 3)
    onCleanup(stop)?;
    Ok(())
}
