//! Port of `src/utils.ts` (Solid Router 2.0.1): paths, matching, search params, the memo object.
//!
//! Regular expressions are `limonite-port`'s `RegExp` (JS's on the web, an ECMAScript engine natively), made once per
//! thread as the TypeScript's module-level literals are. A `RegExpMatch`'s `index` counts UTF-16 code units, as JS's
//! does: [`slice16`] slices by them.
use crate::types::{MatchFilter, MatchFilters, Params, PathMatch, RouteDescription, SearchParams, SearchValue, SetSearchParams, SetSearchValue, StandardSchemaResult, StandardSchemaV1, Matcher};
use lazuli::signals::core::owner::getOwner;
use lazuli::signals::core::types::N;
use lazuli::signals::core::{core::runWithOwner, R};
use lazuli::signals::signals::{createMemo, SourceAccessor};
use port::{decode_uri_component, Descriptor, Func, Map, Object, PropertyKey, Proxy, ProxyHandler, RegExp, Thrown, URLSearchParams, Value, URL};
use std::rc::Rc;

/// A regular expression literal: made the first time it is used on this thread (a module-level `const` in the TS)
macro_rules! re {
    ($name:ident, $pattern:expr, $flags:expr) => {
        fn $name() -> Rc<RegExp> {
            port::thread_local! { static R: Rc<RegExp> = Rc::new(RegExp::new($pattern, $flags).expect(concat!("utils.rs: the regular expression ", stringify!($name)))); }
            R.with(Rc::clone)
        }
    };
}

re!(hasSchemeRegex, r"^(?:[a-z0-9]+:)?\/\/", "i");
re!(trimPathRegex, r"^\/+|(\/)\/+$", "g");
pub const mockBase: &str = "http://sr";

/// `s.slice(start, end)` with UTF-16 indices (what `RegExpMatch::index` counts)
fn slice16(s: &str, start: usize, end: Option<usize>) -> String {
    let units: Vec<u16> = s.encode_utf16().collect();
    let end = end.unwrap_or(units.len()).min(units.len());
    String::from_utf16_lossy(&units[start.min(end)..end])
}
fn len16(s: &str) -> usize { s.encode_utf16().count() }

/// `normalizePath(path, omitSlash = false)`
pub fn normalizePath(path: &str, omitSlash: bool) -> String {
    re!(queryOrHash, r"^[?#]", "");
    let s = trimPathRegex().replace(path, "$1");
    if s.is_empty() { return String::new() }
    if omitSlash || queryOrHash().test(&s) { s } else { format!("/{s}") }
}

/// `split(/[?#]/, 1)[0]`
fn beforeQuery(path: &str) -> String {
    re!(queryOrHashAnywhere, r"[?#]", "");
    queryOrHashAnywhere().split(path, Some(1)).into_iter().next().flatten().unwrap_or_default()
}

