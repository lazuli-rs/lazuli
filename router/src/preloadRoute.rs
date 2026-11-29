//! Port of `src/preloadRoute.ts` (Solid Router 2.0.1): warming the routes a URL matches (link preloading,
//! `usePreloadRoute`)
use crate::routing::{getInPreloadFn, resolveLazySubtree, setInPreloadFn, setPreloadIntent, useRouter, LazyResolution, RouterContext};
use crate::types::{Intent, Location, Params, RoutePreloadArgs};
use crate::utils::{createMemoObject, extractSearchParams, mockBase};
use lazuli::signals::core::core::{runWithOwner, untrack};
use lazuli::signals::core::R;
use port::{Func, Value, URL};
use std::rc::Rc;

/// A level's inputs, for "unchanged": its params, and the search (a route `search` schema's output comes with
/// `routes!`; without one the TS compares the raw search string, as here)
fn inputs(p: &Params, search: &str) -> (Vec<(String, String)>, String) {
    let mut ps = vec![];
    p.for_each(|k, v| ps.push((k, v)));
    (ps, search.to_string())
}
fn same_params(a: &[(String, String)], b: &[(String, String)]) -> bool {
    a.len() == b.len() && a.iter().all(|(k, v)| b.iter().any(|(k2, v2)| k == k2 && v == v2))
}

/// `preloadRoute(router, url, preloadData?)`: the matched routes' lazy components load (and any lazy subtree on the
/// way), and with `preloadData` their `preload` functions run under `intent: "preload"`.
pub fn preloadRoute(router: &RouterContext, url: &URL, preloadData: bool) -> R<()> {
    let next = (router._match)(&url.pathname())?;
    // An unresolved lazy subtree in the chain: kick the table load; once it lands, preload again so the real inner
    // routes warm too. Preloads are speculative: a failed load is ignored here; the real navigation surfaces it.
    if let Some(boundary) = next.iter().find(|m| m.route.lazy.as_ref().is_some_and(|l| l.resolved.borrow().is_none())) {
        if let Ok(LazyResolution::Pending(p)) = resolveLazySubtree(boundary.route.lazy.as_ref().expect("the boundary")) {
            let (r, href) = (router.clone(), url.href());
            let _ = p.then(move |_| { if let Ok(u) = URL::new(&href, None) { let _ = preloadRoute(&r, &u, preloadData); } Ok(port::Next::Value(())) }, |_| Ok(port::Next::Value(())));
        }
    }
    // Data preloads run only for levels a navigation would mount fresh or reuse with changed inputs.
    let current = untrack(|| (router.matches)(), None).ok();
    let location = &router.location;
    let query = extractSearchParams(url);
    let prevIntent = setPreloadIntent(Some(Intent::Preload));
    let prevInPreloadFn = getInPreloadFn();
    let r = (|| -> R<()> {
        for (i, m) in next.iter().enumerate() {
            let (route, params) = (&m.route, &m.params);
            if let Some(c) = &route.component { c.preload()?; }
            let unchanged = match current.as_ref().and_then(|c| c.get(i)) {
                Some(now) if now.route.key.same(&route.key) => {
                    let (a, b) = (inputs(params, &url.search()), inputs(&now.params, &location.search()?));
                    same_params(&a.0, &b.0) && a.1 == b.1
                }
                _ => false,
            };
            setInPreloadFn(true);
            if preloadData && !unchanged {
                if let Some(preload) = &route.preload {
                    let owner = router._routeOwner.as_ref().and_then(|f| f());
                    let (pn, s, h) = (url.pathname(), url.search(), url.hash());
                    let q = crate::routing::searchObject(&query);
                    let loc = Location {
                        pathname: Func::from_rc(Rc::new(move || Ok(pn.clone()))),
                        search: Func::from_rc(Rc::new(move || Ok(s.clone()))),
                        hash: Func::from_rc(Rc::new(move || Ok(h.clone()))),
                        state: Func::from_rc(Rc::new(|| Ok(Value::null()))),
                        query: createMemoObject(Func::from_rc(Rc::new(move || Ok(q.clone())))),
                    };
                    let ps = crate::routing::paramsObjectOf(params);
                    runWithOwner(owner, || preload.call(&RoutePreloadArgs { params: ps, location: loc, intent: Intent::Preload }).map(|_| ()))?;
                }
            }
            setInPreloadFn(prevInPreloadFn);
        }
        Ok(())
    })();
    setInPreloadFn(prevInPreloadFn);
    setPreloadIntent(prevIntent);
    r
}

/// `usePreloadRoute()`: a function warming a route by hand, the work link preloading does
pub fn usePreloadRoute() -> R<Func<dyn Fn(&str, Option<bool>) -> R<()>>> {
    let router = useRouter()?;
    Ok(Func::from_rc(Rc::new(move |url: &str, preloadData: Option<bool>| preloadRoute(&router, &URL::new(url, Some(mockBase))?, preloadData.unwrap_or(false)))))
}
