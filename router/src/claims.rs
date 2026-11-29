//! Port of `src/claims.ts` (Solid Router 2.0.1): link state on claimed anchors, through Lazuli's renderer claims
//! (`lazuli_universal::claims`: every renderer claims `<a href>` and `<form action>` as Solid's compiler does).
//!
//! - `aria-current="page"`: the location matches the link exactly, query included (parameter order aside)
//! - `data-active`: pathname exact or prefix match (the router's root, its base path, exact only)
//! - `data-pending`: the link is the target of an in-flight navigation; opt-in through a links plugin
//!   (`pendingLinks`)
//!
//! The router only touches an `aria-current` it wrote itself. One render effect (owned by the router) subscribes to
//! the location and sweeps a registry of claimed anchors; anchors carry no reactive machinery, just a registry entry
//! removed by their creating owner's cleanup. A server render applies the same rule to the tree it renders
//! (`setupServerLinkClaims`), so the page arrives with its links marked.
use crate::routing::RouterContext;
use crate::utils::{isServer, isUnderBase, linkMatcher, plainHref};
use lazuli::signals::core::core::untrack;
use lazuli::signals::core::owner::getOwner;
use lazuli::signals::core::types::Disposable;
use lazuli::signals::core::R;
use lazuli::signals::signals::{createRenderEffect, onCleanup};
use lazuli::universal::claims::{registerElementClaim, Element};
use port::{Func, Value, URL};
use std::cell::RefCell;
use std::rc::Rc;

/// A links plugin (`LinksPlugin`): extends the state claims write onto anchors; built once per router with its base
/// path. `pendingLinks` adds `data-pending`.
#[derive(Clone)]
pub struct LinksPluginState {
    /// what the sweep tracks
    pub track: Func<dyn Fn() -> R<bool>>,
    /// whether a target is pending
    pub pending: Func<dyn Fn(Option<&str>) -> R<bool>>,
}
pub type LinksPlugin = Rc<dyn Fn(&RouterContext, &str) -> R<LinksPluginState>>;

// Claimed forms are handed to this slot instead of the claims importing the action module: the action side installs
// it (phase 3), where form `aria-busy` state lives.
port::thread_local! { static formClaim: RefCell<Option<Rc<dyn Fn(&Element) -> R<()>>>> = const { RefCell::new(None) }; }
pub fn setFormClaimHandler(handler: Option<Rc<dyn Fn(&Element) -> R<()>>>) { formClaim.with(|f| *f.borrow_mut() = handler) }

/// A link's attributes, what `managedLinkUrl` decides on
struct LinkAttrs { href: Option<String>, target: String, rel: Option<String>, download: bool, link: bool }

/// A link's resolved URL when the router manages it
struct ManagedUrl { pathname: String, search: String, comparable: Option<String> }

fn managedLinkUrl(a: &LinkAttrs, explicitLinks: bool, page: &str, origin: &str, basePath: &str) -> Option<ManagedUrl> {
    if (explicitLinks && !a.link) || !a.target.is_empty() || a.href.as_deref().unwrap_or("").is_empty() || a.download { return None }
    if a.rel.as_deref().is_some_and(|r| r.split_whitespace().any(|x| x == "external")) { return None }
    let href = a.href.clone().unwrap_or_default();
    let mut url = if isServer() { plainHref(&href).map(|p| ManagedUrl { pathname: p.pathname, search: p.search, comparable: Some(p.comparable) }) } else { None };
    if url.is_none() {
        let parsed = URL::new(&href, Some(page)).ok()?;
        if parsed.origin() != origin { return None }
        url = Some(ManagedUrl { pathname: parsed.pathname(), search: parsed.search(), comparable: None });
    }
    let url = url?;
    if !isUnderBase(&url.pathname, basePath) { return None }
    Some(url)
}

/// Matches targets against the router's location, sharing its parse until it changes.
fn locationMatcher(router: &RouterContext, basePath: String) -> impl Fn(Option<&str>, Option<String>) -> R<crate::utils::LinkState> {
    let router = router.clone();
    let cache: RefCell<Option<(String, crate::utils::LinkMatch)>> = RefCell::new(None);
    move |target, comparable| {
        let location = &router.location;
        let key = location.pathname()? + &location.search()?;
        if cache.borrow().as_ref().map(|(k, _)| k != &key).unwrap_or(true) {
            *cache.borrow_mut() = Some((key, linkMatcher(&location.pathname()?, &location.search()?, &basePath, None)));
        }
        let m = cache.borrow().as_ref().expect("the matcher").1.clone();
        Ok(m(target, comparable))
    }
}

