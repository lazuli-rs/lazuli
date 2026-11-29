//! Port of `src/store/storePath.ts`: `storePath(...path, value)`, Solid 1.x's path-setter style as a draft-mutating
//! function for `setStore`.
//!
//! The TypeScript's overloads (up to seven path parts, then the setter) are one function here: the parts are a
//! `Vec<Part>`, the setter a [`PathSetter`]. The type-level helpers (`W`, `KeyOf`, `CustomPartial`, the `storePath`
//! interface's call signatures) have no runtime counterpart.
use crate::core::R;
use crate::store::types::{isWrappable, ownEnumerableKeys};
use port::{Func, Object, PropertyKey, Symbol, Thrown, TypeError, Value};
use std::rc::Rc;

/// `StorePathRange = { from?, to?, by? }`: a range over an array (`from` 0, `to` the last index, `by` 1 by default)
#[derive(Clone, Default)]
pub struct StorePathRange {
    pub from: Option<f64>,
    pub to: Option<f64>,
    pub by: Option<f64>,
}

/// `ArrayFilterFn<T> = (item: T, index: number) => boolean`
pub type ArrayFilterFn = Func<dyn Fn(Value, f64) -> R<bool>>;

/// `Part<T, K>`: one path part
#[derive(Clone)]
pub enum Part {
    /// a single key: `"user"`, `0` (`PropertyKey::index(0)`)
    Key(PropertyKey),
    /// an array of keys: `[0, 1, 2]`
    Keys(Vec<PropertyKey>),
    /// a filter `(item, index) => boolean` (arrays only)
    Filter(ArrayFilterFn),
    /// a range `{ from?, to?, by? }` (arrays only)
    Range(StorePathRange),
}

/// `PathSetter<T> = T | CustomPartial<T> | ((prev: T) => T | CustomPartial<T>) | typeof DELETE`: the final
/// argument. `storePath.DELETE` is `Value(storePath__DELETE())`, which an updater may return too.
#[derive(Clone)]
pub enum PathSetter {
    /// a new value, a partial (merged into a wrappable non-array previous value), or the DELETE symbol (a function
    /// value here is an updater, as `typeof value === "function"` says)
    Value(Value),
    /// `(prev) => next`
    Update(Func<dyn Fn(Value) -> R<Value>>),
}

port::thread_local! {
    /// `const DELETE = Symbol(__DEV__ ? "STORE_PATH_DELETE" : 0)`
    pub static DELETE: Symbol = Symbol::new(Some(if cfg!(feature = "dev") { "STORE_PATH_DELETE" } else { "0" }));
}

// ---- helpers (no TypeScript counterpart)

/// `current[part]`: a property read (on `undefined` or `null` a `TypeError`, as JS's; another primitive has no
/// modelled properties: `undefined`)
fn getProp(current: &Value, part: &PropertyKey) -> R<Value> {
    if current.is_undefined() || current.is_null() {
        return Err(Thrown::new(TypeError(format!("Cannot read properties of {} (reading '{part:?}')", if current.is_null() { "null" } else { "undefined" }))));
    }
    match Object::from_value(current) { Some(o) => o.get(part), None => Ok(Value::undefined()) }
}
/// The object a write lands on (`current[part] = v`, `delete current[part]`): a `TypeError` for anything else
fn objectOf(v: &Value) -> R<Object> {
    Object::from_value(v).ok_or_else(|| Thrown::new(TypeError("storePath: cannot write a property of a non-object".into())))
}
/// A numeric path part as a key (`args[i] = j`)
fn numberKey(j: f64) -> PropertyKey { PropertyKey::str(&(if j == 0.0 { 0.0 } else { j }).to_string()) }
fn isDELETE(v: &Value) -> bool {
    PropertyKey::from_value(v).and_then(|k| k.symbol()).is_some_and(|s| s.same(&storePath__DELETE()))
}

fn isPrototypePollutionKey(part: &PropertyKey) -> bool {
    matches!(part.as_str().as_deref(), Some("__proto__") | Some("constructor") | Some("prototype"))
}

