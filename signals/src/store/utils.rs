//! Port of `src/store/utils.ts`: `merge()` and `omit()`, the live props VIEWS (`MergeView`, `OmitView`) behind their
//! proxies, and the props helpers consumers walk them with (`sourceKeys`, `sourceHas`, `sourceGet`, `sourceOwners`,
//! `resolvedTable`, `hasStaticKeys`, `isStatic`, ...).
//!
//! JS shapes: a props source ENTRY is a `Value` (a plain object or proxy: an `Object`; a memo source: an `Accessor`
//! in a `Value::new`; an `OmitView` / `MergeView` record: an `Obj<OmitView>` / `Obj<MergeView>`), always carried
//! beside its [`SourceKind`]. A key list is a `Vec<PropertyKey>` (as `Object::own_keys` answers); arrays a record
//! keeps are `port::Array`s. A view proxy is `Proxy::new(&shell, handler)`: the record is held by the handler
//! ([`MergeTraps`], [`OmitTraps`]), the proxy's target is an empty shell object (Solid's target is the record itself;
//! the shell's prototype is `Object.prototype`, not `MergeView.prototype`).
//!
//! The TypeScript's type-level helpers (`DistributeOverride`, `Override`, `OverrideSpread`, `Simplify`, `_Merge`,
//! `Merge<T>`, `Omit<T, K>`) have no runtime counterpart: at the `Value` level a merge or omit is an `Object`.
#![allow(dead_code)]
use crate::core::R;
use crate::signals::{createMemo, Accessor};
use crate::store::store::Traps;
use crate::store::target::asTarget;
use crate::store::types::{ownEnumerableKeys, PROXY, RECORD, TARGET};
use port::{Array, Descriptor, Func, Map, Obj, Object, PropertyKey, Proxy, ProxyHandler, Slot, Symbol, Thrown, TypeError, Value};
use std::rc::Rc;

// SUPPORTS_PROXY = typeof Proxy === "function"  (core/constants.ts; ported where it is used: port always has Proxy)
const SUPPORTS_PROXY: bool = true;

fn trueFn() -> bool { true }

// ---- helpers (no TypeScript counterpart)

/// `key === sym` for one of Solid's brand symbols
fn isSym(key: &PropertyKey, sym: Symbol) -> bool { key.symbol().is_some_and(|s| s.same(&sym)) }
fn key(sym: Symbol) -> PropertyKey { PropertyKey::sym(&sym) }
/// The object a value is, for an operation JS applies to an object (`in`, `[]`, `Object.keys`): a `TypeError` for
/// anything else, as `key in 5` throws (a primitive's own properties are not modelled).
fn objectOf(v: &Value) -> R<Object> {
    Object::from_value(v).ok_or_else(|| Thrown::new(TypeError("Cannot use 'in' operator to search in a non-object".into())))
}
/// `a[i]` of an array a record keeps (a hole reads as the default: `undefined`, or kind 0)
fn at<T: Clone + Default + port::Trace>(a: &Array<T>, i: usize) -> T { a.get(i).unwrap_or_default() }
/// A memo source's accessor (`s()`)
fn memoOf(s: &Value) -> Accessor { s.get::<Accessor>() }
/// A JS function value as an `Accessor` (`s()`, called with `this` undefined)
fn callable(v: &Value) -> Accessor { let v = v.clone(); Func::from_rc(Rc::new(move || v.call(&Value::undefined(), &[]))) }
/// `desc.get === undefined` / `desc.set === undefined`
fn undef(v: &Option<Value>) -> bool { v.as_ref().map_or(true, |v| v.is_undefined()) }
/// a `Map`'s entries, in order (to walk with `?`)
fn entries<K: port::Key, V: port::Trace + Clone>(m: &Map<K, V>) -> Vec<(K, V)> {
    let mut out = vec![];
    m.for_each(|k, v| out.push((k, v)));
    out
}

/// @internal What a source ENTRY is, decided once when the view is built and carried beside the entry
/// (`MergeView.kinds[i]`, `OmitView.kind`), so no read has to ask (a brand check on a proxy is a trap).
pub type SourceKind = u32;
/// a plain object: own keys fixed, data is data
pub const SOURCE_PLAIN: SourceKind = 0;
/// an `OmitView` record (only as a merge entry)
pub const SOURCE_OMIT: SourceKind = 1;
/// a store or foreign proxy: everything is a trap
pub const SOURCE_PROXY: SourceKind = 2;
/// a function source (merge's memo): swaps objects
pub const SOURCE_MEMO: SourceKind = 3;
/// a `MergeView` record (only as an omit's source)
pub const SOURCE_MERGE: SourceKind = 4;

port::thread_local! {
    /// `Object.freeze({})`: the object behind a nullish memo result (no keys). Freezing an empty object is
    /// preventing its extension.
    pub static EMPTY: Object = { let o = Object::new(); let _ = o.prevent_extensions(); o };
}

/// The object behind a LEAF entry (any kind but OMIT): a memo is read (tracked, as merge's own reads are) and a
/// nullish result has no keys.
fn leafOf(s: &Value, kind: SourceKind) -> R<Object> {
    if kind == SOURCE_MEMO {
        let v = memoOf(s)()?;
        return if v.truthy() { objectOf(&v) } else { Ok(EMPTY.with(|e| e.clone())) };
    }
    objectOf(s)
}

/// `MergeView.table` / `OmitView.table`: `Map<PropertyKey, any> | null | number`. Until the table is decided the
/// slot counts the per-key trap reads so far; `null` when a leaf's keys can change; else key → the owning leaf.
#[derive(Clone)]
pub enum ViewTable {
    /// a read count: not decided yet (the initial `0`)
    Count(u32),
    /// `null`: a leaf is a store or a memo source, no table
    Null,
    /// key → the plain leaf that owns it, in merged order
    Table(Map<PropertyKey, Object>),
}
impl Default for ViewTable { fn default() -> ViewTable { ViewTable::Count(0) } }

/// `type Hidden = PropertyKey[] | ((key: PropertyKey) => boolean)`: the keys an omit hides
#[derive(Clone)]
pub enum Hidden {
    Keys(Vec<PropertyKey>),
    Fn(Func<dyn Fn(&PropertyKey) -> R<bool>>),
}
impl Hidden {
    /// `typeof h === "function" ? h(key) : h.includes(key)`
    fn hides(&self, key: &PropertyKey) -> R<bool> {
        match self { Hidden::Fn(h) => h(key), Hidden::Keys(h) => Ok(h.contains(key)) }
    }
}

/// @internal The record behind an `omit()` proxy: `source` with `hidden` keys removed. Consumers (`merge`,
/// `spread`, `ssrElement`) walk it directly; over a `merge()` it holds the merge's RECORD (kind `SOURCE_MERGE`).
pub struct OmitView {
    /// see `MergeView.table`
    pub table: Slot<ViewTable>,
    /// see `tableOwnKeys` / `tableDescriptor`
    pub keys: Slot<Option<Vec<PropertyKey>>>,
    pub descs: Slot<Option<Map<PropertyKey, Descriptor>>>,
    pub source: Value,
    /// of `source`: PLAIN, PROXY (a store or a foreign proxy), MEMO, or MERGE (a `MergeView` record); never OMIT,
    /// a view over a view folds into one.
    pub kind: SourceKind,
    pub hidden: Hidden,
}
impl OmitView {
    /// `new OmitView(source, kind, hidden)`
    pub fn new(source: Value, kind: SourceKind, hidden: Hidden) -> OmitView {
        OmitView { table: Slot::new(ViewTable::Count(0)), keys: Slot::new(None), descs: Slot::new(None), source, kind, hidden }
    }
}

