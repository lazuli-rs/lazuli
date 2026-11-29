//! Port of `src/types.ts` (Solid Router 2.0.1): the types the ported files use, so far `utils.ts`'s and the route
//! descriptions'. The rest comes with the files that use it (`RouteContext`, `RouterContext`, ...); the types that
//! only exist for TypeScript's checking (`PathParams`, `TypedPath`, `RouteProps`, ...) are Lazuli's `routes!` in Rust
//! (PORTING.md, phase 4).
use lazuli::signals::core::R;
use port::{Func, Map, RegExp, Value, URL};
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

#[cfg(not(limonite))]
impl port::Trace for PathMatch { fn trace(&self, t: &mut gcmodule::Tracer) { self.params.trace(t) } fn is_type_tracked() -> bool { true } }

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
    pub component: Option<RouteComponent>,
    /// `preload?: RoutePreloadFunc`
    pub preload: Option<RoutePreload>,
    pub matcher: Matcher,
    pub matchFilters: Option<MatchFilters>,
    /// `info?: RouteInfo`: the app's own data
    pub info: Option<Value>,
    /// present on the placeholder that stands in for an unresolved lazy subtree
    pub lazy: Option<port::Obj<LazyBoundary>>,
    /// the definition's `search` schema (the TS reads it off `route.key`, the definition itself)
    pub search: Option<StandardSchemaV1>,
}

/// `LazyBoundary`: a lazy subtree's resolution, shared per thunk
pub struct LazyBoundary {
    pub thunk: LazyRouteChildren,
    pub promise: std::cell::RefCell<Option<port::Promise<RouteDefs>>>,
    pub resolved: std::cell::RefCell<Option<Vec<RouteDefinition>>>,
    pub error: std::cell::RefCell<Option<port::Thrown>>,
    pub sweep: std::cell::Cell<bool>,
}
#[cfg(not(limonite))]
impl port::Trace for LazyBoundary {}
impl port::WeakKeyed for LazyBoundary {}

#[cfg(not(limonite))]
impl port::Trace for RouteDescription {
    fn trace(&self, t: &mut gcmodule::Tracer) {
        self.key.trace(t); self.component.trace(t); self.preload.trace(t); self.matcher.trace(t); self.matchFilters.trace(t); self.info.trace(t); self.search.trace(t);
    }
    fn is_type_tracked() -> bool { true }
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
    /// `() => import("./feature/routes")`: a lazy subtree
    Lazy(LazyRouteChildren),
}

/// `LazyRouteChildren`: what loads a lazy subtree's definitions. A Rust function giving a promise of them, or a
/// function value from elsewhere (on the web a JS function, which the JS edge calls: its module's `default` or
/// `routes`, or an array)
#[derive(Clone)]
pub enum LazyRouteChildren {
    Rust(Func<dyn Fn() -> R<port::Promise<RouteDefs>>>),
    Value(Value),
}
impl LazyRouteChildren {
    /// `Promise.resolve(thunk())`, as definitions
    pub fn load(&self) -> R<port::Promise<RouteDefs>> {
        match self {
            LazyRouteChildren::Rust(f) => f(),
            LazyRouteChildren::Value(v) => {
                let js = js_conversions().ok_or_else(|| port::Thrown::new(port::TypeError("lazuli-router: lazy route children that are not a Rust function need the JS edge (lazuli-signals-js)".into())))?;
                (js.lazyChildren)(v)
            }
        }
    }
}

/// Route definitions as one value (what a lazy subtree resolves to)
#[derive(Clone, Default)]
pub struct RouteDefs(pub Vec<RouteDefinition>);

