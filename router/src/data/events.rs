//! Port of `src/data/events.ts` (Solid Router 2.0.1): the router's native events. Clicks on the anchors the router
//! manages navigate in the app, through the renderer's root events (`lazuli_universal::claims::root_events`). Form
//! submits are the data layer's (actions, phase 3). Link preload strategies (`preload.rs`) get the anchors the router
//! manages through a `LinkPreloadContext`.
use crate::routing::RouterContext;
use crate::types::{LinkPreload, LinkPreloadContext, NavigateOptions, NavigateTo};
use crate::utils::isUnderBase;
use lazuli::signals::core::R;
use lazuli::signals::signals::onCleanup;
use lazuli::universal::claims::{root_events, Element, RootEvent, RootListener};
use port::{Thrown, TypeError, URL};
use std::cell::RefCell;
use std::rc::Rc;

/// Route preloading for link strategies, through a slot rather than an import: a strategy installs it when it runs
/// (`preload.rs`), so an app with no strategy and no `usePreloadRoute` never ships route preloading.
pub type LinkPreloader = Rc<dyn Fn(&RouterContext, &URL, bool) -> R<()>>;
port::thread_local! { static LINK_PRELOADER: RefCell<Option<LinkPreloader>> = const { RefCell::new(None) }; }
pub fn setLinkPreloader(preloader: Option<LinkPreloader>) { LINK_PRELOADER.with(|l| *l.borrow_mut() = preloader) }

/// The router's submit handler for action forms, through a slot rather than an import: the action module installs
/// it when the first action is made (`action.rs`), so an app with no action never ships form handling.
pub type RouterFormHandler = Rc<dyn Fn(&dyn RootEvent, &Rc<dyn lazuli::universal::claims::ElementHost>, &RouterContext, &str) -> R<()>>;
port::thread_local! { static FORM_HANDLER: RefCell<Option<RouterFormHandler>> = const { RefCell::new(None) }; }
pub fn setRouterFormHandler(handler: Option<RouterFormHandler>) { FORM_HANDLER.with(|f| *f.borrow_mut() = handler) }

/// `setupNativeEvents({ preload, explicitLinks, actionBase = "/_server" })(router)`
pub fn setupNativeEvents(preload: &[LinkPreload], explicitLinks: bool, actionBase: &str, router: &RouterContext) -> R<()> {
    let Some(events) = root_events() else {
        return Err(Thrown::new(TypeError("lazuli-router: this renderer delivers no root events, so links cannot navigate in the app (lazuli_universal::claims::set_root_events)".into())));
    };
    let basePath = (router.base.path)()?;
    let navigateFromRoute = (router.navigatorFactory)(Some(router.base.clone()))?;
    let host = events.host();

    // The anchor's URL when the router manages it
    let (h, bp) = (host.clone(), basePath.clone());
    let anchorUrl: Rc<dyn Fn(&Element) -> Option<URL>> = Rc::new(move |a: &Element| -> Option<URL> {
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
    });
    // no button or modifier gate: focus and touch events carry neither
    let (h2, au) = (host.clone(), anchorUrl.clone());
    let findAnchor: Rc<dyn Fn(&dyn RootEvent) -> Option<(Element, URL)>> = Rc::new(move |evt: &dyn RootEvent| {
        let a = evt.path().into_iter().map(|n| Element { node: n, host: h2.clone() }).find(|e| e.tag() == "a")?;
        let url = au(&a)?;
        Some((a, url))
    });
    let fa = findAnchor.clone();
    let (rs, nav) = (router.clone(), navigateFromRoute.clone());
    let handleAnchorClick = Rc::new(move |evt: &dyn RootEvent| -> R<()> {
        if evt.default_prevented() || evt.button() != 0 || evt.modified() { return Ok(()) }
        let Some((a, url)) = fa(evt) else { return Ok(()) };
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
    onCleanup(stop)?;
    // Form submits go to the action module's handler. (With none installed, the TS loads its server-forms fallback
    // for a POST under `actionBase`: a form bound straight to a server function, 3c's.)
    let (rf, base, h) = (router.clone(), actionBase.to_string(), host.clone());
    let handleSubmit: RootListener = Rc::new(move |evt: &dyn RootEvent| {
        match FORM_HANDLER.with(|f| f.borrow().clone()) { Some(f) => f(evt, &h, &rf, &base), None => Ok(()) }
    });
    onCleanup(events.listen("submit", handleSubmit))?;
    let r2 = router.clone();
    let ctx = LinkPreloadContext {
        anchor: findAnchor,
        url: anchorUrl,
        preload: Rc::new(move |url: &URL, data: bool| {
            let p = LINK_PRELOADER.with(|l| l.borrow().clone());
            match p { Some(p) => p(&r2, url, data), None => Err(Thrown::new(TypeError("lazuli-router: no link preloader installed (a strategy installs it with setLinkPreloader)".into()))) }
        }),
    };
    for strategy in preload { strategy(&ctx)? }
    Ok(())
}
