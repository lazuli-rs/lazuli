//! Port of `src/store/types.ts`: public types, brand symbols, wrappability and raw marking. Shared by every store
//! module; carries no reactive machinery of its own.
#![allow(non_snake_case, dead_code)]
use crate::core::error::JsError;
use crate::core::{Global, R};
use crate::store::target::lookupTarget;
use port::Thrown;
use port::{Func, Object, PropertyKey, Slot, Symbol, Value, WeakMap, WeakSet};
use std::cell::Cell;

/// `Store<T> = T`: a reactive view of a store's value, the proxy. Update it through the paired `StoreSetter`.
pub type Store = Object;

/// `(state: T) => T | void`: a setter's callback, given the writable **draft** (the proxy); it mutates in place
/// (returns `Value::undefined()`) or returns a new value (arrays replaced by index, objects shallow-diffed at the
/// top level). No keyed reconciliation: that is the projection form's (`options.key`).
pub type DraftFn = Func<dyn Fn(Object) -> R<Value>>;

/// `StoreSetter<T> = (fn: (state: T) => T | void) => void`: a store setter. The callback receives a writable draft.
pub type StoreSetter = Func<dyn Fn(DraftFn) -> R<()>>;
/// `StoreReturn<T> = [get: Store<T>, set: StoreSetter<T>]`: the plain `createStore(initialValue, options?)` form.
pub type StoreReturn = (Store, StoreSetter);
/// `ProjectionStoreReturn<T> = [get: Refreshable<Store<T>>, set: StoreSetter<T>]`: the derived
/// `createStore(fn, seed, options?)` form. (`Refreshable`: the proxy answers `$REFRESH` with the projection node.)
pub type ProjectionStoreReturn = (Store, StoreSetter);

/// `StoreOptions`: options shared by all store primitives. An option left out is `None` / `false`.
#[derive(Clone, Default)]
pub struct StoreOptions {
    /// Debug name (dev and observe builds): property nodes are labelled `<name>.<key>`; a derived store's projection
    /// node carries the name itself.
    pub name: Option<String>,
    /// Source location (`file:line:col`, root-relative), written by the compiler's `sourceNames` `locations` kind.
    pub loc: Option<String>,
    /// Single-layer store: root keys reactive, values raw records replaced by reference.
    pub shallow: bool,
}

/// A row-key function (`(item: NonNullable<any>) => any`): user code, so it can throw.
pub type KeyFn = Func<dyn Fn(&Value) -> R<Value>>;

/// `key?: string | ((item) => any) | null` in `ProjectionOptions`
#[derive(Clone)]
pub enum ProjectionKey {
    /// a key property name
    Name(String),
    /// a key function
    Fn(KeyFn),
    /// `null`: merge positionally
    Null,
}

/// `ProjectionOptions extends StoreOptions`: options for derived/projected stores (`createStore(fn, seed, options?)`,
/// `createProjection`, `createOptimisticStore`). `StoreOptions`' fields are repeated here, as JS sees one object.
#[derive(Clone, Default)]
pub struct ProjectionOptions {
    pub name: Option<String>,
    pub loc: Option<String>,
    pub shallow: bool,
    /// Key property name or function for reconciliation identity; `Null` merges positionally; `None`: left out.
    pub key: Option<ProjectionKey>,
    /// Treat the seed as commit #0: the store is born committed with the seed's contents, shown until the derive's
    /// first real answer lands (the store equivalent of `MemoOptions.loadingValue`).
    pub seedLoadingValue: bool,
}

// `NoFn<T>` (`T extends Function ? never : T`) and `NoArray<T>` (rejects array roots on the seedless derived form):
// type-level only (@internal), no Rust item: the Value-level API checks at run time where Solid's types did.

