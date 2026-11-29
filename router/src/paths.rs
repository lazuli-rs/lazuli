//! Port of `src/paths.ts` (Solid Router 2.0.1): the typed paths' runtime. A node is a pathname: a static segment
//! descends (`node.segment("users")`, the TS's property access), a param binds (`node.param(2)`, a call with
//! arguments), and `to_href()` (the TS's zero-argument call and `toString`) or `search(..)` terminates to a string.
//! The runtime is tree-agnostic: it only builds strings. What may be built is the route tree's: `routes!` generates
//! a typed constructor per route over these nodes (the TS's `RoutePaths<R>` type).
//!
//! `href()` is the TS's `HREF` brand: the logical path, before `renderPath` decorates it for display (hash routing's
//! `#`), which `navigate` and `Router.match` route; `to_href()` is the display href for the DOM.
use crate::types::{MatchFilter, NavigateTo, SetSearchParams};
use crate::utils::{mergeSearchString, normalizePath};
use port::{encode_uri_component, Func, RegExp};
use std::fmt;

/// The history adapter's `renderPath` (hash routing prefixes `#`)
pub type RenderPath = Func<dyn Fn(&str) -> String>;

/// `encodeParam(value)`: a param's text, each `/`-separated part URI-encoded (a splat keeps its slashes)
pub fn encodeParam(value: &str) -> String { value.split('/').map(encode_uri_component).collect::<Vec<_>>().join("/") }

/// `int`: a match filter for integer segments (`routes!` types the param as a number)
pub fn int() -> MatchFilter { MatchFilter::RegExp(std::rc::Rc::new(RegExp::new(r"^-?\d+$", "").expect("a regex"))) }

/// A paths node
#[derive(Clone)]
pub struct Path { pathname: String, render: Option<RenderPath> }

impl Path {
    /// `node.prop`: a static segment
    pub fn segment(&self, s: &str) -> Path { Path { pathname: format!("{}/{s}", self.pathname), render: self.render.clone() } }
    /// `node(param)`: a param, encoded (chainable: a param-only call stays a node)
    pub fn param(&self, value: impl fmt::Display) -> Path {
        Path { pathname: format!("{}/{}", self.pathname, encodeParam(&value.to_string())), render: self.render.clone() }
    }
    /// `toHref(pathname, suffix)`
    fn toHref(&self, suffix: &str) -> String {
        let p = if self.pathname.is_empty() { "/" } else { &self.pathname };
        (match &self.render { Some(r) => r(p), None => p.to_string() }) + suffix
    }
    /// `node()` / `String(node)`: the display href
    pub fn to_href(&self) -> String { self.toHref("") }
    /// `node({ ...search }, hash?)`: a search object terminates; an optional hash may follow
    pub fn search(&self, params: &SetSearchParams, hash: Option<&str>) -> String {
        let hash = hash.map(|h| format!("#{h}")).unwrap_or_default();
        self.toHref(&(mergeSearchString("", params) + &hash))
    }
    /// `node[HREF]`: the logical path (what `navigate` and `Router.match` route)
    pub fn href(&self) -> String { if self.pathname.is_empty() { "/".into() } else { self.pathname.clone() } }
}
impl fmt::Display for Path { fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result { f.write_str(&self.to_href()) } }
/// a node routes by its logical path (`navigate(paths.users(2))`)
impl From<Path> for NavigateTo { fn from(p: Path) -> NavigateTo { NavigateTo::Path(p.href()) } }
impl From<&Path> for NavigateTo { fn from(p: &Path) -> NavigateTo { NavigateTo::Path(p.href()) } }

/// `href={node}` in `view!`: the display href
impl lazuli::view::AttrValue for Path { fn to_attr(&self) -> port::Value { port::Value::with_eq(self.to_href()) } }
impl lazuli::view::Attr for Path {
    fn set_on(self, r: &lazuli::universal::Renderer, node: &port::Value, name: &'static str) -> lazuli::signals::core::R<()> {
        r.setProp(node, name, port::Value::with_eq(self.to_href()), &port::Value::undefined()).map(|_| ())
    }
}

/// `createPathsProxy(renderPath?, base?)`: the root node, instance-scoped: `renderPath` comes from the router's
/// history adapter, and `base` is baked into every produced path
pub fn createPathsProxy(renderPath: Option<RenderPath>, base: &str) -> Path {
    Path { pathname: normalizePath(base, false), render: renderPath }
}
