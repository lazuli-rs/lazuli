//! Props objects, as Solid's components take them: what a component written over props objects (the Kobalte port's
//! model, `ui/PORTING.md`) reads and passes on. `props!` builds what Solid's compiler makes of a component's JSX
//! props: `props!{ "as": "hr", "role" => role(), ..others }` is `merge({ as: "hr", get role() { return role() } },
//! others)`, the entries in the order written, a later one winning per key. A getter is read where it is used (in an
//! attribute's effect, inside the component), so what it reads keeps that place up to date.
use crate::view::Rest;
use lazuli_signals::core::types::WriteArg;
use lazuli_signals::signals::Setter;
use lazuli_signals::store::utils::PropsSource;
use port::{Descriptor, Func, Object, PropertyKey, Value};
use std::rc::Rc;

type R<T> = Result<T, port::Thrown>;

/// A value as a prop: the value itself (`Value`, an `Object`, an array), text, a number, a boolean; `None` is
/// `undefined`
pub trait IntoProp { fn into_prop(self) -> Value; }
impl IntoProp for Value { fn into_prop(self) -> Value { self } }
impl IntoProp for &Value { fn into_prop(self) -> Value { self.clone() } }
impl IntoProp for Object { fn into_prop(self) -> Value { self.to_value() } }
impl IntoProp for &str { fn into_prop(self) -> Value { Value::with_eq(self.to_string()) } }
impl IntoProp for String { fn into_prop(self) -> Value { Value::with_eq(self) } }
impl IntoProp for bool { fn into_prop(self) -> Value { Value::with_eq(self) } }
impl IntoProp for f64 { fn into_prop(self) -> Value { Value::with_eq(self) } }
impl IntoProp for i32 { fn into_prop(self) -> Value { Value::with_eq(self as f64) } }
impl IntoProp for u32 { fn into_prop(self) -> Value { Value::with_eq(self as f64) } }
impl IntoProp for usize { fn into_prop(self) -> Value { Value::with_eq(self as f64) } }
/// `[a, b]`: an array value (a ref's list of callbacks, `ref={[setRef, props.ref]}`)
impl IntoProp for Vec<Value> { fn into_prop(self) -> Value { let a = port::Array::new(); for v in self { a.push(v) } Value::new(a) } }
impl<T: IntoProp> IntoProp for Option<T> { fn into_prop(self) -> Value { self.map_or_else(Value::undefined, IntoProp::into_prop) } }
/// What a getter returns: a prop's value, or a read that may throw (`get(&props, "x")`), thrown where the prop is read
pub trait PropResult { fn into_prop_result(self) -> R<Value>; }
impl<T: IntoProp> PropResult for T { fn into_prop_result(self) -> R<Value> { Ok(self.into_prop()) } }
impl<T: IntoProp> PropResult for R<T> { fn into_prop_result(self) -> R<Value> { self.map(IntoProp::into_prop) } }

/// `props[key]` (a plain object, a `merge`/`omit` view, a store; anything else has no props: `undefined`)
pub fn get(props: &Value, key: &str) -> R<Value> {
    match Object::from_value(props) { Some(o) => o.get(&PropertyKey::str(key)), None => Ok(Value::undefined()) }
}
/// `props[key]` as text (`None`: not a string)
pub fn get_str(props: &Value, key: &str) -> R<Option<String>> { Ok(get(props, key)?.as_string()) }
/// `merge(...sources)`: one live view, a later source winning per key (a function source is a memo of an object:
/// a function value, or a Rust accessor, `..Value::new::<Accessor>(dataset)` as Solid spreads `{...dataset()}`)
pub fn merge(sources: Vec<Value>) -> R<Value> {
    let s: Vec<PropsSource> = sources.into_iter().map(|v| {
        if v.is::<lazuli_signals::signals::Accessor>() { PropsSource::Fn(v.get::<lazuli_signals::signals::Accessor>()) }
        else if v.is::<lazuli_signals::signals::SourceAccessor>() { PropsSource::Fn(v.get::<lazuli_signals::signals::SourceAccessor>().to_fn()) }
        else { PropsSource::Value(v) }
    }).collect();
    lazuli_signals::store::utils::merge(&s)
}
/// `omit(props, ...keys)`: a live view without those keys
pub fn omit(props: &Value, keys: &[&str]) -> R<Value> {
    Ok(lazuli_signals::store::utils::omit(&PropsSource::Value(props.clone()), keys.iter().map(|k| PropertyKey::str(k)).collect())?.to_value())
}
/// A ref callback (`ref={setRef}`) that writes the element into a signal's setter
pub fn ref_to(set: Setter) -> Value {
    Value::function(Func::from_rc(Rc::new(move |_: &Value, args: &[Value]| set(WriteArg::Value(args.first().cloned().unwrap_or_default())))))
}

