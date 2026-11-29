//! Port of `src/types.ts` (Solid Router 2.0.1): the types the ported files use, so far `utils.ts`'s and the route
//! descriptions'. The rest comes with the files that use it (`RouteContext`, `RouterContext`, ...); the types that
//! only exist for TypeScript's checking (`PathParams`, `TypedPath`, `RouteProps`, ...) are Lazuli's `routes!` in Rust
//! (PORTING.md, phase 4).
use lazuli::signals::core::R;
use port::{Func, Map, RegExp, Value};
use std::rc::Rc;

/// `Params = Record<string, string | undefined>`: a match's params, in the order they were matched
pub type Params = Map<String, String>;

/// A search param's value: `string | string[]` (a key given once, or several times)
#[derive(Clone, Debug, PartialEq)]
pub enum SearchValue { One(String), Many(Vec<String>) }

#[cfg(not(limonite))]
impl port::Trace for SearchValue { fn is_type_tracked() -> bool { false } }

/// `SearchParams = Record<string, string | string[] | undefined>`
pub type SearchParams = Map<String, SearchValue>;

/// A value to set a search param to: `SetSearchParams`' `string | string[] | number | number[] | boolean | boolean[] |
/// null | undefined`, each already as `String(v)` (the JS edge converts; `None` is `null`/`undefined`)
#[derive(Clone, Debug, PartialEq)]
pub enum SetSearchValue { None, One(String), Many(Vec<String>) }

/// `SetSearchParams`: in the order its keys were given (`Object.entries`)
pub type SetSearchParams = Vec<(String, SetSearchValue)>;

/// `MatchFilter = readonly string[] | RegExp | ((s: string) => boolean)`, and the plain string a static segment is
/// matched against (`matchSegment`'s `string | MatchFilter`)
#[derive(Clone)]
pub enum MatchFilter {
    Str(String),
    List(Vec<String>),
    RegExp(Rc<RegExp>),
    /// (an app's function: what it throws, `matchSegment` throws)
    Fn(Func<dyn Fn(&str) -> R<bool>>),
}

#[cfg(not(limonite))]
impl port::Trace for MatchFilter {
    fn trace(&self, t: &mut gcmodule::Tracer) { if let MatchFilter::Fn(f) = self { f.trace(t) } }
    fn is_type_tracked() -> bool { true }
}

/// `MatchFilters`: a filter per param name
pub type MatchFilters = Map<String, MatchFilter>;

/// `PathMatch`
#[derive(Clone)]
pub struct PathMatch {
    pub params: Params,
    pub path: String,
}

/// A route's matcher: `(location: string) => PathMatch | null` (a filter can throw)
pub type Matcher = Func<dyn Fn(&str) -> R<Option<PathMatch>>>;

/// `RouteDescription`
#[derive(Clone)]
pub struct RouteDescription {
    /// `key: unknown`: the definition it was made from
    pub key: Value,
    pub originalPath: String,
    pub pattern: String,
    /// `component?: Component<RouteSectionProps>`
    pub component: Option<Value>,
    /// `preload?: RoutePreloadFunc`
    pub preload: Option<Value>,
    pub matcher: Matcher,
    pub matchFilters: Option<MatchFilters>,
    /// `info?: RouteInfo`: the app's own data
    pub info: Option<Value>,
    // `lazy?: LazyBoundary`: lazy subtrees come with phase 2
}

/// `StandardSchemaResult<Output>`: a value, or issues
#[derive(Clone)]
pub enum StandardSchemaResult { Value(Value), Issues(Vec<String>) }

/// `StandardSchemaV1`'s validator (`schema["~standard"].validate`): synchronous here, as `validateSearch` requires
pub type StandardSchemaV1 = Func<dyn Fn(&Value) -> R<StandardSchemaResult>>;

/// A route definition's `path`: `string | string[]`
#[derive(Clone, Debug, PartialEq)]
pub enum RoutePath { One(String), Many(Vec<String>) }

/// A route definition's `children`: `RouteDefinition | readonly RouteDefinition[] | LazyRouteChildren`
#[derive(Clone)]
pub enum RouteChildren {
    One(Box<RouteDefinition>),
    Many(Vec<RouteDefinition>),
    /// `() => import("./feature/routes")`: a lazy subtree (phase 2)
    Lazy(Value),
}