port::thread_local! {
    /// `$TRACK`: a brand key the proxy answers directly (never user data)
    static TRACK_: Symbol = Symbol::new(Some(if cfg!(feature = "dev") { "STORE_TRACK" } else { "0" }));
    /// `$PATCH`: a store target's guess carrier (optimistic.ts, S2): one per lane
    static PATCH_: Symbol = Symbol::new(Some(if cfg!(feature = "dev") { "STORE_PATCH" } else { "0" }));
    /// `$TARGET`
    static TARGET_: Symbol = Symbol::new(Some(if cfg!(feature = "dev") { "STORE_TARGET" } else { "0" }));
    /// `$PROXY`
    static PROXY_: Symbol = Symbol::new(Some(if cfg!(feature = "dev") { "STORE_PROXY" } else { "0" }));
    /// `$RECORD`
    static RECORD_: Symbol = Symbol::new(Some(if cfg!(feature = "dev") { "VIEW_RECORD" } else { "0" }));
}
/// `$TRACK`: a brand key the proxy answers directly (never user data)
pub fn TRACK() -> Symbol { TRACK_.with(|s| s.clone()) }
/// `$PATCH`: a store target's guess carrier (optimistic.ts, S2): one per lane
pub fn PATCH() -> Symbol { PATCH_.with(|s| s.clone()) }
/// `$TARGET`: the proxy answers its `StoreTarget` (as `Value::with_eq(Obj<StoreTarget>)`)
pub fn TARGET() -> Symbol { TARGET_.with(|s| s.clone()) }
/// `$PROXY`: the proxy answers itself (the receiver)
pub fn PROXY() -> Symbol { PROXY_.with(|s| s.clone()) }
/// `$RECORD`: a view's record (utils.ts `viewOf`); a store answers `undefined`
pub fn RECORD() -> Symbol { RECORD_.with(|s| s.clone()) }
/// `$TRACK` as a property key
pub fn TRACK_KEY() -> PropertyKey { PropertyKey::sym(&TRACK()) }
/// `$PATCH` as a property key
pub fn PATCH_KEY() -> PropertyKey { PropertyKey::sym(&PATCH()) }
/// `$TARGET` as a property key
pub fn TARGET_KEY() -> PropertyKey { PropertyKey::sym(&TARGET()) }
/// `$PROXY` as a property key
pub fn PROXY_KEY() -> PropertyKey { PropertyKey::sym(&PROXY()) }
/// `$RECORD` as a property key
pub fn RECORD_KEY() -> PropertyKey { PropertyKey::sym(&RECORD()) }

/// `namespace SolidStore`: user augmentation point
pub mod SolidStore {
    /// `interface Unwrappable {}`: types a user declares unwrappable (TypeScript declaration merging)
    pub trait Unwrappable {}
}

// `NotWrappable`: `string | number | bigint | symbol | boolean | Function | null | undefined | SolidStore.Unwrappable[..]`,
// a type-level union: here any `Value` that `isWrappable` answers false for.

// ---- raw marking (R42 / RUL-12: a value is never both wrapped and raw)

port::thread_local! {
    /// `rawValues`: the objects `markRaw` kept out of wrapping
    pub static rawValues: WeakSet<Object> = WeakSet::new();
    /// `rawValuesUsed`: set by the first raw marking
    pub static rawValuesUsed: Cell<bool> = const { Cell::new(false) };
}

/// `rawValuesUsed && rawValues.has(value)`
pub fn isRawValue(value: &Value) -> bool {
    rawValuesUsed.get() && Object::from_value(value).is_some_and(|o| rawValues.with(|s| s.has(&o)))
}

/// Keep a value out of store wrapping: every store serves it as is. Pass a class (a function) to keep all instances of
/// it and its subclasses raw (its `prototype`'s verdict becomes `false`).
pub fn markRaw(value: Value) -> R<Value> {
    if value.is_function() {
        // (natively a function value has no `prototype`: nothing to mark)
        if let Some(f) = Object::from_value(&value) {
            if let Some(proto) = Object::from_value(&f.get(&PropertyKey::str("prototype"))?) { wrappableProtos.with(|m| m.set(proto, false)) }
        }
    } else if isWrappable(&value)? {
        rawValuesUsed.set(true);
        rawValues.with(|s| s.add(Object::from_value(&value).unwrap()));
    }
    Ok(value)
}

/// A shallow store's ingested record: raw by contract (values served verbatim, slots replaced by reference). Dev:
/// throws for a record already tracked as a deep store.
pub fn markRawOne(v: &Value) -> R<()> {
    if isWrappable(v)? {
        let o = Object::from_value(v).unwrap();
        if !o.get(&TARGET_KEY())?.is_undefined() { return Ok(()) }
        if cfg!(feature = "dev") && lookupTarget(&o, None)?.is_some() {
            return Err(Thrown::new(JsError(
                "shallow store: an ingested record is already tracked as a deep store — one value cannot present both wrapped and raw".into(),
            )));
        }
        rawValuesUsed.set(true);
        rawValues.with(|s| s.add(o));
    }
    Ok(())
}

/// `markRawOne` on each element of an array, or each enumerable (`for in`) key's value of an object.
pub fn markRawIngest(container: &Object) -> R<()> {
    if container.is_array() {
        let len = container.get(&PropertyKey::str("length"))?.to_number() as u32;
        for i in 0..len { markRawOne(&container.get(&PropertyKey::index(i))?)? }
    } else {
        for k in forInKeys(container)? { markRawOne(&container.get(&k)?)? }
    }
    Ok(())
}