/// What `props!` builds: the entries in order, as one object per run of entries and the spreads between
pub struct Builder { sources: Vec<Value>, cur: Option<Object>, failed: Option<port::Thrown> }
impl Default for Builder { fn default() -> Self { Self::new() } }
impl Builder {
    pub fn new() -> Builder { Builder { sources: vec![], cur: None, failed: None } }
    fn cur(&mut self) -> &Object { self.cur.get_or_insert_with(Object::new) }
    /// (a definition that failed: `build` throws it)
    fn define(&mut self, key: &str, d: Descriptor) {
        if self.failed.is_some() { return }
        if let Err(e) = self.cur().define_property(&PropertyKey::str(key), d) { self.failed = Some(e) }
    }
    /// `key: value`
    pub fn value(mut self, key: &str, v: impl IntoProp) -> Builder {
        self.define(key, Descriptor::data(v.into_prop()));
        self
    }
    /// `get key() { return f() }`
    pub fn getter<V: PropResult>(mut self, key: &str, f: impl Fn() -> V + 'static) -> Builder {
        let get = Value::function(Func::from_rc(Rc::new(move |_: &Value, _: &[Value]| f().into_prop_result())));
        self.define(key, Descriptor { get: Some(get), enumerable: Some(true), configurable: Some(true), ..Default::default() });
        self
    }
    /// `...rest`
    pub fn rest(mut self, rest: impl Rest) -> Builder {
        if let Some(o) = self.cur.take() { self.sources.push(o.to_value()) }
        self.sources.push(rest.rest_source());
        self
    }
    pub fn build(mut self) -> R<Value> {
        if let Some(e) = self.failed.take() { return Err(e) }
        if let Some(o) = self.cur.take() { self.sources.push(o.to_value()) }
        match self.sources.len() { 0 => Ok(Object::new().to_value()), 1 => Ok(self.sources.pop().unwrap()), _ => merge(self.sources) }
    }
}

/// A props object, as Solid's compiler makes a component's JSX props: `"key": value` a value, `"key" => expr` a getter
/// (`expr` read each time the prop is), `..rest` a spread; in the order written, a later entry winning per key.
/// Evaluates to `R<Value>`.
///
/// ```ignore
/// Polymorphic(props!{ "as": "hr", "ref": vec![ref_to(set_ref), get(&merged, "ref")?], "role" => role(), ..&others }?)
/// ```
#[macro_export]
macro_rules! props {
    (@go $b:expr ;) => { $b.build() };
    (@go $b:expr ; .. $rest:expr $(, $($tail:tt)*)?) => { $crate::props!(@go $b.rest($rest) ; $($($tail)*)?) };
    (@go $b:expr ; $k:literal : $v:expr $(, $($tail:tt)*)?) => { $crate::props!(@go $b.value($k, $v) ; $($($tail)*)?) };
    (@go $b:expr ; $k:literal => $v:expr $(, $($tail:tt)*)?) => { $crate::props!(@go $b.getter($k, move || $v) ; $($($tail)*)?) };
    ($($t:tt)*) => { $crate::props!(@go $crate::props::Builder::new() ; $($t)*) };
}