/// `RouteDefinition`
#[derive(Clone)]
pub struct RouteDefinition {
    /// the definition itself, which its routes' `key` is (on the web, the JS object it came from)
    pub key: Value,
    /// (`undefined` and absent are the same pathless route: `createBranches` reads `None` as `""`)
    pub path: Option<RoutePath>,
    pub matchFilters: Option<MatchFilters>,
    /// `preload?: RoutePreloadFunc`
    pub preload: Option<Value>,
    pub children: Option<RouteChildren>,
    /// `component?: RouteSectionComponent`
    pub component: Option<Value>,
    /// `search?: StandardSchemaV1`
    pub search: Option<StandardSchemaV1>,
    pub info: Option<Value>,
}

/// `RouteMatch extends PathMatch { route }`
#[derive(Clone)]
pub struct RouteMatch {
    pub params: Params,
    pub path: String,
    pub route: RouteDescription,
}

/// A branch's matcher: `(location: string) => RouteMatch[] | null`
pub type BranchMatcher = Func<dyn Fn(&str) -> R<Option<Vec<RouteMatch>>>>;

/// `Branch`
#[derive(Clone)]
pub struct Branch {
    pub routes: Vec<RouteDescription>,
    pub score: i64,
    pub matcher: BranchMatcher,
}

/// `NavigateOptions` (all optional: `Partial<NavigateOptions>`, which is what callers give)
#[derive(Clone, Default)]
pub struct NavigateOptions {
    /// resolve the target like an href (leading `/`: under the base; else against the current location); `false`:
    /// the string is the final path. Defaults to `true`.
    pub resolve: Option<bool>,
    pub replace: Option<bool>,
    pub scroll: Option<bool>,
    pub state: Option<Value>,
}

/// Where `navigate` goes: a path, or a number of steps in the history
#[derive(Clone, Debug, PartialEq)]
pub enum NavigateTo { Path(String), Delta(f64) }

/// `Navigator`: `(to: string | number, options?: Partial<NavigateOptions>) => void`
pub type Navigator = Func<dyn Fn(NavigateTo, Option<NavigateOptions>) -> R<()>>;

/// `LocationChange`
#[derive(Clone, Default)]
pub struct LocationChange {
    pub value: String,
    pub replace: Option<bool>,
    pub scroll: Option<bool>,
    pub state: Option<Value>,
    pub rawPath: Option<String>,
    /// (internal) positive for programmatic navigation depth; `-1` for native history
    pub _navigation: Option<f64>,
}

/// What a history's `get` gives: `string | LocationChange`
#[derive(Clone)]
pub enum HistoryValue { Path(String), Change(LocationChange) }

/// What `init` is given: `(value?: string | LocationChange) => void`
pub type HistoryNotify = Func<dyn Fn(Option<HistoryValue>) -> R<()>>;

/// `BeforeLeaveEventArgs`: what a leave listener gets. `defaultPrevented` is shared by every listener of one
/// `confirm`, so earlier listeners see later ones' `preventDefault`.
#[derive(Clone)]
pub struct BeforeLeaveEventArgs {
    /// the location being left (the listener's)
    pub from: Value,
    pub to: NavigateTo,
    pub options: Option<NavigateOptions>,
    pub prevented: Rc<std::cell::Cell<bool>>,
    /// `retry(force?)`: the same navigation again; with `force`, without asking the listeners
    pub retry: Func<dyn Fn(Option<bool>) -> R<()>>,
}
impl BeforeLeaveEventArgs {
    /// `defaultPrevented`
    pub fn defaultPrevented(&self) -> bool { self.prevented.get() }
    /// `preventDefault()`
    pub fn preventDefault(&self) { self.prevented.set(true) }
}

/// `BeforeLeaveListener`
#[derive(Clone)]
pub struct BeforeLeaveListener {
    pub listener: Func<dyn Fn(&BeforeLeaveEventArgs) -> R<()>>,
    /// the `Location` the listener's component had (`useLocation()`): `from` in its events
    pub location: Value,
    pub navigate: Navigator,
}

/// `BeforeLeaveSlot`: `{ current?: BeforeLeaveLifecycle }`, filled the first time a leave is guarded
pub type BeforeLeaveSlot = Rc<std::cell::RefCell<Option<crate::lifecycle::BeforeLeaveLifecycle>>>;

/// `Partial<RouterUtils>`: what a history adapter may bring
#[derive(Clone, Default)]
pub struct RouterUtilsPartial {
    pub renderPath: Option<Func<dyn Fn(&str) -> String>>,
    pub parsePath: Option<Func<dyn Fn(&str) -> R<String>>>,
    pub go: Option<Func<dyn Fn(f64) -> R<()>>>,
    pub beforeLeave: Option<BeforeLeaveSlot>,
}