/// Applies the path `args[i..]` and `setter` to `current`: fans out over key lists, filters and ranges (each
/// substituted into `args[i]` in turn), descends one key per level, then writes, merges a partial, or deletes.
/// (`args` here holds the parts only; the TypeScript keeps the setter as its last element, so its
/// `i < args.length - 1` is `i < args.len()` here.)
fn updatePath(current: &Value, args: &mut Vec<Part>, setter: &PathSetter, i: usize) -> R<()> {
    let mut part: Option<PropertyKey> = None;
    let mut prev = current.clone();
    if i < args.len() {
        let partArg = args[i].clone();
        let currentObj = Object::from_value(current);
        let isArray = currentObj.as_ref().is_some_and(|o| o.is_array());

        if let Part::Key(k) = &partArg { if isPrototypePollutionKey(k) { return Ok(()) } }

        match &partArg {
            Part::Keys(keys) => {
                for k in keys {
                    args[i] = Part::Key(k.clone());
                    updatePath(current, args, setter, i)?;
                }
                args[i] = partArg;
                return Ok(());
            }
            Part::Filter(f) if isArray => {
                let o = currentObj.unwrap();
                let mut j = 0;
                while j < o.get(&PropertyKey::str("length"))?.to_number() as usize {
                    if f(o.get(&PropertyKey::index(j as u32))?, j as f64)? {
                        args[i] = Part::Key(PropertyKey::index(j as u32));
                        updatePath(current, args, setter, i)?;
                    }
                    j += 1;
                }
                args[i] = partArg;
                return Ok(());
            }
            Part::Range(r) if isArray => {
                let o = currentObj.unwrap();
                let from = r.from.unwrap_or(0.0);
                let to = match r.to { Some(t) => t, None => o.get(&PropertyKey::str("length"))?.to_number() - 1.0 };
                let by = r.by.unwrap_or(1.0);
                let mut j = from;
                while j <= to {
                    args[i] = Part::Key(numberKey(j));
                    updatePath(current, args, setter, i)?;
                    j += by;
                }
                args[i] = partArg;
                return Ok(());
            }
            _ => {}
        }
        // A key; a filter or range on a non-array is read as a key, `String(part)`, which no store has.
        let k = match &partArg {
            Part::Key(k) => k.clone(),
            Part::Range(_) => PropertyKey::str("[object Object]"),
            _ => PropertyKey::str("function"),
        };
        if i + 1 < args.len() {
            return updatePath(&getProp(current, &k)?, args, setter, i + 1);
        }
        prev = getProp(current, &k)?;
        part = Some(k);
    }
    let value = match setter {
        PathSetter::Update(f) => {
            let v = f(prev.clone())?;
            if v.strict_eq(&prev) { return Ok(()) }
            v
        }
        PathSetter::Value(v) if v.is_function() => {
            let v = v.call(&Value::undefined(), &[prev.clone()])?;
            if v.strict_eq(&prev) { return Ok(()) }
            v
        }
        PathSetter::Value(v) => v.clone(),
    };
    if part.is_none() && (value.is_undefined() || value.is_null()) { return Ok(()) }
    if isDELETE(&value) {
        // (`delete current[undefined]` deletes the key "undefined")
        objectOf(current)?.delete(&part.unwrap_or_else(|| PropertyKey::str("undefined")))?;
    } else if part.is_none() || (isWrappable(&prev)? && isWrappable(&value)? && !Object::from_value(&value).is_some_and(|o| o.is_array())) {
        let target = match &part { Some(p) => getProp(current, p)?, None => current.clone() };
        let target = objectOf(&target)?;
        let source = objectOf(&value)?;
        let keys = ownEnumerableKeys(&source)?;
        for key in keys {
            if !key.is_symbol() && isPrototypePollutionKey(&key) { continue }
            let desc = source.get_own_property_descriptor(&key)?.unwrap_or_default();
            if desc.is_accessor() { target.define_property(&key, desc)?; } else { target.set(&key, desc.value.unwrap_or_default())?; }
        }
    } else {
        objectOf(current)?.set(&part.unwrap(), value)?;
    }
    Ok(())
}

/// What `storePath(..)` returns: `(state: T) => void`, a draft-mutating function for `setStore`
pub type StorePathFn = Func<dyn Fn(Value) -> R<()>>;

/// Path-based setter helper for `createStore`: `storePath(...path, value)` makes a draft-mutating function for
/// `setStore`. Parts: a key, keys, a `{ from, to, by }` range, an `(item, index) => boolean` filter.
pub fn storePath(parts: Vec<Part>, setter: PathSetter) -> StorePathFn {
    // (the TypeScript substitutes into its argument list during a call and restores it; each call works on a copy)
    Func::from_rc(Rc::new(move |state: Value| updatePath(&state, &mut parts.clone(), &setter, 0)))
}

/// `storePath.DELETE`: as the setter (or an updater's result), removes the property
pub fn storePath__DELETE() -> Symbol { DELETE.with(|s| s.clone()) }