/// Whether this is a server's render (`isServer` from `@solidjs/web`, there a build constant): the facade's
/// `render_to_string` is, or a server said so with [`set_server`]
pub fn isServer() -> bool { SERVER.with(|s| s.get()) || lazuli::view::isServer() }
port::thread_local! { static SERVER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
/// (a server rendering pages) `isServer` is true on this thread
pub fn set_server(on: bool) { SERVER.with(|s| s.set(on)) }

/// Pathname stripped of search/hash and trailing slash, percent-encoded the way `URL` (and so `location.pathname`)
/// reports it, lowercased: the form link matching compares. Raw and encoded spellings (`/café`, `/caf%C3%A9`) meet;
/// escapes are never decoded, so `%2F` is not a path separator.
pub fn comparablePath(path: &str) -> String {
    re!(trailingSlash, r"\/$", "");
    let p = normalizePath(&beforeQuery(path), false);
    let pathname = if isServer() && isPlainPath(&p) { p } else {
        // (`mockBase + p` always parses: an http URL with a path)
        URL::new(&format!("{mockBase}{p}"), None).map(|u| u.pathname()).unwrap_or(p)
    };
    trailingSlash().replace(&pathname.to_lowercase(), "")
}

// characters `URL` keeps verbatim in a special-scheme path (no `%`, `\`)
re!(plainPathRegex, r"^[\w\-.~!$&'()*+,;=:@/]*$", "");
re!(dotSegmentRegex, r"(?:^|\/)\.\.?(?:\/|$)", "");
// a root-relative href whose path and query `URL` would keep verbatim
re!(plainHrefRegex, r"^(\/(?![/\\])[\w\-.~!$&'()*+,;=:@/]*)(?:\?([\w\-.~!$&()*+,;=:@/?]*))?(?:#|$)", "");

fn hasDotSegment(path: &str) -> bool { path.contains("/.") && dotSegmentRegex().test(path) }

/// Whether `URL` would report this pathname unchanged, so it can skip the parse.
fn isPlainPath(path: &str) -> bool { plainPathRegex().test(path) && !hasDotSegment(path) }

/// What [`plainHref`] gives: a root-relative href's pathname, search and comparable path
#[derive(Clone, Debug, PartialEq)]
pub struct PlainHref { pub pathname: String, pub search: String, pub comparable: String }

/// A root-relative href's pathname, search and comparable path, or `None` if `URL` would change them.
pub fn plainHref(href: &str) -> Option<PlainHref> {
    re!(trailingSlashes, r"\/+$", "");
    let m = plainHrefRegex().exec(href)?;
    let pathname = m.get(1).unwrap_or_default().to_string();
    if hasDotSegment(&pathname) { return None }
    let comparable = (if pathname.ends_with('/') { trailingSlashes().replace(&pathname, "") } else { pathname.clone() }).to_lowercase();
    let search = match m.get(2) { Some(q) if !q.is_empty() => format!("?{q}"), _ => String::new() };
    Some(PlainHref { pathname, search, comparable })
}

/// Whether a URL path (query and hash ignored) is the router's base path or under it, on a segment boundary: base
/// `/app` covers `/app`, `/app/` and `/app/x`, not `/apple`. Case-insensitive; no base (`""` or `/`) covers every path.
pub fn isUnderBase(pathname: &str, base: &str) -> bool {
    re!(trailingSlashes, r"\/+$", "");
    let b = trailingSlashes().replace(&base.to_lowercase(), "");
    let p = beforeQuery(pathname).to_lowercase();
    b.is_empty() || p.is_empty() || p == b || p.starts_with(&format!("{b}/"))
}

/// A query string as an order-independent comparable string.
fn comparableQuery(search: &str) -> String {
    let params = URLSearchParams::parse(search);
    params.sort();
    params.to_string()
}

/// A link's state: [`linkMatcher`]'s answer
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LinkState { pub active: bool, pub current: bool }

/// What [`linkMatcher`] returns: `(target, path = comparablePath(target))`
pub type LinkMatch = Rc<dyn Fn(Option<&str>, Option<String>) -> LinkState>;

/// The link-state rule shared by claimed anchors and `useLinkState`, bound to a location so links matched against
/// the same one share its parse. The returned matcher takes a link's already-resolved target (path, optional query
/// and hash):
///
/// - `current`: same pathname and same query (parameter order and hash aside)
/// - `active`: same pathname or one under it; the router's root (`base`, or `/` without one) only matches exactly,
///   since it is a prefix of every page. `end` makes every link exact-only.
pub fn linkMatcher(pathname: &str, search: &str, base: &str, end: Option<bool>) -> LinkMatch {
    let loc = comparablePath(pathname);
    let root = comparablePath(base);
    let search = search.to_string();
    let end = end.unwrap_or(false);
    Rc::new(move |target: Option<&str>, path: Option<String>| {
        let Some(target) = target else { return LinkState { active: false, current: false } };
        let path = path.unwrap_or_else(|| comparablePath(target));
        if loc != path {
            return LinkState { active: !end && !path.is_empty() && path != root && loc.starts_with(&format!("{path}/")), current: false };
        }
        let hashless = target.split('#').next().unwrap_or_default();
        let q = hashless.find('?');
        LinkState { active: true, current: comparableQuery(&search) == comparableQuery(q.map(|q| &hashless[q..]).unwrap_or("")) }
    })
}

/// `resolvePath(base, path, from?)`
pub fn resolvePath(base: &str, path: &str, from: Option<&str>) -> Option<String> {
    if hasSchemeRegex().test(path) {
        return None;
    }
    let basePath = normalizePath(base, false);
    let fromPath = from.map(|f| normalizePath(f, false)).filter(|f| !f.is_empty());
    // A leading "/" is a full document path: the base is never added to it
    let result = if path.starts_with('/') {
        String::new()
    } else {
        match fromPath {
            None => basePath,
            Some(fromPath) if !fromPath.to_lowercase().starts_with(&basePath.to_lowercase()) => basePath + &fromPath,
            Some(fromPath) => fromPath,
        }
    };
    let omit = result.is_empty();
    Some((if omit { "/".to_string() } else { result }) + &normalizePath(path, omit))
}

/// `invariant(value, message)`: the value, or `throw new Error(message)`
pub fn invariant<T>(value: Option<T>, message: &str) -> R<T> {
    value.ok_or_else(|| Thrown::new(lazuli::signals::core::error::JsError(message.to_string())))
}

/// `joinPaths(from, to)`
pub fn joinPaths(from: &str, to: &str) -> String {
    re!(trailingSplat, r"\/*(\*.*)?$", "g");
    trailingSplat().replace(&normalizePath(from, false), "") + &normalizePath(to, false)
}

/// Run a Standard Schema synchronously, the only mode search params support. (An async validator, a promise, is
/// the JS edge's to refuse, as the TS does: "Async Standard Schema validation is not supported for search params".)
pub fn validateSearch(schema: &StandardSchemaV1, raw: &Value) -> R<StandardSchemaResult> {
    schema(raw)
}

/// `extractSearchParams(url)`: each key once, a key given several times as its values in order
pub fn extractSearchParams(url: &URL) -> SearchParams {
    let params: SearchParams = Map::new();
    url.search_params().for_each(|value, key| {
        match params.get(&key) {
            Some(SearchValue::Many(mut all)) => { all.push(value); params.set(key, SearchValue::Many(all)); }
            Some(SearchValue::One(first)) => params.set(key, SearchValue::Many(vec![first, value])),
            None => params.set(key, SearchValue::One(value)),
        }
    });
    // (the TS spreads the null-prototype object into a plain one to keep `__proto__` an own property: a Map has no
    // prototype to confuse it with)
    params
}

/// `createMatcher(path, partial?, matchFilters?)`
pub fn createMatcher(path: &str, partial: Option<bool>, matchFilters: Option<MatchFilters>) -> Matcher {
    let mut halves = path.splitn(2, "/*");
    let pattern = halves.next().unwrap_or_default().to_string();
    let splat: Option<String> = halves.next().map(String::from);
    let segments: Vec<String> = pattern.split('/').filter(|s| !s.is_empty()).map(String::from).collect();
    let len = segments.len();
    let partial = partial.unwrap_or(false);

    Func::from_rc(Rc::new(move |location: &str| -> R<Option<PathMatch>> {
        let mut locSegments: Vec<String> = location.split('/').map(String::from).collect();
        // tolerate a single leading and trailing slash, but reject empty interior segments so `/foo//bar` doesn't
        // silently match `/foo/bar` (#567)
        if locSegments.first().is_some_and(|s| s.is_empty()) { locSegments.remove(0); }
        if locSegments.last().is_some_and(|s| s.is_empty()) { locSegments.pop(); }
        if locSegments.iter().any(|s| s.is_empty()) { return Ok(None) }
        let lenDiff = locSegments.len() as isize - len as isize;
        if lenDiff < 0 || (lenDiff > 0 && splat.is_none() && !partial) {
            return Ok(None);
        }

        let mut m = PathMatch { path: if len > 0 { String::new() } else { "/".into() }, params: Params::new() };
        let filters = matchFilters.as_ref();

        for (i, segment) in segments.iter().enumerate() {
            let dynamic = segment.starts_with(':');
            let locSegment = if dynamic { locSegments[i].clone() } else { locSegments[i].to_lowercase() };
            let key = if dynamic { segment[1..].to_string() } else { segment.to_lowercase() };

            if dynamic {
                let value = decodeParam(&locSegment);
                if matchSegment(&value, filters.and_then(|f| f.get(&key)).as_ref())? {
                    m.params.set(key, value);
                } else {
                    return Ok(None);
                }
            } else if !matchSegment(&locSegment, Some(&MatchFilter::Str(key)))? {
                return Ok(None);
            }
            m.path += &format!("/{locSegment}");
        }

        // (`if (splat)`: a splat with a name; a bare `/*` matches the rest without a param)
        if let Some(splat) = splat.as_ref().filter(|s| !s.is_empty()) {
            let remainder = if lenDiff != 0 {
                locSegments[locSegments.len() - lenDiff as usize..].iter().map(|s| decodeParam(s)).collect::<Vec<_>>().join("/")
            } else { String::new() };
            if matchSegment(&remainder, filters.and_then(|f| f.get(splat)).as_ref())? {
                m.params.set(splat.clone(), remainder);
            } else {
                return Ok(None);
            }
        }

        Ok(Some(m))
    }))
}

// Params are decoded per segment after matching, so an encoded `%2F` can't split a segment (#220) and `paths`
// round-trips. A malformed escape stays raw.
fn decodeParam(segment: &str) -> String {
    decode_uri_component(segment).unwrap_or_else(|_| segment.to_string())
}

// a string filter is the segment itself; anything else not listed never matches
fn matchSegment(input: &str, filter: Option<&MatchFilter>) -> R<bool> {
    Ok(match filter {
        None => true,
        Some(MatchFilter::Fn(f)) => f(input)?,
        Some(MatchFilter::List(list)) => list.iter().any(|s| s == input),
        Some(MatchFilter::RegExp(re)) => re.test(input),
        Some(MatchFilter::Str(s)) => s == input,
    })
}

/// `scoreRoute(route)`
pub fn scoreRoute(route: &RouteDescription) -> i64 {
    let mut halves = route.pattern.splitn(2, "/*");
    let pattern = halves.next().unwrap_or_default();
    let splat = halves.next();
    let segments: Vec<&str> = pattern.split('/').filter(|s| !s.is_empty()).collect();
    segments.iter().fold(segments.len() as i64 - if splat.is_none() { 0 } else { 1 }, |score, segment| score + if segment.starts_with(':') { 2 } else { 3 })
}

/// `createMemoObject(fn)`: an object whose every property is a memo of `fn()[property]`, made the first time it is
/// read, under the owner that made the object
pub fn createMemoObject(f: Func<dyn Fn() -> R<Object>>) -> Object {
    Proxy::new(&Object::new(), Rc::new(MemoObject { f, map: Map::new(), owner: getOwner() }))
}

struct MemoObject {
    f: Func<dyn Fn() -> R<Object>>,
    map: Map<PropertyKey, SourceAccessor>,
    owner: Option<N>,
}
impl ProxyHandler for MemoObject {
    fn get(&self, _: &Object, property: &PropertyKey, _: &Value) -> R<Value> {
        if !self.map.has(property) {
            let (f, key) = (self.f.clone(), property.clone());
            runWithOwner(self.owner.clone(), || {
                let memo = createMemo(Func::from_rc(Rc::new(move |_| f()?.get(&key))), None)?;
                self.map.set(property.clone(), memo);
                Ok(())
            })?;
        }
        self.map.get(property).expect("createMemoObject: the memo just made").get()
    }
    fn get_own_property_descriptor(&self, _: &Object, _: &PropertyKey) -> R<Option<Descriptor>> {
        Ok(Some(Descriptor { value: None, get: None, set: None, writable: None, enumerable: Some(true), configurable: Some(true) }))
    }
    fn own_keys(&self, _: &Object) -> R<Vec<PropertyKey>> { (self.f)()?.own_keys() }
    fn has(&self, _: &Object, property: &PropertyKey) -> R<bool> { (self.f)()?.has(property) }
    #[cfg(not(limonite))]
    fn trace(&self, t: &mut gcmodule::Tracer) {
        use port::Trace;
        self.f.trace(t);
        self.map.trace(t);
        self.owner.trace(t);
    }
}

/// `mergeSearchString(search, params)`: `search` with `params` set (a list: each value), and unset where a value is
/// empty (`null`, `undefined`, `""`, `[]`)
pub fn mergeSearchString(search: &str, params: &SetSearchParams) -> String {
    let merged = URLSearchParams::parse(search);
    for (key, value) in params {
        match value {
            SetSearchValue::None => merged.delete(key, None),
            SetSearchValue::One(v) if v.is_empty() => merged.delete(key, None),
            SetSearchValue::Many(vs) if vs.is_empty() => merged.delete(key, None),
            SetSearchValue::Many(vs) => {
                // Delete all instances of the key before appending
                merged.delete(key, None);
                for v in vs { merged.append(key, v) }
            }
            SetSearchValue::One(v) => merged.set(key, v),
        }
    }
    let s = merged.to_string();
    if s.is_empty() { s } else { format!("?{s}") }
}

/// `expandOptionals(pattern)`: every pattern an optional param (`:id?`) stands for
pub fn expandOptionals(pattern: &str) -> Vec<String> {
    re!(firstOptional, r"(\/?\:[^\/]+)\?", "");
    re!(leadingOptional, r"^(\/\:[^\/]+)\?", "");
    let Some(m) = firstOptional().exec(pattern) else { return vec![pattern.to_string()] };

    let mut prefix = slice16(pattern, 0, Some(m.index));
    let mut suffix = slice16(pattern, m.index + len16(m.as_str()), None);
    let mut prefixes = vec![prefix.clone()];
    prefix += m.get(1).unwrap_or_default();
    prefixes.push(prefix.clone());

    // This section handles adjacent optional params. We don't actually want all permuations since that will lead
    // to equivalent routes which have the same number of params. For example `/:a?/:b?/:c`? only has the unique
    // expansion: `/`, `/:a`, `/:a/:b`, `/:a/:b/:c` and we can discard `/:b`, `/:c`, `/:b/:c` by building them up in
    // order and not recursing. This also helps ensure predictability where earlier params have precidence.
    while let Some(m) = leadingOptional().exec(&suffix) {
        prefix += m.get(1).unwrap_or_default();
        prefixes.push(prefix.clone());
        suffix = slice16(&suffix, len16(m.as_str()), None);
    }

    expandOptionals(&suffix).into_iter().fold(vec![], |mut results, expansion| {
        results.extend(prefixes.iter().map(|p| format!("{p}{expansion}")));
        results
    })
}

// `setFunctionName(obj, value)`: names a JS function for devtools. Rust functions have no runtime name to set: its
// callers (lazy route components, phase 2) name what they make where Rust can.

/// A throw with no caller to take it (an action's settled hook): JS rethrows it on its own microtask, where it is
/// reported as uncaught; natively the same (a throw out of a microtask is uncaught: a panic)
pub fn rethrowLater(e: port::Thrown) {
    #[cfg(limonite)]
    {
        #[allow(improper_ctypes)]
        unsafe extern "C" { #[link_name = "js:= (queueMicrotask(() => { throw $0; }), undefined)"] fn later(e: port::web::Js); }
        unsafe { later(port::web::thrown_to_js(e)) }
    }
    #[cfg(not(limonite))]
    port::queue_microtask(move || panic!("uncaught (in microtask): {e:?}"));
}
