//! Port of `src/routers/components.tsx` (Solid Router 2.0.1): the root layout and the route tree's outlets
use crate::routing::{createRouteContext, getIntent, setInPreloadFn, RouteContextObj, RouterContext};
use crate::types::{Branch, Intent, RouteComponent, RouteContext, RouteMatch, RoutePreload, RoutePreloadArgs, RouteSectionProps};
use lazuli::signals::core::context::{setContext, Context};
use lazuli::signals::core::core::{runWithOwner, untrack};
use lazuli::signals::core::owner::{createRoot, getOwner};
use lazuli::signals::core::types::{NodeOptions, N};
use lazuli::signals::core::R;
use lazuli::signals::signals::{createMemo, onCleanup, Accessor};
use port::{Func, Value};
use std::cell::RefCell;
use std::rc::Rc;

/// A reactive child (what a renderer's `insert` takes as dynamic)
pub fn thunk(f: impl Fn() -> R<Value> + 'static) -> Value { Value::new::<Accessor>(Func::from_rc(Rc::new(f))) }

/// `<Context value={value}>{children}</Context>`: solid-js's provider, the value set on a memo's owner and the
/// children made under it
pub fn provide(ctx: &Context, value: Value, children: impl Fn() -> R<Value> + 'static) -> R<Value> {
    let ctx = ctx.clone();
    // (the TS's `p || setContext(..)`: set on the first run, which a memo's previous value tells; here a flag)
    let set = std::cell::Cell::new(false);
    let m = createMemo(Func::from_rc(Rc::new(move |_: Option<Value>| {
        if !set.replace(true) { setContext(&ctx, Some(value.clone()), getOwner())?; }
        children()
    })), None)?;
    Ok(thunk(move || m.get()))
}

/// `Root(props)`: the router's own `preload`, and the root layout (`<Router>{props => ..}</Router>`) around the routes
pub fn Root(routerState: &RouterContext, root: Option<RouteComponent>, preload: Option<RoutePreload>, children: Func<dyn Fn() -> R<Value>>) -> R<Value> {
    // (a no-JS form post's flash cookie, read above the app's root on a server: the data layer's, phase 3)
    let (location, params) = (routerState.location.clone(), routerState.params.clone());
    let (l2, p2) = (location.clone(), params.clone());
    let data = createMemo(Func::from_rc(Rc::new(move |_| {
        let Some(preload) = &preload else { return Ok(Value::undefined()) };
        untrack(|| {
            setInPreloadFn(true);
            let r = getIntent().and_then(|i| preload.call(&RoutePreloadArgs { params: p2.clone(), location: l2.clone(), intent: i.unwrap_or(Intent::Initial) }));
            setInPreloadFn(false);
            r
        }, None)
    })), None)?;
    match root {
        Some(RootComp) => RootComp.call(&RouteSectionProps { params, location, data: data.get()?, children }),
        None => children(),
    }
}

#[derive(Clone)]
struct States(Vec<RouteContext>);
#[cfg(not(limonite))]
impl port::Trace for States { fn trace(&self, t: &mut gcmodule::Tracer) { self.0.trace(t) } fn is_type_tracked() -> bool { true } }
#[derive(Clone)]
struct Matches(Vec<RouteMatch>);
#[cfg(not(limonite))]
impl port::Trace for Matches { fn trace(&self, t: &mut gcmodule::Tracer) { self.0.trace(t) } fn is_type_tracked() -> bool { true } }

/// `Routes(props)`: the matched routes, each level an outlet into the next
pub fn Routes(routerState: &RouterContext, _branches: Func<dyn Fn() -> R<Vec<Branch>>>) -> R<Value> {
    // (a server's data-only requests and `event.router.matches`: lazuli-server's, with phase 2d)
    let disposers: Rc<RefCell<Vec<Option<Rc<dyn Fn() -> R<()>>>>>> = Rc::new(RefCell::new(vec![]));
    let root: Rc<RefCell<Option<RouteContext>>> = Rc::new(RefCell::new(None));
    let prevMatches: Rc<RefCell<Option<Vec<RouteMatch>>>> = Rc::new(RefCell::new(None));
    // dispose the detached per-route roots when this component unmounts, otherwise they stay subscribed to `matches`
    // and crash on a later navigation (#451)
    let d0 = disposers.clone();
    onCleanup(Func::from_rc(Rc::new(move || { for d in d0.borrow().iter().flatten() { d()?; } Ok(()) })))?;
    // Route roots must outlive re-runs of the `routeStates` memo below, so they are created under an owner of this
    // component rather than the memo's computation. A dedicated one, created before the memo: the roots draw
    // hydration ids from its counter.
    let owner: Option<N> = createRoot(|_| Ok(getOwner()), None, false)?;

    let states: Rc<RefCell<Option<lazuli::signals::signals::SourceAccessor>>> = Rc::new(RefCell::new(None));
    let rs = routerState.clone();
    let (st, ds, rt, pm) = (states.clone(), disposers.clone(), root.clone(), prevMatches.clone());
    let routeStates = createMemo(Func::from_rc(Rc::new(move |prev: Option<Value>| {
        let prev: Option<Vec<RouteContext>> = prev.filter(|p| p.is::<States>()).map(|p| p.get::<States>().0);
        // While a lazy subtree resolves, `matches()` is not ready and this computation parks with it.
        let nextMatches = (rs.matches)()?;
        let previousMatches = pm.borrow().clone();
        let mut equal = previousMatches.as_ref().is_some_and(|p| p.len() == nextMatches.len());
        let mut next: Vec<RouteContext> = vec![];
        for (i, nextMatch) in nextMatches.iter().enumerate() {
            let prevMatch = previousMatches.as_ref().and_then(|p| p.get(i));
            if let (Some(prev), Some(prevMatch)) = (prev.as_ref(), prevMatch) {
                if nextMatch.route.key.same(&prevMatch.route.key) && i < prev.len() { next.push(prev[i].clone()); continue }
            }
            equal = false;
            if let Some(Some(d)) = ds.borrow().get(i).cloned() { d()?; }

            let (rs2, ds2, st2, nm) = (rs.clone(), ds.clone(), st.clone(), nextMatches.clone());
            let parent = if i > 0 { next[i - 1].clone() } else { rs.base.clone() };
            let ctx = runWithOwner(owner.clone(), move || createRoot(move |dispose| {
                { let mut d = ds2.borrow_mut(); while d.len() <= i { d.push(None) } d[i] = Some(dispose); }
                let routeKey = nm[i].route.key.clone();
                // Retain the last matches in which this route participated so that its components and preloads never
                // observe another route's params/path while this route is being torn down.
                let rs3 = rs2.clone();
                let matchesAtLevel = createMemo(Func::from_rc(Rc::new(move |prev: Option<Value>| {
                    let routeMatches = (rs3.matches)()?;
                    Ok(Value::new(Matches(match routeMatches.get(i) {
                        Some(m) if m.route.key.same(&routeKey) => routeMatches,
                        _ => prev.filter(|p| p.is::<Matches>()).map(|p| p.get::<Matches>().0).unwrap_or_else(|| nm.clone()),
                    })))
                })), None)?;
                let (m1, m2) = (matchesAtLevel.clone(), matchesAtLevel);
                let st3 = st2.clone();
                createRouteContext(
                    &rs2,
                    parent,
                    createOutlet(Func::from_rc(Rc::new(move || {
                        let s = st3.borrow().clone();
                        Ok(match s { Some(s) => s.get()?.get::<States>().0.get(i + 1).cloned(), None => None })
                    }))),
                    Func::from_rc(Rc::new(move || m1.get()?.get::<Matches>().0.get(i).cloned().ok_or_else(|| port::Thrown::new(port::TypeError("the route's match".into()))))),
                    Some(Func::from_rc(Rc::new(move || Ok(m2.get()?.get::<Matches>().0)))),
                )
            }, None, false))?;
            next.push(ctx);
        }
        { let mut d = ds.borrow_mut(); let from = nextMatches.len().min(d.len()); let extra: Vec<_> = d.drain(from..).collect(); drop(d); for x in extra.into_iter().flatten() { x()?; } }

        if let (Some(prev), true) = (prev, equal) {
            *pm.borrow_mut() = Some(nextMatches);
            return Ok(Value::new(States(prev)));
        }
        *rt.borrow_mut() = next.first().cloned();
        *pm.borrow_mut() = Some(nextMatches);
        Ok(Value::new(States(next)))
    })), None)?;
    *states.borrow_mut() = Some(routeStates.clone());
    let outlet = createOutlet(Func::from_rc(Rc::new(move || { routeStates.get()?; Ok(root.borrow().clone()) })));
    outlet()
}

/// `createOutlet(child)`: keyed on the context's identity (#588). Levels whose context is reused (parent layouts)
/// keep their subtree across navigations; a changed context re-creates the provider, so new route content reads its
/// own level's context.
fn createOutlet(child: Func<dyn Fn() -> R<Option<RouteContext>>>) -> Func<dyn Fn() -> R<Value>> {
    Func::from_rc(Rc::new(move || {
        let c = child.clone();
        // (a route context is the same one while its `child` cell is: the TS's identity)
        let same: lazuli::signals::core::types::EqualsFn = Func::from_rc(Rc::new(|a: &Value, b: &Value| Ok(match (a.is::<RouteContext>(), b.is::<RouteContext>()) {
            (true, true) => Rc::ptr_eq(&a.get::<RouteContext>().child, &b.get::<RouteContext>().child),
            (false, false) => true,
            _ => false,
        })));
        let when = createMemo(Func::from_rc(Rc::new(move |_| Ok(match c()? { Some(ctx) => Value::new(ctx), None => Value::undefined() }))), Some(&NodeOptions { equals: Some(Some(same)), ..Default::default() }))?;
        let shown = createMemo(Func::from_rc(Rc::new(move |_| {
            let v = when.get()?;
            if v.is_undefined() { return Ok(Value::undefined()) }
            let ctx = v.get::<RouteContext>();
            untrack(move || { let c2 = ctx.clone(); provide(&RouteContextObj(), Value::new(ctx.clone()), move || (c2.outlet)()) }, None)
        })), None)?;
        Ok(thunk(move || shown.get()))
    }))
}