fn isHidden(view: &Obj<OmitView>, key: &PropertyKey) -> R<bool> { view.hidden.hides(key) }

/// Both filters as one: two key lists stay a key list (`slice` + `push`); a predicate on either side needs a closure.
fn combineHidden(a: &Hidden, b: &Hidden) -> Hidden {
    if let (Hidden::Keys(a), Hidden::Keys(b)) = (a, b) {
        let mut out = a.clone();
        for k in b { out.push(k.clone()) }
        return Hidden::Keys(out);
    }
    let (a, b) = (a.clone(), b.clone());
    Hidden::Fn(Func::from_rc(Rc::new(move |key: &PropertyKey| Ok(a.hides(key)? || b.hides(key)?))))
}

/// The object a view filters (see `leafOf`).
fn viewSource(view: &Obj<OmitView>) -> R<Object> { leafOf(&view.source, view.kind) }

/// `MergeView | OmitView`: the record behind one of OUR view proxies (`o[$RECORD]`)
#[derive(Clone)]
pub enum ViewRecord {
    Merge(Obj<MergeView>),
    Omit(Obj<OmitView>),
}
impl ViewRecord {
    // (the fields both classes have, which the TypeScript reads on `MergeView | OmitView`)
    pub fn table(&self) -> &Slot<ViewTable> { match self { ViewRecord::Merge(v) => &v.table, ViewRecord::Omit(v) => &v.table } }
    pub fn keys(&self) -> &Slot<Option<Vec<PropertyKey>>> { match self { ViewRecord::Merge(v) => &v.keys, ViewRecord::Omit(v) => &v.keys } }
    pub fn descs(&self) -> &Slot<Option<Map<PropertyKey, Descriptor>>> { match self { ViewRecord::Merge(v) => &v.descs, ViewRecord::Omit(v) => &v.descs } }
    /// the record as the `Value` a `$RECORD` read answers
    pub fn to_value(&self) -> Value { match self { ViewRecord::Merge(v) => Value::keyed(v.clone()), ViewRecord::Omit(v) => Value::keyed(v.clone()) } }
    /// what a `$RECORD` read answered, as a record (`r instanceof MergeView` / `OmitView`), else `None`
    pub fn from_value(v: &Value) -> Option<ViewRecord> {
        if v.is::<Obj<MergeView>>() { return Some(ViewRecord::Merge(v.get())) }
        if v.is::<Obj<OmitView>>() { return Some(ViewRecord::Omit(v.get())) }
        None
    }
}

/// The record behind a `$PROXY`-marked object that is one of OUR views, else `None` for a store or a foreign
/// proxy: ONE read of `$RECORD`. Call only after `$PROXY in o` is known true.
fn recordOf(o: &Object) -> R<Option<ViewRecord>> { Ok(ViewRecord::from_value(&o.get(&key(RECORD()))?)) }

/// @internal The `OmitView` behind an `omit()` proxy, or `None`.
pub fn omitView(o: &Value) -> R<Option<Obj<OmitView>>> {
    if !o.truthy() { return Ok(None) }
    let o = objectOf(o)?;
    if !o.has(&key(PROXY()))? { return Ok(None) }
    Ok(match ViewRecord::from_value(&o.get(&key(RECORD()))?) { Some(ViewRecord::Omit(r)) => Some(r), _ => None })
}

// A props SOURCE ENTRY is a plain object, a proxy, a memo, or an `OmitView` record, and travels with its kind. These
// three answer for an entry what `Object.keys` / `in` / `[]` answer for an object.

/// Own keys of a leaf: a proxy answers through ONE `ownKeys` trap (a store's handler directly); a plain object its
/// enumerable string keys.
fn leafKeys(leaf: &Object, kind: SourceKind) -> R<Vec<PropertyKey>> {
    if kind == SOURCE_PLAIN { return leaf.keys() }
    if kind == SOURCE_PROXY || leaf.get(&key(PROXY()))?.strict_eq(&leaf.to_value()) {
        // A store's handler answers directly: the Proxy `ownKeys` invariant checks cost twice the trap.
        if let Some(t) = asTarget(&leaf.get(&key(TARGET()))?) {
            if t.px.get().is_some_and(|px| px.same(leaf)) { return Traps { target: t }.own_keys(leaf) }
        }
        return leaf.own_keys();
    }
    leaf.keys()
}

/// @internal Own string keys of a source entry (every consumer skips symbols itself).
pub fn sourceKeys(s: &Value, kind: SourceKind) -> R<Vec<PropertyKey>> {
    if kind == SOURCE_OMIT {
        let s = s.get::<Obj<OmitView>>();
        if s.kind == SOURCE_MERGE { return mergeKeysOf(&s.source.get(), false, Some(&s)) }
        let keys = leafKeys(&viewSource(&s)?, s.kind)?;
        let mut out = vec![];
        for k in keys { if !isHidden(&s, &k)? { out.push(k) } }
        return Ok(out);
    }
    leafKeys(&leafOf(s, kind)?, kind)
}

/// @internal `key in entry`.
pub fn sourceHas(s: &Value, kind: SourceKind, key: &PropertyKey) -> R<bool> {
    if kind == SOURCE_OMIT {
        let s = s.get::<Obj<OmitView>>();
        if isHidden(&s, key)? { return Ok(false) }
        return if s.kind == SOURCE_MERGE { mergeHas(&s.source.get(), key) } else { viewSource(&s)?.has(key) };
    }
    leafOf(s, kind)?.has(key)
}

/// @internal `entry[key]`: the source's getter runs once, here.
pub fn sourceGet(s: &Value, kind: SourceKind, key: &PropertyKey) -> R<Value> {
    if kind == SOURCE_OMIT {
        let s = s.get::<Obj<OmitView>>();
        if isHidden(&s, key)? { return Ok(Value::undefined()) }
        return if s.kind == SOURCE_MERGE { mergeGet(&s.source.get(), key) } else { viewSource(&s)?.get(key) };
    }
    leafOf(s, kind)?.get(key)
}

/// An entry whose own key set is fixed: a plain object, or an omit of a plain object or of a merge whose entries
/// all are. Not a store, a merge memo source, or any other proxy (a frames slot proxy answers `has` for every key
/// and lists none, so only the `in` walk is right for it).
fn entryHasStaticKeys(s: &Value, kind: SourceKind) -> bool {
    if kind == SOURCE_PLAIN { return true }
    if kind != SOURCE_OMIT { return false }
    let s = s.get::<Obj<OmitView>>();
    if s.kind == SOURCE_PLAIN { return true }
    s.kind == SOURCE_MERGE && mergeHasStaticKeys(&s.source.get())
}