/// `setupLinkClaims(router, explicitLinks?, links?)`: link state on every claimed anchor, kept by one sweep
pub fn setupLinkClaims(router: &RouterContext, explicitLinks: bool, links: Option<LinksPlugin>) -> R<()> {
    let basePath = (router.base.path)()?;
    let plugin = match &links { Some(l) => Some(l(router, &basePath)?), None => None };
    // per-element record (`owned`: whether the `aria-current` on the element is the router's); the registry of claimed
    // anchors, swept when the location changes
    let registry: Rc<RefCell<Vec<(Element, Rc<RefCell<bool>>)>>> = Rc::new(RefCell::new(vec![]));
    let matcher = Rc::new(locationMatcher(router, basePath.clone()));

    let (pl, m, bp) = (plugin.clone(), matcher.clone(), basePath.clone());
    let linkState = Rc::new(move |a: &Element| -> R<(bool, bool, bool)> {
        let routing = match &pl { Some(p) => (p.track)()?, None => false };
        let url = managedUrl(a, explicitLinks, &bp);
        let target = url.map(|u| u.pathname + &u.search);
        let s = m(target.as_deref(), None)?;
        let pending = routing && match &pl { Some(p) => (p.pending)(target.as_deref())?, None => false };
        Ok((s.active, pending, s.current))
    });
    let hasPlugin = plugin.is_some();
    let apply = move |a: &Element, owned: &RefCell<bool>, (active, pending, current): (bool, bool, bool)| {
        if active { a.setAttribute("data-active", "") } else { a.removeAttribute("data-active") }
        if hasPlugin { if pending { a.setAttribute("data-pending", "") } else { a.removeAttribute("data-pending") } }
        let value = a.getAttribute("aria-current");
        if *owned.borrow() && value.as_deref().is_some_and(|v| v != "page") { *owned.borrow_mut() = false }
        else if current {
            if value.is_none() { a.setAttribute("aria-current", "page"); *owned.borrow_mut() = true }
        } else if *owned.borrow() {
            if value.is_some() { a.removeAttribute("aria-current") }
            *owned.borrow_mut() = false;
        }
    };
    let apply = Rc::new(apply);
    let (ls, ap) = (linkState.clone(), apply.clone());
    let refresh = Rc::new(move |a: &Element, owned: &RefCell<bool>| -> R<()> { let s = untrack(|| ls(a), None)?; ap(a, owned, s); Ok(()) });

    let (loc, pl2, reg, rf) = (router.location.clone(), plugin.clone(), registry.clone(), refresh.clone());
    createRenderEffect(
        Func::from_rc(Rc::new(move |_| { loc.pathname()?; loc.search()?; if let Some(p) = &pl2 { (p.track)()?; } Ok(Value::undefined()) })),
        Func::from_rc(Rc::new(move |_, _| { let r = reg.borrow().clone(); for (a, owned) in &r { rf(a, owned)?; } Ok(None) })),
        Some(&lazuli::signals::signals::EffectOptions { name: None, loc: None, defer: false, schedule: false, sync: false, transparent: true }),
    )?;

    let (reg2, rf2) = (registry.clone(), refresh.clone());
    let unregister = registerElementClaim(Rc::new(move |node: &Element| {
        let name = node.tag();
        if name == "form" { return match formClaim.with(|f| f.borrow().clone()) { Some(f) => f(node), None => Ok(()) } }
        if name != "a" { return Ok(()) }
        if let Some((_, owned)) = reg2.borrow().iter().find(|(e, _)| e.node.same(&node.node)).cloned() { return rf2(node, &owned) }
        // (hydrating a server's page: its link state is already there; Lazuli's hydration adopts it as the TS's does
        // when `hasServerLinkState()`: the server's `aria-current="page"` with `data-active` is the router's)
        let owned = Rc::new(RefCell::new(node.isConnected() && node.getAttribute("aria-current").as_deref() == Some("page") && node.hasAttribute("data-active")));
        if getOwner().is_some() {
            reg2.borrow_mut().push((node.clone(), owned.clone()));
            let (reg3, n) = (reg2.clone(), node.node.clone());
            let d: Disposable = Func::from_rc(Rc::new(move || { reg3.borrow_mut().retain(|(e, _)| !e.node.same(&n)); Ok(()) }));
            onCleanup(d)?;
        }
        rf2(node, &owned)
    }));
    onCleanup(unregister)?;
    Ok(())
}

/// The anchor's resolved URL when the router manages it
fn managedUrl(a: &Element, explicitLinks: bool, basePath: &str) -> Option<ManagedUrl> {
    // (claims fire at creation, maybe before the element is in a document: resolve the raw attribute against the page)
    managedLinkUrl(&LinkAttrs {
        href: a.getAttribute("href"),
        target: a.getAttribute("target").unwrap_or_default(),
        rel: a.getAttribute("rel"),
        download: a.hasAttribute("download"),
        link: a.hasAttribute("link"),
    }, explicitLinks, &a.host.base_uri(), &a.host.origin(), basePath)
}

/// `setupServerLinkClaims(router, explicitLinks, page)`: a server render marks anchors by the client's rule, resolved
/// against `page`
pub fn setupServerLinkClaims(router: &RouterContext, explicitLinks: bool, page: &URL) -> R<()> {
    let basePath = (router.base.path)()?;
    let (origin, href) = (page.origin(), page.href());
    let matcher = locationMatcher(router, basePath.clone());
    let unregister = registerElementClaim(Rc::new(move |a: &Element| {
        if a.tag() != "a" { return Ok(()) }
        let url = managedLinkUrl(&LinkAttrs { href: a.getAttribute("href"), target: a.getAttribute("target").unwrap_or_default(), rel: a.getAttribute("rel"), download: a.hasAttribute("download"), link: a.hasAttribute("link") }, explicitLinks, &href, &origin, &basePath);
        let Some(url) = url else { return Ok(()) };
        let s = matcher(Some(&(url.pathname.clone() + &url.search)), url.comparable)?;
        if s.current { a.setAttribute("data-active", ""); a.setAttribute("aria-current", "page") } else if s.active { a.setAttribute("data-active", "") }
        Ok(())
    }));
    onCleanup(unregister)?;
    Ok(())
}
