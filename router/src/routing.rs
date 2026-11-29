//! Port of `src/routing.ts` (Solid Router 2.0.1), in progress: so far the route tables (`createRoutes`,
//! `createBranch`, `createBranches`, `getRouteMatches`, `mergeParams`; phase 1 of PORTING.md). The contexts, hooks,
//! the router and route contexts and the lazy subtrees come with phase 2.
use crate::types::{Branch, Params, RouteChildren, RouteDefinition, RouteDescription, RouteMatch, RoutePath};
use crate::utils::{createMatcher, expandOptionals, joinPaths, scoreRoute};
use lazuli::signals::core::R;
use port::{decode_uri_component, encode_uri_component, Func, RegExp, Thrown, TypeError};
use std::rc::Rc;

// Encodes a static path segment like `encodeURIComponent`, but leaves RFC 3986 pchar characters (sub-delims / ":" /
// "@") literal, matching how browsers report them in `location.pathname`. Non-ASCII characters (eg. CJK paths) are
// still percent-encoded exactly as before, since browsers encode those too.
fn encodeSegment(s: &str) -> String {
    thread_local! { static PCHAR: RegExp = RegExp::new("%(2B|40|3A|24|26|2C|3B|3D)", "g").expect("routing.rs: encodeSegment's expression"); }
    PCHAR.with(|re| re.replace_with(&encode_uri_component(s), |m| decode_uri_component(m.as_str()).unwrap_or_else(|_| m.as_str().to_string())))
}

// ---------------------------------------------------------------------------
// Lazy route subtrees (phase 2)
// ---------------------------------------------------------------------------
//
// A `children` thunk (`() => import("./feature/routes")`) is a *boundary*: until it resolves, the compiled tree
// carries a param-less catch-all placeholder branch under the boundary's pattern. `lazyBoundaries`,
// `trackLazySubtrees`, `peekLazySubtrees`, `getLazyBoundary`, `resolveLazySubtree`, `unresolvedLazyMatches` and
// `createLazyPlaceholder` are ported with phase 2; until then a lazy subtree is refused where it is met.
fn lazyUnported() -> Thrown { Thrown::new(TypeError("lazuli-router: lazy route subtrees (`children: () => import(..)`) are not ported yet (router/PORTING.md, phase 2)".into())) }

/// `createRoutes(routeDef, base = "")`: a route for each path the definition's patterns stand for
pub fn createRoutes(routeDef: &RouteDefinition, base: &str) -> R<Vec<RouteDescription>> {
    let isLeaf = match &routeDef.children { None => true, Some(RouteChildren::Many(c)) => c.is_empty(), Some(_) => false };

    // (`routeDef.path` undefined: the TS fails in `expandOptionals(undefined)`; createBranches sets it to "" first)
    let paths: Vec<String> = match &routeDef.path {
        Some(RoutePath::One(p)) => vec![p.clone()],
        Some(RoutePath::Many(ps)) => ps.clone(),
        None => return Err(Thrown::new(TypeError("Cannot read properties of undefined (reading 'replace')".into()))),
    };
    let mut acc = vec![];
    for originalPath in paths {
        for expandedPath in expandOptionals(&originalPath) {
            let path = joinPaths(base, &expandedPath);
            let pattern = if isLeaf { path } else { path.split("/*").next().unwrap_or_default().to_string() };
            let pattern = pattern.split('/').map(|s| if s.starts_with(':') || s.starts_with('*') { s.to_string() } else { encodeSegment(s) }).collect::<Vec<_>>().join("/");
            acc.push(RouteDescription {
                key: routeDef.key.clone(),
                component: routeDef.component.clone(),
                preload: routeDef.preload.clone(),
                info: routeDef.info.clone(),
                originalPath: originalPath.clone(),
                matcher: createMatcher(&pattern, Some(!isLeaf), routeDef.matchFilters.clone()),
                pattern,
                // (the TS's routes carry no `matchFilters`: they are the matcher's)
                matchFilters: None,
            });
        }
    }
    Ok(acc)
}

/// `createBranch(routes, index = 0)`
pub fn createBranch(routes: Vec<RouteDescription>, index: usize) -> Branch {
    let score = routes.last().map(scoreRoute).unwrap_or(0) * 10000 - index as i64;
    let rs = routes.clone();
    Branch {
        routes,
        score,
        matcher: Func::from_rc(Rc::new(move |location: &str| -> R<Option<Vec<RouteMatch>>> {
            let mut matches: Vec<RouteMatch> = vec![];
            for route in rs.iter().rev() {
                let Some(m) = (route.matcher)(location)? else { return Ok(None) };
                matches.insert(0, RouteMatch { params: m.params, path: m.path, route: route.clone() });
            }
            Ok(Some(matches))
        })),
    }
}

/// `createBranches(routeDef, base = "", stack = [], branches = [])`: every route's chain from the root, best first
pub fn createBranches(routeDefs: &[RouteDefinition], base: &str, stack: &mut Vec<RouteDescription>, branches: &mut Vec<Branch>) -> R<()> {
    for def in routeDefs {
        // absent and explicitly `undefined` paths are the same pathless route (the TS sets `def.path = ""`: the JS
        // edge writes it back to the JS object)
        let def = if def.path.is_none() { RouteDefinition { path: Some(RoutePath::One(String::new())), ..def.clone() } } else { def.clone() };
        let routes = createRoutes(&def, base)?;
        for route in routes {
            stack.push(route.clone());
            let children: Option<Vec<RouteDefinition>> = match &def.children {
                Some(RouteChildren::Lazy(_)) => return Err(lazyUnported()),
                Some(RouteChildren::One(c)) => Some(vec![(**c).clone()]),
                Some(RouteChildren::Many(c)) if !c.is_empty() => Some(c.clone()),
                _ => None,
            };
            match children {
                Some(children) => createBranches(&children, &route.pattern, stack, branches)?,
                None => { let branch = createBranch(stack.clone(), branches.len()); branches.push(branch) }
            }
            stack.pop();
        }
    }
    // Stack will be empty on final return
    if stack.is_empty() { branches.sort_by(|a, b| b.score.cmp(&a.score)) }
    Ok(())
}

/// `getRouteMatches(branches, location)`: the first branch's matches, or none
pub fn getRouteMatches(branches: &[Branch], location: &str) -> R<Vec<RouteMatch>> {
    for b in branches {
        if let Some(m) = (b.matcher)(location)? { return Ok(m) }
    }
    Ok(vec![])
}

/// `mergeParams(matches)`: every match's params, later ones over earlier
pub fn mergeParams(matches: &[RouteMatch]) -> Params {
    let params = Params::new();
    for m in matches { m.params.for_each(|k, v| params.set(k, v)) }
    params
}