/// (not in the TypeScript) the keys `for (const k in o)` visits: enumerable string keys, own then inherited, each
/// once
pub fn forInKeys(o: &Object) -> R<Vec<PropertyKey>> {
    let mut out: Vec<PropertyKey> = vec![];
    let seen = port::Set::<PropertyKey>::new();
    let mut cur = Some(o.clone());
    while let Some(c) = cur {
        for k in c.own_keys()? {
            if k.is_symbol() || seen.has(&k) { continue }
            seen.add(k.clone());
            if c.get_own_property_descriptor(&k)?.is_some_and(|d| d.enumerable == Some(true)) { out.push(k) }
        }
        cur = c.get_prototype_of()?;
    }
    Ok(out)
}

// ---- wrappability

port::thread_local! {
    /// `OBJECT_PROTO = Object.prototype`
    static OBJECT_PROTO_: Object = Object::object_prototype();
    /// `wrappableProtos`: the per-prototype verdict cache
    pub static wrappableProtos: WeakMap<Object, bool> = WeakMap::new();
}
/// `OBJECT_PROTO`: `Object.prototype`
pub fn OBJECT_PROTO() -> Object { OBJECT_PROTO_.with(|p| p.clone()) }

/// Plain objects and arrays wrap, frozen or not (stores never write to their sources); DOM nodes, platform objects
/// and markRaw'd values are leaves. Per-prototype verdict cached.
pub fn isWrappable(obj: &Value) -> R<bool> {
    // `obj == null || typeof obj !== "object"`
    if obj.is_function() { return Ok(false) }
    let Some(o) = Object::from_value(obj) else { return Ok(false) };
    let proto = o.get_prototype_of()?;
    match &proto { None => return Ok(true), Some(p) if p.same(&OBJECT_PROTO()) => return Ok(true), _ => {} }
    if o.is_array() { return Ok(true) }
    let proto = proto.unwrap();
    let mut wrappable = wrappableProtos.with(|m| m.get(&proto));
    if wrappable.is_none() {
        let w = objectTagIsObject(&o)? && !instanceOfNode(&o)? && isWrappable(&proto.to_value())?;
        wrappableProtos.with(|m| m.set(proto.clone(), w));
        wrappable = Some(w);
    }
    Ok(wrappable.unwrap())
}

/// `typeof Node !== "undefined" && obj instanceof Node` (natively there is no host `Node`)
fn instanceOfNode(obj: &Object) -> R<bool> {
    let Some(global) = Object::global_this() else { return Ok(false) };
    let node = global.get(&PropertyKey::str("Node"))?;
    if !node.is_function() { return Ok(false) }
    let Some(proto) = Object::from_value(&Object::from_value(&node).unwrap().get(&PropertyKey::str("prototype"))?) else { return Ok(false) };
    let mut p = obj.get_prototype_of()?;
    while let Some(q) = p {
        if q.same(&proto) { return Ok(true) }
        p = q.get_prototype_of()?;
    }
    Ok(false)
}

/// `Object.prototype.toString.call(obj) === "[object Object]"`. (Natively objects have no built-in prototypes and no
/// `Symbol.toStringTag`: every object is "[object Object]".)
fn objectTagIsObject(obj: &Object) -> R<bool> {
    let toString = Object::object_prototype().get(&PropertyKey::str("toString"))?;
    if !toString.is_function() { return Ok(true) }
    let tag = toString.call(&obj.to_value(), &[])?;
    Ok(PropertyKey::from_value(&tag).and_then(|k| k.as_str()).as_deref() == Some("[object Object]"))
}

/// `Reflect.ownKeys(o)` filtered by `propertyIsEnumerable`
pub fn ownEnumerableKeys(o: &Object) -> R<Vec<PropertyKey>> {
    let mut out = vec![];
    for k in o.own_keys()? { if o.get_own_property_descriptor(&k)?.is_some_and(|d| d.enumerable == Some(true)) { out.push(k) } }
    Ok(out)
}

// ---- write override: a projection's draft ops carry it (the derive is the author — its writes must land outside
// the sync setter scope too, in a continuation after an `await`/`yield`)

port::thread_local! {
    pub static writeOverride: Cell<bool> = const { Cell::new(false) };
}
pub fn setWriteOverride(value: bool) { writeOverride.set(value) }

/// `(t: any) => any[] | undefined`: given what `list[$TARGET]` answered (a `StoreTarget` or `undefined`), the backing
/// a read of every slot serves, or `None`. Reads through the store, so it can throw.
pub type ShallowViewFn = Func<dyn Fn(&Value) -> R<Option<Object>>>;

port::thread_local! {
    /// The list driver's view of a shallow store (map.ts): the backing a read of every slot serves this reader, or
    /// `None` when the list is no shallow store or a slot read could differ from it. Installed by store.rs's
    /// `install` (store.ts's top level), so a `<For>` in an app without stores carries none of it.
    pub static shallowView: Slot<Option<ShallowViewFn>> = const { Slot::new(None) };
}
pub fn installShallowView(view: ShallowViewFn) { shallowView.set(Some(view)) }