fn mergeHasStaticKeys(view: &Obj<MergeView>) -> bool {
    let (f, k) = (&view.sources, &view.kinds);
    for i in 0..f.len() { if !entryHasStaticKeys(&at(f, i), at(k, i)) { return false } }
    true
}

/// @internal Whether the own key set of a props object cannot change reactively: a plain object, or a merge/omit
/// view over plain objects only. A consumer may then decide from a descriptor once (#3388).
pub fn hasStaticKeys(o: &Object) -> R<bool> {
    if !o.has(&key(PROXY()))? { return Ok(true) }
    Ok(match recordOf(o)? {
        Some(ViewRecord::Merge(r)) => mergeHasStaticKeys(&r),
        Some(ViewRecord::Omit(r)) => entryHasStaticKeys(&Value::keyed(r), SOURCE_OMIT),
        None => false,
    })
}

/// Whether `o[key]` can never change for the lifetime of `o`: a data property of a plain object, or absent from an
/// object whose key set is fixed. Looks through `merge()`/`omit()` views; one descriptor lookup, nothing tracked.
pub fn isStatic(o: &Object, key_: &PropertyKey) -> R<bool> {
    if o.has(&key(PROXY()))? {
        // A store answers its descriptor trap with a value; through a view the descriptor is truthful (see
        // `sourceDescriptor`). A foreign proxy is opaque: nothing about it is known to be fixed.
        if viewOf(&o.to_value())?.is_none() { return Ok(false) }
        let desc = o.get_own_property_descriptor(key_)?;
        return match desc { None => hasStaticKeys(o), Some(d) => Ok(undef(&d.get)) };
    }
    let desc = o.get_own_property_descriptor(key_)?;
    Ok(desc.map_or(true, |d| undef(&d.get) && undef(&d.set)))
}