/// `RouteDefinition`
#[derive(Clone)]
pub struct RouteDefinition {
    /// the definition itself, which its routes' `key` is (on the web, the JS object it came from)
    pub key: Value,
    /// (`undefined` and absent are the same pathless route: `createBranches` reads `None` as `""`)
    pub path: Option<RoutePath>,
    pub matchFilters: Option<MatchFilters>,
    /// `preload?: RoutePreloadFunc`
    pub preload: Option<RoutePreload>,
    pub children: Option<RouteChildren>,
    /// `component?: RouteSectionComponent`
    pub component: Option<RouteComponent>,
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

#[cfg(not(limonite))]
impl port::Trace for RouteMatch { fn trace(&self, t: &mut gcmodule::Tracer) { self.params.trace(t); self.route.trace(t) } fn is_type_tracked() -> bool { true } }

/// A branch's matcher: `(location: string) => RouteMatch[] | null`
pub type BranchMatcher = Func<dyn Fn(&str) -> R<Option<Vec<RouteMatch>>>>;

/// `Branch`
#[derive(Clone)]
pub struct Branch {
    pub routes: Vec<RouteDescription>,
    pub score: i64,
    pub matcher: BranchMatcher,
}
#[cfg(not(limonite))]
impl port::Trace for Branch { fn trace(&self, t: &mut gcmodule::Tracer) { self.routes.trace(t); self.matcher.trace(t) } fn is_type_tracked() -> bool { true } }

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
    /// (internal) which write this is: the TS tells writes apart by object identity (`read() !== next`, the settled
    /// set); a Rust value has none, so the integration numbers its writes
    pub _id: Option<u64>,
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

#[cfg(not(limonite))]
impl port::Trace for LocationChange { fn trace(&self, t: &mut gcmodule::Tracer) { self.state.trace(t) } fn is_type_tracked() -> bool { true } }

/// `LocationWrite`: a `LocationChange` whose `value` may be composed on the location the router is heading to
#[derive(Clone)]
pub enum WriteValue {
    Path(String),
    /// `(headed) => string | undefined`: resolved inside the integration's write (`setSearchParams`)
    Compose(Func<dyn Fn(&LocationChange) -> R<Option<String>>>),
}
#[derive(Clone)]
pub struct LocationWrite {
    pub value: WriteValue,
    pub replace: Option<bool>,
    pub scroll: Option<bool>,
    pub state: Option<Value>,
    pub rawPath: Option<String>,
    pub _navigation: Option<f64>,
}

/// `Intent`
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Intent { Initial, Native, Navigate, Preload }
impl Intent {
    pub fn name(self) -> &'static str { match self { Intent::Initial => "initial", Intent::Native => "native", Intent::Navigate => "navigate", Intent::Preload => "preload" } }
}

/// A reactive string read: `() => string`
pub type StringAccessor = Func<dyn Fn() -> R<String>>;

/// `Location`: each part a reactive read (the TS's getters); `query` the memo object of the search params
#[derive(Clone)]
pub struct Location {
    pub pathname: StringAccessor,
    pub search: StringAccessor,
    pub hash: StringAccessor,
    pub state: Func<dyn Fn() -> R<Value>>,
    /// `query: SearchParams`: an object whose every key is a memo (`createMemoObject`), or the integration's
    pub query: port::Object,
}
impl Location {
    pub fn pathname(&self) -> R<String> { (self.pathname)() }
    pub fn search(&self) -> R<String> { (self.search)() }
    pub fn hash(&self) -> R<String> { (self.hash)() }
    pub fn state(&self) -> R<Value> { (self.state)() }
    /// `key`: always `""` (the TS's)
    pub fn key(&self) -> String { String::new() }
}
#[cfg(not(limonite))]
impl port::Trace for Location {
    fn trace(&self, t: &mut gcmodule::Tracer) { self.pathname.trace(t); self.search.trace(t); self.hash.trace(t); self.state.trace(t); self.query.trace(t) }
    fn is_type_tracked() -> bool { true }
}

/// `RouteContext`: a matched route's place in the tree
#[derive(Clone)]
pub struct RouteContext {
    pub parent: Option<Rc<RouteContext>>,
    pub child: Rc<std::cell::RefCell<Option<Rc<RouteContext>>>>,
    pub pattern: String,
    /// `params: Params`: the memo object of the params so far
    pub params: port::Object,
    pub path: StringAccessor,
    pub outlet: Func<dyn Fn() -> R<Value>>,
    pub resolvePath: Func<dyn Fn(&str) -> R<Option<String>>>,
}
#[cfg(not(limonite))]
impl port::Trace for RouteContext {
    fn trace(&self, t: &mut gcmodule::Tracer) { self.params.trace(t); self.path.trace(t); self.outlet.trace(t); self.resolvePath.trace(t) }
    fn is_type_tracked() -> bool { true }
}

/// `RouterIntegration`: the location signal the router reads and writes, and what the history brings
#[derive(Clone)]
pub struct RouterIntegration {
    /// `signal: [get, set]`
    pub get: Func<dyn Fn() -> R<LocationChange>>,
    pub set: Func<dyn Fn(LocationWrite) -> R<()>>,
    /// whether a navigation write's settle has run (Solid's `onSettled` for the transition that carried it)
    pub settled: Option<Func<dyn Fn(&LocationChange) -> bool>>,
    pub utils: RouterUtilsPartial,
    /// `utils.paramsWrapper(getParams, branches)`
    pub paramsWrapper: Option<Func<dyn Fn(Func<dyn Fn() -> R<Params>>, Func<dyn Fn() -> R<Vec<Branch>>>) -> R<port::Object>>>,
    /// `utils.queryWrapper(getQuery)`
    pub queryWrapper: Option<Func<dyn Fn(Func<dyn Fn() -> R<port::Object>>) -> R<port::Object>>>,
}

/// `RouteSectionProps`: what a route's component gets
#[derive(Clone)]
pub struct RouteSectionProps {
    pub params: port::Object,
    pub location: Location,
    /// what the route's `preload` returned
    pub data: Value,
    /// `children`: the matched child route's outlet, read when it is rendered
    pub children: Func<dyn Fn() -> R<Value>>,
}

/// `RoutePreloadFuncArgs`
#[derive(Clone)]
pub struct RoutePreloadArgs {
    pub params: port::Object,
    pub location: Location,
    pub intent: Intent,
}

/// A route's component: a Rust function (an app's, `routes!`), or a component value from elsewhere (on the web, a
/// JS function: the JS edge gives it its props as the TS's object, through [`set_js_props`])
#[derive(Clone)]
pub enum RouteComponent {
    Rust(Func<dyn Fn(&RouteSectionProps) -> R<Value>>),
    Value(Value),
}

/// A route's `preload`: a Rust function, or a function value from elsewhere (the JS edge's, as for components)
#[derive(Clone)]
pub enum RoutePreload {
    Rust(Func<dyn Fn(&RoutePreloadArgs) -> R<Value>>),
    Value(Value),
}

#[cfg(not(limonite))]
impl port::Trace for RouteComponent { fn trace(&self, t: &mut gcmodule::Tracer) { match self { RouteComponent::Rust(f) => f.trace(t), RouteComponent::Value(v) => v.trace(t) } } fn is_type_tracked() -> bool { true } }
#[cfg(not(limonite))]
impl port::Trace for RoutePreload { fn trace(&self, t: &mut gcmodule::Tracer) { match self { RoutePreload::Rust(f) => f.trace(t), RoutePreload::Value(v) => v.trace(t) } } fn is_type_tracked() -> bool { true } }

/// How a component or preload value from elsewhere gets its argument: the JS edge installs these, turning the typed
/// props or args into the TS's JS objects (getters and all). Without them, such a value is refused.
pub struct JsConversions {
    pub props: Rc<dyn Fn(&RouteSectionProps) -> Value>,
    pub preloadArgs: Rc<dyn Fn(&RoutePreloadArgs) -> Value>,
    pub location: Rc<dyn Fn(&Location) -> Value>,
    /// a lazy subtree's thunk called, and what it resolves to as definitions
    pub lazyChildren: Rc<dyn Fn(&Value) -> R<port::Promise<RouteDefs>>>,
}
port::thread_local! { static JS: std::cell::RefCell<Option<Rc<JsConversions>>> = const { std::cell::RefCell::new(None) }; }
/// (the JS edge) how props, preload arguments and locations look to JS
pub fn set_js_conversions(c: JsConversions) { JS.with(|j| *j.borrow_mut() = Some(Rc::new(c))) }
pub fn js_conversions() -> Option<Rc<JsConversions>> { JS.with(|j| j.borrow().clone()) }

impl RouteComponent {
    /// `createComponent(component, props)`'s call
    pub fn call(&self, props: &RouteSectionProps) -> R<Value> {
        match self {
            RouteComponent::Rust(f) => f(props),
            RouteComponent::Value(v) => {
                let js = js_conversions().ok_or_else(|| port::Thrown::new(port::TypeError("lazuli-router: a route component that is not a Rust function needs the JS edge (lazuli-signals-js)".into())))?;
                let c: lazuli::universal::component::Component = Func::from_rc(Rc::new({ let v = v.clone(); move |p: Value| v.call(&Value::undefined(), &[p]) }));
                lazuli::universal::component::createComponent(&c, (js.props)(props))
            }
        }
    }
    /// `component.preload?.()`: a lazy component's code, loaded ahead
    pub fn preload(&self) -> R<()> {
        if let RouteComponent::Value(v) = self {
            if let Some(o) = port::Object::from_value(v) {
                let p = o.get(&port::PropertyKey::str("preload"))?;
                if p.is_function() { p.call(v, &[])?; }
            }
        }
        Ok(())
    }
}
impl RoutePreload {
    pub fn call(&self, args: &RoutePreloadArgs) -> R<Value> {
        match self {
            RoutePreload::Rust(f) => f(args),
            RoutePreload::Value(v) => {
                let js = js_conversions().ok_or_else(|| port::Thrown::new(port::TypeError("lazuli-router: a route preload that is not a Rust function needs the JS edge (lazuli-signals-js)".into())))?;
                v.call(&Value::undefined(), &[(js.preloadArgs)(args)])
            }
        }
    }
}

#[cfg(not(limonite))]
impl port::Trace for RouteDefs {}

/// `LinkPreloadContext`: what a link preload strategy gets from the router's native events. `anchor(evt)` is the
/// anchor the router manages on the event's path, with its URL; `url(a)` an anchor's URL when the router manages it;
/// `preload(url, data)` warms that URL's routes (their code, and with `data` their `preload` functions).
#[derive(Clone)]
pub struct LinkPreloadContext {
    pub anchor: Rc<dyn Fn(&dyn lazuli::universal::claims::RootEvent) -> Option<(lazuli::universal::claims::Element, URL)>>,
    pub url: Rc<dyn Fn(&lazuli::universal::claims::Element) -> Option<URL>>,
    pub preload: Rc<dyn Fn(&URL, bool) -> R<()>>,
}
/// `LinkPreload`: a link preload strategy for the router's `preloadLinks` (`intentPreload()`, `tapPreload()`,
/// `viewportPreload()`, `eagerPreload()`), run when the router sets up on the client
pub type LinkPreload = Func<dyn Fn(&LinkPreloadContext) -> R<()>>;

/// `Submission<T, U>`: a settled action's record (`router.submissions`), immutable: the list holds each as a `Value`
/// (`Value::new(submission)`), so the same record is the same value
#[derive(Clone)]
pub struct Submission {
    /// (Lazuli's) the record's identity: `clear` removes this one (the TS compares the objects)
    pub id: u64,
    pub input: Vec<Value>,
    pub result: Option<Value>,
    /// what it failed with (a `Value` holding the `Thrown`)
    pub error: Option<Value>,
    pub url: String,
    pub clear: Func<dyn Fn() -> R<()>>,
    /// Re-run the action with the same input; resolves to its result, like the original call
    pub retry: Func<dyn Fn() -> R<port::Promise<Value>>>,
}
#[cfg(not(limonite))]
impl port::Trace for Submission {
    fn trace(&self, t: &mut gcmodule::Tracer) {
        for v in &self.input { v.trace(t) }
        self.result.trace(t); self.error.trace(t); self.clear.trace(t); self.retry.trace(t);
    }
    fn is_type_tracked() -> bool { true }
}