/// `{ configurable: true, enumerable, get, set: trueFn }` (`enumerable` defaults to `true`)
fn accessorDescriptor(get: Accessor, enumerable: Option<bool>) -> Descriptor {
    Descriptor {
        configurable: Some(true),
        enumerable: Some(enumerable.unwrap_or(true)),
        get: Some(Value::function(Func::from_rc(Rc::new(move |_: &Value, _: &[Value]| get())))),
        set: Some(Value::function(Func::from_rc(Rc::new(|_: &Value, _: &[Value]| Ok(Value::with_eq(trueFn())))))),
        ..Default::default()
    }
}
fn reader(f: impl Fn() -> R<Value> + 'static) -> Accessor { Func::from_rc(Rc::new(f)) }

/// The descriptor a consumer should see for `key` on an entry: DATA only for a data property of a plain leaf
/// (nothing reactive can hide behind it), an accessor otherwise (a getter, a store key, a memo source key); always
/// `configurable: true` (the target has no such property). `present`: `key in s` is already established.
fn sourceDescriptor(s: &Value, kind: SourceKind, key_: &PropertyKey, present: bool) -> R<Option<Descriptor>> {
    if kind == SOURCE_OMIT {
        let s = s.get::<Obj<OmitView>>();
        if isHidden(&s, key_)? { return Ok(None) }
        return sourceDescriptor(&s.source, s.kind, key_, present);
    }
    // An omit's merge record: the descriptor of the last entry that has the key (see `mergeDescriptor`).
    if kind == SOURCE_MERGE { return mergeDescriptor(&s.get(), key_) }
    // A memo source is reactive wholesale: whatever shape its current object has, the key is an accessor here.
    if kind == SOURCE_MEMO {
        if !(present || leafOf(s, kind)?.has(key_)?) { return Ok(None) }
        let (s, k) = (s.clone(), key_.clone());
        return Ok(Some(accessorDescriptor(reader(move || leafOf(&s, SOURCE_MEMO)?.get(&k)), None)));
    }
    let o = objectOf(s)?;
    if kind == SOURCE_PROXY {
        // Another view already answers truthfully. A store's reported "data" is a signal, and a foreign proxy has no
        // own descriptors: for both, existence is `in` and the kind is accessor (never the store's descriptor path).
        if recordOf(&o)?.is_some() { return o.get_own_property_descriptor(key_) }
        if !(present || o.has(key_)?) { return Ok(None) }
        let k = key_.clone();
        return Ok(Some(accessorDescriptor(reader(move || o.get(&k)), None)));
    }
    let Some(desc) = o.get_own_property_descriptor(key_)? else { return Ok(None) };
    if !undef(&desc.get) || !undef(&desc.set) {
        let k = key_.clone();
        return Ok(Some(accessorDescriptor(reader(move || o.get(&k)), desc.enumerable)));
    }
    // The proxy target has no such key, so the descriptor must be configurable; Reflect's is a fresh object.
    if desc.configurable == Some(true) { return Ok(Some(desc)) }
    Ok(Some(Descriptor {
        configurable: Some(true),
        enumerable: desc.enumerable,
        writable: Some(true),
        value: Some(desc.value.unwrap_or_default()),
        ..Default::default()
    }))
}

/// Own ENUMERABLE keys, symbols included, of an entry: the user-facing key set (`Object.keys(merged)`, #2769).
fn sourceEnumerableKeys(s: &Value, kind: SourceKind) -> R<Vec<PropertyKey>> {
    if kind == SOURCE_OMIT {
        let s = s.get::<Obj<OmitView>>();
        if s.kind == SOURCE_MERGE { return mergeEnumerableKeys(&s.source.get(), Some(&s)) }
        let keys = ownEnumerableKeys(&viewSource(&s)?)?;
        let mut out = vec![];
        for k in keys { if !isHidden(&s, &k)? { out.push(k) } }
        return Ok(out);
    }
    ownEnumerableKeys(&leafOf(s, kind)?)
}

/// @internal The target of a merge() proxy: the flattened sources (with their kinds), read by one handler type.
/// `sources` is what `mergeSources` answers.
pub struct MergeView {
    /// key → the plain leaf that owns it (later sources win) once built; `Null` when a leaf has no static keys;
    /// until then the per-key trap read count
    pub table: Slot<ViewTable>,
    /// see `tableOwnKeys` / `tableDescriptor`
    pub keys: Slot<Option<Vec<PropertyKey>>>,
    pub descs: Slot<Option<Map<PropertyKey, Descriptor>>>,
    pub sources: Array<Value>,
    /// `kinds[i]` is what `sources[i]` is (see `SourceKind`).
    pub kinds: Array<SourceKind>,
}
impl MergeView {
    /// `new MergeView(sources, kinds)`
    pub fn new(sources: Array<Value>, kinds: Array<SourceKind>) -> MergeView {
        MergeView { table: Slot::new(ViewTable::Count(0)), keys: Slot::new(None), descs: Slot::new(None), sources, kinds }
    }
}

/// @internal The `MergeView` behind a `merge()` proxy (its flattened `sources` with their `kinds`), or `None`.
pub fn mergeView(o: &Value) -> R<Option<Obj<MergeView>>> {
    if !o.truthy() { return Ok(None) }
    let o = objectOf(o)?;
    if !o.has(&key(PROXY()))? { return Ok(None) }
    Ok(match ViewRecord::from_value(&o.get(&key(RECORD()))?) { Some(ViewRecord::Merge(r)) => Some(r), _ => None })
}

/// @internal The record behind a merge() or omit() proxy, or `None` for anything else (a plain object, a store,
/// a foreign proxy). Two fast traps on a proxy (`has`, then `$RECORD`), none on a plain object.
pub fn viewOf(o: &Value) -> R<Option<ViewRecord>> {
    if !o.truthy() { return Ok(None) }
    let o = objectOf(o)?;
    if !o.has(&key(PROXY()))? { return Ok(None) }
    Ok(ViewRecord::from_value(&o.get(&key(RECORD()))?))
}

/// @internal The resolved key table of a merge/omit view (every own key → the plain object that owns it, in merged
/// order), or `None` when a leaf's keys can change or `o` is not a view. Built by an ENUMERATION, or once per-key
/// reads have paid for it (`READS_FOR_TABLE`), not on the first read; once built every trap uses it.
pub fn resolvedTable(o: &Value) -> R<Option<Map<PropertyKey, Object>>> {
    if !o.truthy() { return Ok(None) }
    let o = objectOf(o)?;
    if !o.has(&key(PROXY()))? { return Ok(None) }
    match recordOf(&o)? {
        Some(ViewRecord::Omit(r)) => omitTable(&r),
        None => Ok(None),
        Some(ViewRecord::Merge(r)) => mergeTable(&r),
    }
}

fn mergeTable(view: &Obj<MergeView>) -> R<Option<Map<PropertyKey, Object>>> {
    match view.table.get() {
        // a read count: not decided yet
        ViewTable::Count(_) => {
            let (f, k) = (&view.sources, &view.kinds);
            for i in 0..f.len() {
                if !entryHasStaticKeys(&at(f, i), at(k, i)) {
                    view.table.set(ViewTable::Null);
                    return Ok(None);
                }
            }
            let table = Map::new();
            collectTable(&table, view, None)?;
            view.table.set(ViewTable::Table(table.clone()));
            Ok(Some(table))
        }
        ViewTable::Null => Ok(None),
        ViewTable::Table(t) => Ok(Some(t)),
    }
}

/// One pass over a merge record's leaves into `table`, through nested omit-over-merge entries (`filters`: the omits
/// enclosing the current leaf), so a component chain builds ONE table at the view that asked. A filter applies to
/// its own entry's contribution, not to the merge. Every entry has static keys (the caller checked).
fn collectTable(table: &Map<PropertyKey, Object>, view: &Obj<MergeView>, mut filters: Option<&mut Vec<Obj<OmitView>>>) -> R<()> {
    // (`filters = [leaf]` when none was passed: a list of this call's own)
    let mut own: Vec<Obj<OmitView>> = vec![];
    let (f, k) = (&view.sources, &view.kinds);
    for i in 0..f.len() {
        let leaf = at(f, i);
        if at(k, i) == SOURCE_OMIT {
            let leaf = leaf.get::<Obj<OmitView>>();
            if leaf.kind == SOURCE_MERGE {
                let fs: &mut Vec<Obj<OmitView>> = match filters.as_deref_mut() { Some(fs) => fs, None => &mut own };
                fs.push(leaf.clone());
                collectTable(table, &leaf.source.get(), Some(&mut *fs))?;
                fs.pop();
                continue;
            }
            let src = objectOf(&leaf.source)?;
            for key_ in src.own_keys()? {
                if !isHidden(&leaf, &key_)? && !hiddenByAny(filters.as_deref().map(|v| v.as_slice()), &key_)? {
                    tableSet(table, &key_, &src)
                }
            }
        } else {
            let leaf = objectOf(&leaf)?;
            for key_ in leaf.own_keys()? {
                if !hiddenByAny(filters.as_deref().map(|v| v.as_slice()), &key_)? { tableSet(table, &key_, &leaf) }
            }
        }
    }
    Ok(())
}

fn hiddenByAny(filters: Option<&[Obj<OmitView>]>, key_: &PropertyKey) -> R<bool> {
    if let Some(filters) = filters {
        for f in filters.iter().rev() { if isHidden(f, key_)? { return Ok(true) } }
    }
    Ok(false)
}

/// Key order is the merged one: every key at the position of the LAST source that carries it (the order
/// `ssrElement` serializes in).
fn tableSet(table: &Map<PropertyKey, Object>, key_: &PropertyKey, leaf: &Object) {
    if table.has(key_) { table.delete(key_); }
    table.set(key_.clone(), leaf.clone());
}

/// An omit view's table: its source's (a merge's table, or a plain object's own keys) minus the hidden keys.
/// Cached on the record.
fn omitTable(view: &Obj<OmitView>) -> R<Option<Map<PropertyKey, Object>>> {
    match view.table.get() {
        ViewTable::Null => Ok(None),
        ViewTable::Table(t) => Ok(Some(t)),
        ViewTable::Count(_) => {
            let table = Map::new();
            if view.kind == SOURCE_MERGE {
                // One pass over the merge's leaves with this filter on the stack: the merge record builds no table of
                // its own for it.
                let src = view.source.get::<Obj<MergeView>>();
                if !mergeHasStaticKeys(&src) {
                    view.table.set(ViewTable::Null);
                    return Ok(None);
                }
                collectTable(&table, &src, Some(&mut vec![view.clone()]))?;
            } else if view.kind == SOURCE_PLAIN {
                let src = objectOf(&view.source)?;
                for key_ in src.own_keys()? { if !isHidden(view, &key_)? { table.set(key_, src.clone()) } }
            } else {
                // a store or a memo: keys can change, no table
                view.table.set(ViewTable::Null);
                return Ok(None);
            }
            view.table.set(ViewTable::Table(table.clone()));
            Ok(Some(table))
        }
    }
}

/// `Object.prototype.propertyIsEnumerable.call(o, key)` (a module-level `const` in the TypeScript)
fn propertyIsEnumerable(o: &Object, key_: &PropertyKey) -> R<bool> {
    Ok(o.get_own_property_descriptor(key_)?.is_some_and(|d| d.enumerable != Some(false)))
}

/// The user-facing key set of a resolved table: its keys enumerable on the owning leaf (#2769). Fixed, like the
/// table, so it is built once per view.
fn tableOwnKeys(view: &ViewRecord, table: &Map<PropertyKey, Object>) -> R<Vec<PropertyKey>> {
    if let Some(keys) = view.keys().get() { return Ok(keys) }
    let mut keys = vec![];
    for (key_, leaf) in entries(table) { if propertyIsEnumerable(&leaf, &key_)? { keys.push(key_) } }
    view.keys().set(Some(keys.clone()));
    Ok(keys)
}

/// The descriptor for a table key (its owning leaf's, truthful), the shape cached per key so an enumeration does not
/// re-read the leaf's descriptor each pass. An accessor reads live, so it is reused as is; a data descriptor is
/// rebuilt with the current value.
fn tableDescriptor(view: &ViewRecord, table: &Map<PropertyKey, Object>, key_: &PropertyKey) -> R<Option<Descriptor>> {
    let Some(leaf) = table.get(key_) else { return Ok(None) };
    let descs = match view.descs().get() {
        Some(d) => d,
        None => { let d = Map::new(); view.descs().set(Some(d.clone())); d }
    };
    let Some(cached) = descs.get(key_) else {
        let Some(cached) = sourceDescriptor(&leaf.to_value(), SOURCE_PLAIN, key_, false)? else { return Ok(None) };
        descs.set(key_.clone(), cached.clone());
        return Ok(Some(cached));
    };
    if !undef(&cached.get) { return Ok(Some(cached)) }
    Ok(Some(Descriptor {
        configurable: Some(true),
        enumerable: cached.enumerable,
        writable: cached.writable,
        value: Some(leaf.get(key_)?),
        ..Default::default()
    }))
}

/// Per-key trap reads a view takes before building its table, from the break-even (a build ~60 ns per key, a walk
/// ~20 ns per source, about five keys a leaf: ~15 reads).
const READS_FOR_TABLE: u32 = 16;

/// The table for a per-key trap: the one a view HAS, the one this read pays for, or none (a walk answers).
fn mergeReadTable(view: &Obj<MergeView>) -> R<Option<Map<PropertyKey, Object>>> {
    match view.table.get() {
        ViewTable::Null => Ok(None),
        ViewTable::Table(t) => Ok(Some(t)),
        ViewTable::Count(n) => {
            if n + 1 < READS_FOR_TABLE {
                view.table.set(ViewTable::Count(n + 1));
                return Ok(None);
            }
            mergeTable(view)
        }
    }
}

/// Only for an omit over a merge (`kind === SOURCE_MERGE`, the caller checks): an omit over one object reads it
/// directly, nothing a table would shorten.
fn omitReadTable(view: &Obj<OmitView>) -> R<Option<Map<PropertyKey, Object>>> {
    match view.table.get() {
        ViewTable::Null => Ok(None),
        ViewTable::Table(t) => Ok(Some(t)),
        ViewTable::Count(n) => {
            if n + 1 < READS_FOR_TABLE {
                view.table.set(ViewTable::Count(n + 1));
                return Ok(None);
            }
            omitTable(view)
        }
    }
}

/// The table a record HAS (built already), or `None`: what a nested walk asks (it counts no reads of its own: the
/// outer view decides for the whole tree).
fn tableOf(view: &ViewRecord) -> Option<Map<PropertyKey, Object>> {
    view.table().with(|t| match t { ViewTable::Table(t) => Some(t.clone()), _ => None })
}

// MISSING = Symbol(): "no entry has the key", distinct from an entry holding `undefined` — `None` in
// `mergeLookup`'s `Option<Value>`.

/// The read: the value of the last entry that has the key, or `None` (MISSING). ONE walk: a nested omit-over-merge
/// entry answers presence and value together.
fn mergeLookup(view: &Obj<MergeView>, property: &PropertyKey) -> R<Option<Value>> {
    if let Some(table) = tableOf(&ViewRecord::Merge(view.clone())) {
        return Ok(match table.get(property) { None => None, Some(leaf) => Some(leaf.get(property)?) });
    }
    let (f, k) = (&view.sources, &view.kinds);
    for i in (0..f.len()).rev() {
        let kind = at(k, i);
        // The common leaf first, read in place.
        if kind == SOURCE_PLAIN {
            let s = objectOf(&at(f, i))?;
            if s.has(property)? { return Ok(Some(s.get(property)?)) }
            continue;
        }
        if kind == SOURCE_OMIT {
            let v = at(f, i).get::<Obj<OmitView>>();
            if isHidden(&v, property)? { continue }
            if v.kind == SOURCE_MERGE {
                let value = mergeLookup(&v.source.get(), property)?;
                if value.is_some() { return Ok(value) }
                continue;
            }
            let s = viewSource(&v)?;
            if s.has(property)? { return Ok(Some(s.get(property)?)) }
        } else {
            let s = leafOf(&at(f, i), kind)?;
            if s.has(property)? { return Ok(Some(s.get(property)?)) }
        }
    }
    Ok(None)
}

fn mergeGet(view: &Obj<MergeView>, property: &PropertyKey) -> R<Value> {
    Ok(mergeLookup(view, property)?.unwrap_or_default())
}

/// `key in merge`, on the record.
fn mergeHas(view: &Obj<MergeView>, property: &PropertyKey) -> R<bool> {
    if let Some(table) = tableOf(&ViewRecord::Merge(view.clone())) { return Ok(table.has(property)) }
    let (f, k) = (&view.sources, &view.kinds);
    for i in (0..f.len()).rev() { if sourceHas(&at(f, i), at(k, i), property)? { return Ok(true) } }
    Ok(false)
}

/// The proxy's `getOwnPropertyDescriptor`, on the record.
fn mergeDescriptor(view: &Obj<MergeView>, property: &PropertyKey) -> R<Option<Descriptor>> {
    let record = ViewRecord::Merge(view.clone());
    if let Some(table) = tableOf(&record) { return tableDescriptor(&record, &table, property) }
    let (f, k) = (&view.sources, &view.kinds);
    for i in (0..f.len()).rev() {
        if !sourceHas(&at(f, i), at(k, i), property)? { continue }
        // `in` also answers for inherited keys, which have no own descriptor.
        return Ok(Some(match sourceDescriptor(&at(f, i), at(k, i), property, true)? {
            Some(d) => d,
            None => {
                let (view, property) = (view.clone(), property.clone());
                accessorDescriptor(reader(move || mergeGet(&view, &property)), None)
            }
        }));
    }
    Ok(None)
}

/// Own keys of a merge record in merged order; `enumerable` selects the user-facing set (#2769), `filter` is the
/// omit this record is read through, applied as the keys are gathered. (A list with `indexOf`, not a Set: a props
/// object has a dozen keys.)
fn mergeKeysOf(view: &Obj<MergeView>, enumerable: bool, filter: Option<&Obj<OmitView>>) -> R<Vec<PropertyKey>> {
    let mut out = vec![];
    let mut filters = filter.map(|f| vec![f.clone()]);
    collectKeys(view, filters.as_mut(), enumerable, &mut out, None)?;
    Ok(out)
}

/// One pass over a merge record's leaves (through nested omit-over-merge entries, `filters` the omits enclosing the
/// current leaf), appending each leaf's keys to `keys` in merged order (a key already listed moves to the end) and,
/// when `owners` is given, the object that owns each key at the same index. A memo leaf is resolved once here.
fn collectKeys(
    view: &Obj<MergeView>,
    mut filters: Option<&mut Vec<Obj<OmitView>>>,
    enumerable: bool,
    keys: &mut Vec<PropertyKey>,
    mut owners: Option<&mut Vec<Object>>,
) -> R<()> {
    let mut own: Vec<Obj<OmitView>> = vec![];
    let (f, k) = (&view.sources, &view.kinds);
    for i in 0..f.len() {
        let (mut leaf, mut kind) = (at(f, i), at(k, i));
        let mut filter: Option<Obj<OmitView>> = None;
        if kind == SOURCE_OMIT {
            let v = leaf.get::<Obj<OmitView>>();
            if v.kind == SOURCE_MERGE {
                let fs: &mut Vec<Obj<OmitView>> = match filters.as_deref_mut() { Some(fs) => fs, None => &mut own };
                fs.push(v.clone());
                collectKeys(&v.source.get(), Some(&mut *fs), enumerable, keys, owners.as_deref_mut())?;
                fs.pop();
                continue;
            }
            kind = v.kind;
            leaf = v.source.clone();
            filter = Some(v);
        }
        let leaf = leafOf(&leaf, kind)?;
        let ks = if enumerable { ownEnumerableKeys(&leaf)? } else { leafKeys(&leaf, kind)? };
        for key_ in ks {
            if let Some(filter) = &filter { if isHidden(filter, &key_)? { continue } }
            if hiddenByAny(filters.as_deref().map(|v| v.as_slice()), &key_)? { continue }
            addKey(keys, owners.as_deref_mut(), &key_, &leaf);
        }
    }
    Ok(())
}

/// Append `key` owned by `owner`, moving an earlier listing to the end: later wins, and the position is the last
/// owner's (the merged order).
fn addKey(keys: &mut Vec<PropertyKey>, mut owners: Option<&mut Vec<Object>>, key_: &PropertyKey, owner: &Object) {
    if let Some(at) = keys.iter().position(|k| k == key_) {
        keys.remove(at);
        if let Some(o) = owners.as_deref_mut() { o.remove(at); }
    }
    keys.push(key_.clone());
    if let Some(o) = owners { o.push(owner.clone()) }
}

/// @internal Every own string key of a props SOURCE (a plain object, a store or foreign proxy, or a merge/omit
/// view) appended to `keys` in merged order, with the object that owns each at the same index of `owners`: a key
/// already listed moves to the end. A consumer that reads each key once (`ssrElement`) then reads
/// `owners[i][keys[i]]`. Symbols are listed; the consumer skips them.
pub fn sourceOwners(s: &Object, keys: &mut Vec<PropertyKey>, owners: &mut Vec<Object>) -> R<()> {
    if s.has(&key(PROXY()))? {
        match viewOf(&s.to_value())? {
            None => {
                // a store: one `ownKeys` trap, reads through `[]`
                for k in s.own_keys()? { addKey(keys, Some(&mut *owners), &k, s) }
                return Ok(());
            }
            Some(ViewRecord::Omit(view)) => {
                if view.kind == SOURCE_MERGE {
                    return collectKeys(&view.source.get(), Some(&mut vec![view.clone()]), false, keys, Some(owners));
                }
                let leaf = viewSource(&view)?;
                for k in leafKeys(&leaf, view.kind)? { if !isHidden(&view, &k)? { addKey(keys, Some(&mut *owners), &k, &leaf) } }
                return Ok(());
            }
            Some(ViewRecord::Merge(view)) => return collectKeys(&view, None, false, keys, Some(owners)),
        }
    }
    for k in s.keys()? { addKey(keys, Some(&mut *owners), &k, s) }
    Ok(())
}

/// The user-facing key set of a merge record, read through `filter` if given.
fn mergeEnumerableKeys(view: &Obj<MergeView>, filter: Option<&Obj<OmitView>>) -> R<Vec<PropertyKey>> {
    let Some(table) = mergeTable(view)? else { return mergeKeysOf(view, true, filter) };
    let keys = tableOwnKeys(&ViewRecord::Merge(view.clone()), &table)?;
    let Some(filter) = filter else { return Ok(keys) };
    let mut out = vec![];
    for k in keys { if !isHidden(filter, &k)? { out.push(k) } }
    Ok(out)
}

/// `mergeTraps`: the handler of a `merge()` proxy. Solid shares one handler object and makes the `MergeView` the
/// proxy's target; here each proxy's handler holds its record (the target is an empty shell).
pub struct MergeTraps {
    pub view: Obj<MergeView>,
}
impl ProxyHandler for MergeTraps {
    fn get(&self, _target: &Object, property: &PropertyKey, receiver: &Value) -> R<Value> {
        let view = &self.view;
        // The private keys are symbols; a string read (every prop) skips the compares. `$TARGET` is answered so a
        // store check never walks the sources (a leaf that is a store would answer it).
        if property.is_symbol() {
            if isSym(property, PROXY()) { return Ok(receiver.clone()) }
            if isSym(property, RECORD()) { return Ok(Value::keyed(view.clone())) }
            if isSym(property, TARGET()) { return Ok(Value::undefined()) }
        }
        // A trap read counts toward the table (see `mergeReadTable`); `mergeReadTable` and the plain walk of
        // `mergeLookup` are inlined here (a component's props view is a few plain objects read once per key on the
        // server). A leaf that is not plain hands the walk to `mergeGet`, which starts over.
        let table = match view.table.get() {
            ViewTable::Count(state) => {
                if state + 1 < READS_FOR_TABLE {
                    view.table.set(ViewTable::Count(state + 1));
                    let (f, k) = (&view.sources, &view.kinds);
                    for i in (0..f.len()).rev() {
                        if at(k, i) != SOURCE_PLAIN { return mergeGet(view, property) }
                        // Read first, `in` only to tell a missing key from one holding undefined: the last source
                        // is the one that usually has the key.
                        let s = objectOf(&at(f, i))?;
                        let v = s.get(property)?;
                        if !v.is_undefined() || s.has(property)? { return Ok(v) }
                    }
                    return Ok(Value::undefined());
                }
                match mergeTable(view)? { None => return mergeGet(view, property), Some(t) => t }
            }
            ViewTable::Null => return mergeGet(view, property),
            ViewTable::Table(t) => t,
        };
        match table.get(property) { None => Ok(Value::undefined()), Some(leaf) => leaf.get(property) }
    }
    fn has(&self, _target: &Object, property: &PropertyKey) -> R<bool> {
        if isSym(property, PROXY()) { return Ok(true) }
        if isSym(property, TARGET()) || isSym(property, RECORD()) { return Ok(false) }
        if let Some(table) = mergeReadTable(&self.view)? { return Ok(table.has(property)) }
        mergeHas(&self.view, property)
    }
    /// `set: trueFn`
    fn set(&self, _target: &Object, _property: &PropertyKey, _value: Value, _receiver: &Value) -> R<bool> { Ok(trueFn()) }
    /// `deleteProperty: trueFn`
    fn delete_property(&self, _target: &Object, _property: &PropertyKey) -> R<bool> { Ok(trueFn()) }
    fn get_own_property_descriptor(&self, _target: &Object, property: &PropertyKey) -> R<Option<Descriptor>> {
        if isSym(property, PROXY()) || isSym(property, TARGET()) || isSym(property, RECORD()) { return Ok(None) }
        if let Some(table) = mergeReadTable(&self.view)? { return tableDescriptor(&ViewRecord::Merge(self.view.clone()), &table, property) }
        mergeDescriptor(&self.view, property)
    }
    fn own_keys(&self, _target: &Object) -> R<Vec<PropertyKey>> { mergeEnumerableKeys(&self.view, None) }
    #[cfg(not(limonite))]
    fn trace(&self, t: &mut gcmodule::Tracer) { port::Trace::trace(&self.view, t) }
}

/// `omitTraps`: the handler of an `omit()` proxy (holding its record, as `MergeTraps`). An omit view reads its
/// source directly; over a merge record, the merge's own walk by function call, never a trap. Once an enumeration
/// or the read count has built its table every trap answers from that instead.
pub struct OmitTraps {
    pub view: Obj<OmitView>,
}
impl ProxyHandler for OmitTraps {
    fn get(&self, _target: &Object, property: &PropertyKey, receiver: &Value) -> R<Value> {
        let view = &self.view;
        if isSym(property, PROXY()) { return Ok(receiver.clone()) }
        // `$RECORD` is THIS view, never the underlying merge's record, which is unfiltered: handing a re-merge the
        // merge's own sources would leak the omitted keys (#3014).
        if isSym(property, RECORD()) { return Ok(Value::keyed(view.clone())) }
        if isSym(property, TARGET()) { return Ok(Value::undefined()) }
        if view.kind == SOURCE_MERGE {
            if let Some(table) = omitReadTable(view)? {
                return match table.get(property) { None => Ok(Value::undefined()), Some(leaf) => leaf.get(property) };
            }
            if isHidden(view, property)? { return Ok(Value::undefined()) }
            return mergeGet(&view.source.get(), property);
        }
        if isHidden(view, property)? { return Ok(Value::undefined()) }
        viewSource(view)?.get(property)
    }
    fn has(&self, _target: &Object, property: &PropertyKey) -> R<bool> {
        let view = &self.view;
        if isSym(property, PROXY()) { return Ok(true) }
        if isSym(property, TARGET()) || isSym(property, RECORD()) { return Ok(false) }
        if view.kind == SOURCE_MERGE {
            if let Some(table) = omitReadTable(view)? { return Ok(table.has(property)) }
            if isHidden(view, property)? { return Ok(false) }
            return mergeHas(&view.source.get(), property);
        }
        if isHidden(view, property)? { return Ok(false) }
        viewSource(view)?.has(property)
    }
    /// `set: trueFn`
    fn set(&self, _target: &Object, _property: &PropertyKey, _value: Value, _receiver: &Value) -> R<bool> { Ok(trueFn()) }
    /// `deleteProperty: trueFn`
    fn delete_property(&self, _target: &Object, _property: &PropertyKey) -> R<bool> { Ok(trueFn()) }
    fn get_own_property_descriptor(&self, _target: &Object, property: &PropertyKey) -> R<Option<Descriptor>> {
        let view = &self.view;
        if isSym(property, PROXY()) || isSym(property, TARGET()) || isSym(property, RECORD()) { return Ok(None) }
        if view.kind == SOURCE_MERGE {
            if let Some(table) = omitReadTable(view)? { return tableDescriptor(&ViewRecord::Omit(view.clone()), &table, property) }
        }
        sourceDescriptor(&Value::keyed(view.clone()), SOURCE_OMIT, property, false)
    }
    fn own_keys(&self, _target: &Object) -> R<Vec<PropertyKey>> {
        let view = &self.view;
        if view.kind == SOURCE_MERGE {
            if let Some(table) = omitTable(view)? { return tableOwnKeys(&ViewRecord::Omit(view.clone()), &table) }
            // No table (a store or memo leaf): the merge's own key set, filtered.
            return sourceEnumerableKeys(&Value::keyed(view.clone()), SOURCE_OMIT);
        }
        let keys = viewSource(view)?.own_keys()?;
        let mut out = vec![];
        for k in keys { if !isHidden(view, &k)? { out.push(k) } }
        Ok(out)
    }
    #[cfg(not(limonite))]
    fn trace(&self, t: &mut gcmodule::Tracer) { port::Trace::trace(&self.view, t) }
}

/// @internal The flattened sources behind a `merge()` proxy, or `None`. A merge's writes are no-ops, so its sources
/// are the whole truth; a COPY of a merge carries no sources (`ownKeys` never lists `$RECORD`, #3384).
pub fn mergeSources(o: &Value) -> R<Option<Array<Value>>> { Ok(mergeView(o)?.map(|r| r.sources.clone())) }

/// One argument of `merge(...sources)` / `omit(props, ..)`: `typeof s === "function"` or not
#[derive(Clone)]
pub enum PropsSource {
    /// a props object (a plain object, a store, a merge/omit proxy), or a falsy value (merge skips it); a function
    /// value here counts as `Fn`
    Value(Value),
    /// a function: merge makes it a memo-backed source (`SOURCE_MEMO`); omit reads it on every access
    Fn(Accessor),
}
impl PropsSource {
    /// the function, when `typeof s === "function"`
    fn function(&self) -> Option<Accessor> {
        match self { PropsSource::Fn(f) => Some(f.clone()), PropsSource::Value(v) if v.is_function() => Some(callable(v)), _ => None }
    }
    /// the argument as a value
    fn value(&self) -> Value {
        match self { PropsSource::Value(v) => v.clone(), PropsSource::Fn(f) => Value::new(f.clone()) }
    }
}

/// Merges props-like objects into one live VIEW that preserves reactivity: a read goes to the right-most source
/// defining the key (later sources override, like `Object.assign`); function sources are memo-backed; writes are
/// no-ops. A single non-function source is returned as is. To own a mutable object, copy it.
pub fn merge(sources: &[PropsSource]) -> R<Value> {
    if sources.len() == 1 && sources[0].function().is_none() { return Ok(sources[0].value()) }
    let flattened: Array<Value> = Array::new();
    let kinds: Array<SourceKind> = Array::new();
    // The one non-falsy source, if there is exactly one: it IS the merge.
    let mut only: Option<&PropsSource> = None;
    let mut count = 0;
    for s in sources {
        let f = s.function();
        if f.is_none() && !s.value().truthy() { continue }
        count += 1;
        only = Some(s);
        if let Some(f) = f {
            // OBSERVE: names it "merge" and exempts it from UNSTABLE_MEMO_OUTPUT (`_extraConfig: CONFIG_KEY_BAG`);
            // prod passes no options.
            let memo = createMemo(Func::from_rc(Rc::new(move |_: Option<Value>| f())), None)?;
            flattened.push(Value::new(memo.to_fn()));
            kinds.push(SOURCE_MEMO);
            continue;
        }
        let v = s.value();
        let o = objectOf(&v)?;
        if o.has(&key(PROXY()))? {
            // A store (or a foreign proxy) is a leaf as it is. A merge() proxy is flattened through: its writes are
            // no-ops, so its sources are exactly what it reads. An omit() proxy joins as its view record: ONE entry,
            // its filter travelling with it (never the merge's own sources, which would leak the omitted keys,
            // #3014).
            match recordOf(&o)? {
                Some(ViewRecord::Merge(r)) => {
                    for j in 0..r.sources.len() {
                        flattened.push(at(&r.sources, j));
                        kinds.push(at(&r.kinds, j));
                    }
                }
                Some(ViewRecord::Omit(r)) => {
                    flattened.push(Value::keyed(r));
                    kinds.push(SOURCE_OMIT);
                }
                None => {
                    flattened.push(v);
                    kinds.push(SOURCE_PROXY);
                }
            }
            continue;
        }
        flattened.push(v);
        kinds.push(SOURCE_PLAIN);
    }
    if SUPPORTS_PROXY {
        if count == 1 {
            if let Some(only) = only { if only.function().is_none() { return Ok(only.value()) } }
        }
        // Always a view, never a copy (#3448): O(1) to create, it reads through to the sources, so a data property
        // on a source is read live, like a getter. Copies of the result never carry $RECORD (#3384).
        let view = Obj::new(MergeView::new(flattened, kinds));
        return Ok(Proxy::new(&Object::new(), Rc::new(MergeTraps { view })).to_value());
    }

    // No Proxy: an eager descriptor copy, semantics as close to the view as a plain object allows (getters stay
    // live; data properties are snapshots).
    let defined = Object::create(None);
    let mut nonTargetKey = false;
    let mut lastIndex = flattened.len() as isize - 1;
    let mut i = lastIndex;
    while i >= 0 {
        let source = at(&flattened, i as usize);
        if !source.truthy() {
            if i == lastIndex { lastIndex -= 1 }
            i -= 1;
            continue;
        }
        let source = objectOf(&source)?;
        let sourceKeys: Vec<PropertyKey> = source.own_keys()?.into_iter().filter(|k| !k.is_symbol()).collect();
        for key_ in sourceKeys.iter().rev() {
            if matches!(key_.as_str().as_deref(), Some("__proto__") | Some("constructor")) { continue }
            if !defined.get(key_)?.truthy() {
                nonTargetKey = nonTargetKey || i != lastIndex;
                let desc = source.get_own_property_descriptor(key_)?.unwrap_or_default();
                let desc = match desc.get.as_ref().filter(|g| g.truthy()) {
                    Some(get) => {
                        // `desc.get.bind(source)`
                        let (get, src) = (get.clone(), source.to_value());
                        let bound = Value::function(Func::from_rc(Rc::new(move |_: &Value, args: &[Value]| get.call(&src, args))));
                        Descriptor { enumerable: Some(true), configurable: Some(true), get: Some(bound), ..Default::default() }
                    }
                    None => desc,
                };
                defined.set(key_, Value::new(desc))?;
            }
        }
        i -= 1;
    }
    if !nonTargetKey { return Ok(if lastIndex >= 0 { at(&flattened, lastIndex as usize) } else { Value::undefined() }) }
    let target = Object::new();
    let definedKeys = defined.keys()?;
    for key_ in definedKeys.iter().rev() {
        let desc = defined.get(key_)?.get::<Descriptor>();
        if desc.get.as_ref().is_some_and(|g| g.truthy()) { target.define_property(key_, desc)?; } else { target.set(key_, desc.value.unwrap_or_default())?; }
    }
    Ok(target.to_value())
}

/// `omit(props, ...keys)` (the key-list overload): a live view of `props` with the listed keys hidden; tracking on
/// the rest is preserved (the equivalent of `splitProps(p, ["a","b"])[1]`).
pub fn omit(props: &PropsSource, keys: Vec<PropertyKey>) -> R<Object> { omitHidden(props, Hidden::Keys(keys)) }

/// `omit(props, hidden)` (the predicate overload): hides keys by rule (`k => k[0] === "$"`), without enumerating.
pub fn omitBy(props: &PropsSource, hidden: Func<dyn Fn(&PropertyKey) -> R<bool>>) -> R<Object> {
    omitHidden(props, Hidden::Fn(hidden))
}

/// `omit`'s implementation, both overloads (`hidden`: the key list or the predicate)
fn omitHidden(props: &PropsSource, hidden: Hidden) -> R<Object> {
    let mut hidden = hidden;
    if SUPPORTS_PROXY {
        // A view over a view folds: one record, both filters, the original source. Over a merge() proxy the source
        // is the merge's RECORD (see OmitView): one record whatever the leaf count, read by function call.
        let mut source = props.value();
        let mut kind = SOURCE_PLAIN;
        if let Some(f) = props.function() {
            source = Value::new(f);
            kind = SOURCE_MEMO;
        } else {
            let o = objectOf(&source)?;
            if o.has(&key(PROXY()))? {
                kind = SOURCE_PROXY;
                match recordOf(&o)? {
                    Some(ViewRecord::Omit(r)) => {
                        source = r.source.clone();
                        kind = r.kind;
                        hidden = combineHidden(&r.hidden, &hidden);
                    }
                    Some(ViewRecord::Merge(r)) => {
                        source = Value::keyed(r);
                        kind = SOURCE_MERGE;
                    }
                    None => {}
                }
            }
        }
        let view = Obj::new(OmitView::new(source, kind, hidden));
        return Ok(Proxy::new(&Object::new(), Rc::new(OmitTraps { view })));
    }
    // No Proxy: a copy. (Solid hides by a `Set` when the key list is long: the same answer.)
    let props = objectOf(&props.value())?;
    let result = Object::new();
    let propNames: Vec<PropertyKey> = props.own_keys()?.into_iter().filter(|k| !k.is_symbol()).collect();
    for propName in propNames {
        if hidden.hides(&propName)? { continue }
        let desc = props.get_own_property_descriptor(&propName)?.unwrap_or_default();
        let accessor = !undef(&desc.get) || !undef(&desc.set);
        if !accessor && desc.enumerable == Some(true) && desc.writable == Some(true) && desc.configurable == Some(true) {
            result.set(&propName, desc.value.unwrap_or_default())?;
        } else if accessor {
            // An accessor is re-homed with its source as receiver, never copied as is: a props getter is only defined
            // for a read THROUGH its own object.
            let bind = |f: &Option<Value>| -> Option<Value> {
                f.as_ref().filter(|f| f.truthy()).map(|f| {
                    let (f, src) = (f.clone(), props.to_value());
                    Value::function(Func::from_rc(Rc::new(move |_: &Value, args: &[Value]| f.call(&src, args))))
                })
            };
            result.define_property(&propName, Descriptor {
                enumerable: desc.enumerable,
                configurable: Some(true),
                get: bind(&desc.get),
                set: bind(&desc.set),
                ..Default::default()
            })?;
        } else {
            result.define_property(&propName, desc)?;
        }
    }
    Ok(result)
}

// ---- what the cycle collector follows (natively)
#[cfg(not(limonite))]
mod trace {
    use super::*;
    use gcmodule::Tracer;
    use port::Trace;
    impl Trace for ViewTable {
        fn trace(&self, t: &mut Tracer) { if let ViewTable::Table(m) = self { m.trace(t) } }
        fn is_type_tracked() -> bool { true }
    }
    impl Trace for OmitView {
        fn trace(&self, t: &mut Tracer) { self.table.trace(t) }
        fn is_type_tracked() -> bool { true }
    }
    impl Trace for MergeView {
        fn trace(&self, t: &mut Tracer) { self.table.trace(t); self.sources.trace(t); self.kinds.trace(t) }
        fn is_type_tracked() -> bool { true }
    }
}
impl port::WeakKeyed for OmitView {}
impl port::WeakKeyed for MergeView {}
