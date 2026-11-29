//! Port of `packages/universal/src/universal.ts` (solid-js@2.0.4): `createRenderer`, Solid's runtime for custom
//! renderers. The host gives its node operations ([`RendererOptions`]); the renderer gives back Solid's
//! compiled-output contract over them ([`Renderer`]: `insert`, `spread`, `render`, ...).
//!
//! Value-based like lazuli-signals: a host node is a `Value` (on the web the host's JS object; natively whatever the
//! backend uses, such as `Value::keyed(Obj<MyNode>)`). A children tree is what `flatten` reads: an `Array<Value>`
//! for an array, an `Accessor` or a `SourceAccessor` for a function, a `String` or a number for text, `undefined`
//! (or `null`) for nothing, any other value a node. A props object is a `port::Object` (a plain object, a store, a
//! `merge()`/`omit()` view); a ref is a function value (`Value::function`) or an array of them.
//!
//! Solid's closures over the destructured options are `Renderer` methods; the state a closure of the TypeScript
//! captures and the effects keep (`current`, `ran`, `prevProps`, `mounted`) is a small struct in an `Obj`, which the
//! effect functions capture with `Func::traced` (natively the collector sees through them).
#![allow(dead_code)]
use lazuli_signals::boundaries::{flatten, FlattenOptions};
use lazuli_signals::core::core::{runRefCallback, untrack};
use lazuli_signals::core::owner::{createRoot as root, getOwner};
use lazuli_signals::core::scheduler::flush;
use lazuli_signals::core::types::{Disposable, NodeOptions};
use lazuli_signals::core::R;
use lazuli_signals::signals::{createMemo, createRenderEffect, Accessor, ComputeFunction, EffectFunction, EffectOptions,
    SourceAccessor};
use lazuli_signals::store::utils::{merge as mergeProps, resolvedTable, sourceGet, sourceHas, sourceKeys, viewOf,
    hasStaticKeys, PropsSource, SourceKind, ViewRecord, SOURCE_MEMO, SOURCE_OMIT, SOURCE_PLAIN, SOURCE_PROXY};
use lazuli_signals::store::PROXY_KEY;
use port::{Array, Func, Map, Obj, Object, PropertyKey, Slot, Thrown, TypeError, Value};
use std::cell::Cell;
use std::rc::Rc;

// ---- helpers (no TypeScript counterpart)

/// `typeof v` over the children-tree representation (see the module): a thunk is `"function"`; anything else as
/// port's `typeof` (JS's own for a value from JS, a Rust `String` `"string"`, a Rust number `"number"`)
fn typeOf(v: &Value) -> &'static str {
    if v.is::<Accessor>() || v.is::<SourceAccessor>() { return "function" }
    v.type_of()
}
/// `typeof v === "function"`
fn isFunction(v: &Value) -> bool { v.is::<Accessor>() || v.is::<SourceAccessor>() || v.is_function() }
/// `v()`
fn callFunction(v: &Value) -> R<Value> {
    if v.is::<Accessor>() { return (v.get::<Accessor>())() }
    if v.is::<SourceAccessor>() { return v.get::<SourceAccessor>().get() }
    v.call(&Value::undefined(), &[])
}
/// `f(element)` (a thunk takes no argument: it is called with none)
fn callWith(f: &Value, element: &Value) -> R<()> {
    if f.is::<Accessor>() || f.is::<SourceAccessor>() { return callFunction(f).map(|_| ()) }
    f.call(&Value::undefined(), &[element.clone()]).map(|_| ())
}
/// `Array.isArray(v)` for a children tree
fn isArray(v: &Value) -> bool { v.is::<Array<Value>>() }
/// `Array.isArray(v)` for a value read from a props object, which may be a JS array (`port::Object`) as well
fn isAnyArray(v: &Value) -> bool { isArray(v) || Object::from_value(v).is_some_and(|o| o.is_array()) }
/// `v == null`
fn isNullish(v: &Value) -> bool { v.is_undefined() || v.is_null() }
/// `v.length` of an array (`None` for anything else)
fn length(v: &Value) -> Option<usize> { if isArray(v) { Some(v.get::<Array<Value>>().len()) } else { None } }
/// `a[i]` (out of range, a negative index or a hole: `undefined`)
fn at(a: &Array<Value>, i: isize) -> Value { if i < 0 { Value::undefined() } else { a.get(i as usize).unwrap_or_default() } }
/// `[...items]`
fn arrayOf(items: impl IntoIterator<Item = Value>) -> Array<Value> {
    let a = Array::new();
    for v in items { a.push(v) }
    a
}
fn key(s: &str) -> PropertyKey { PropertyKey::str(s) }
/// `prop === name` for a string key
fn isKey(k: &PropertyKey, name: &str) -> bool { k.as_str().is_some_and(|s| s == name) }
/// The object a value is, for an operation JS applies to an object (`in`, `[]`): a `TypeError` for anything else
fn objectOf(v: &Value) -> R<Object> {
    Object::from_value(v).ok_or_else(|| Thrown::new(TypeError("Cannot use 'in' operator to search in a non-object".into())))
}
/// `"" + v` for a string or a number
fn toText(v: &Value) -> String { v.as_string().unwrap_or_else(|| numberToString(v.to_number())) }
/// JS's `Number.prototype.toString()`: `port::number_to_string` (JS's own `String(n)` on the web; natively the
/// ECMAScript algorithm)
pub fn numberToString(x: f64) -> String { port::number_to_string(x) }
/// `r.flat(Infinity)` of an array (a children `Array` or an array object): nested arrays spread in, holes dropped
fn flatInfinity(r: &Value, out: &mut Vec<Value>) -> R<()> {
    if isArray(r) {
        let a = r.get::<Array<Value>>();
        for i in 0..a.len() { if let Some(v) = a.get(i) { if isAnyArray(&v) { flatInfinity(&v, out)? } else { out.push(v) } } }
        return Ok(());
    }
    let o = objectOf(r)?;
    let len = o.get(&key("length"))?.to_number() as u32;
    for i in 0..len {
        let k = PropertyKey::index(i);
        if !o.has(&k)? { continue }
        let v = o.get(&k)?;
        if isAnyArray(&v) { flatInfinity(&v, out)? } else { out.push(v) }
    }
    Ok(())
}
/// a `Map`'s entries, in order
fn entries<K: port::Key, V: port::Trace + Clone>(m: &Map<K, V>) -> Vec<(K, V)> {
    let mut out = vec![];
    m.for_each(|k, v| out.push((k, v)));
    out
}

// ---- types

/// `RendererOptions<NodeType>`: the host's node operations. A node is a `Value`; an optional argument (`anchor`,
/// `prev`) is `undefined` when absent.
pub struct RendererOptions {
    pub createElement: Func<dyn Fn(&str, Option<&Object>) -> R<Value>>,
    pub createTextNode: Func<dyn Fn(&str) -> R<Value>>,
    pub createSentinel: Option<Func<dyn Fn() -> R<Value>>>,
    pub replaceText: Func<dyn Fn(&Value, &str) -> R<()>>,
    pub isTextNode: Func<dyn Fn(&Value) -> R<bool>>,
    /// `setProperty(node, name, value, prev?)`
    pub setProperty: Func<dyn Fn(&Value, &str, &Value, &Value) -> R<()>>,
    /// `insertNode(parent, node, anchor?)`: before `anchor`, or last when it is `undefined` or `null`
    pub insertNode: Func<dyn Fn(&Value, &Value, &Value) -> R<()>>,
    pub removeNode: Func<dyn Fn(&Value, &Value) -> R<()>>,
    pub cleanupNodes: Option<Func<dyn Fn(&Value, &Array<Value>) -> R<()>>>,
    /// `getParentNode(node)`: the parent, or `undefined`/`null`
    pub getParentNode: Func<dyn Fn(&Value) -> R<Value>>,
    pub getFirstChild: Func<dyn Fn(&Value) -> R<Value>>,
    pub getNextSibling: Func<dyn Fn(&Value) -> R<Value>>,
}

/// Options for renderer-owned reactive effects (#3063). Custom renderers and their compiled output can label the
/// render effects created for dynamic inserts and spreads, so dev diagnostics (`OBSERVE.attribution`) can correlate a
/// signal write → application computation → renderer effect → output mutation chain end-to-end. Only meaningful to
/// development diagnostics; production ignores the name.
///
/// Solid passes the same object on to `createRenderEffect` (`{ sync: true, ...options, transparent: !options.scope }`)
/// and reads two more keys of it itself: the fields after `name` are those (`sync` absent is `None`).
#[derive(Clone, Default)]
pub struct RendererEffectOptions {
    /// Debug name for the renderer-owned reactive effect (dev mode only).
    pub name: Option<String>,
    pub loc: Option<String>,
    pub defer: bool,
    pub schedule: bool,
    pub sync: Option<bool>,
    /// the render effect is not transparent: the hole gets its own id scope
    pub scope: bool,
    /// (insert) called with what was inserted, after each insertion (`render` tracks its mount with it)
    pub onUpdate: Option<Func<dyn Fn(&Value) -> R<()>>>,
}

// const transparentOptions = { transparent: true, sync: true };
fn transparentOptions() -> EffectOptions { EffectOptions { transparent: true, sync: true, ..Default::default() } }
// const syncOptions = { sync: true };
fn syncOptions() -> NodeOptions { NodeOptions { sync: true, ..Default::default() } }

// Copied from @solidjs/web's render.js — same compiled-output contract. `scope: true` makes the render effect
// non-transparent so the hole gets its own id scope. memo is NOT transparent (#3033).
pub fn effect(f: ComputeFunction, effectFn: EffectFunction, options: Option<&RendererEffectOptions>) -> R<()> {
    createRenderEffect(
        f,
        effectFn,
        Some(&match options {
            Some(o) => EffectOptions {
                sync: o.sync.unwrap_or(true),
                name: o.name.clone(),
                loc: o.loc.clone(),
                defer: o.defer,
                schedule: o.schedule,
                transparent: !o.scope,
            },
            None => transparentOptions(),
        }),
    )
}
// No owner means an imperative read (a handler), which reads the screen (F-1).
/// `memo(fn)`: a memo of `fn` (a `SourceAccessor`) under an owner, else `fn` itself (both thunks)
pub fn memo(f: &Accessor, _equal: bool) -> R<Value> {
    if getOwner().is_some() {
        let c: ComputeFunction = Func::traced(f.clone(), |f: &Accessor, _prev: Option<Value>| f());
        Ok(Value::new(createMemo(c, Some(&syncOptions()))?))
    } else {
        Ok(Value::new(f.clone()))
    }
}

// Renderer-owned effects get stable fallback names so diagnostics and attribution can locate updates flowing through
// renderer output (#3063); callers override them via the trailing RendererEffectOptions argument. Observe-tier
// wiring: `"_SOLID_OBSERVE_"` is replaced at build time (true in dev and observe builds), so production folds this
// back to `options`. (Here: the `dev` feature, which includes the observe tier.)
fn named(options: Option<&RendererEffectOptions>, fallback: &str) -> Option<RendererEffectOptions> {
    if cfg!(feature = "dev") && options.map_or(true, |o| o.name.is_none()) {
        Some(RendererEffectOptions { name: Some(fallback.into()), ..options.cloned().unwrap_or_default() })
    } else {
        options.cloned()
    }
}

port::thread_local! {
    // const INNER_OWNED = {};
    static INNER_OWNED_: Value = Object::new().to_value();
}
fn INNER_OWNED() -> Value { INNER_OWNED_.with(|v| v.clone()) }

/// `Renderer<NodeType>`: what `createRenderer` returns. A handle: clones share the renderer.
#[derive(Clone)]
pub struct Renderer(Obj<RendererState>);
pub struct RendererState {
    options: RendererOptions,
    /// EDGE: what a value read from a props object is as a children tree. Natively props hold Rust values already
    /// (`None`); bindings whose props objects hold host values (the web's JS strings and arrays) convert them here.
    childIn: Option<Func<dyn Fn(Value) -> R<Value>>>,
}

pub fn createRenderer(options: RendererOptions) -> Renderer { createRenderer_edge(options, None) }
/// `createRenderer(options)` for a binding whose props objects hold host values: `childIn` turns one (a JS string, a JS
/// array of nodes and thunks) into the children tree the renderer reads (see `RendererState::childIn`)
pub fn createRenderer_edge(options: RendererOptions, childIn: Option<Func<dyn Fn(Value) -> R<Value>>>) -> Renderer {
    Renderer(Obj::new(RendererState { options, childIn }))
}

/// The state `insert`'s effects keep: its arguments and `current`/`ran`
pub struct Insert {
    r: Renderer,
    parent: Value,
    accessor: Value,
    marker: Value,
    multi: bool,
    options: Option<RendererEffectOptions>,
    effectOptions: Option<RendererEffectOptions>,
    onUpdate: Option<Func<dyn Fn(&Value) -> R<()>>>,
    current: Slot<Value>,
    ran: Cell<bool>,
}
/// The state `spread`'s effects keep: its arguments and `prevProps`
pub struct Spread {
    r: Renderer,
    node: Value,
    props: Value,
    prevProps: Object,
}
/// The state `render` keeps for its returned dispose: `disposer`, `disposed`, `mounted`
pub struct Render {
    r: Renderer,
    element: Value,
    disposer: Slot<Option<Disposable>>,
    disposed: Cell<bool>,
    mounted: Slot<Array<Value>>,
}

impl Renderer {
    fn o(&self) -> &RendererOptions { &self.0.options }

    // ---- the host's operations, as the TypeScript calls the destructured options

    pub fn createElement(&self, tag: &str, staticProps: Option<&Object>) -> R<Value> { (self.o().createElement)(tag, staticProps) }
    pub fn createTextNode(&self, value: &str) -> R<Value> { (self.o().createTextNode)(value) }
    // createSentinel = () => createTextNode("")
    fn createSentinel(&self) -> R<Value> { match &self.o().createSentinel { Some(f) => f(), None => self.createTextNode("") } }
    fn isTextNode(&self, node: &Value) -> R<bool> { (self.o().isTextNode)(node) }
    fn replaceText(&self, textNode: &Value, value: &str) -> R<()> { (self.o().replaceText)(textNode, value) }
    pub fn insertNode(&self, parent: &Value, node: &Value, anchor: &Value) -> R<()> { (self.o().insertNode)(parent, node, anchor) }
    fn removeNode(&self, parent: &Value, node: &Value) -> R<()> { (self.o().removeNode)(parent, node) }
    fn setProperty(&self, node: &Value, name: &str, value: &Value, prev: &Value) -> R<()> { (self.o().setProperty)(node, name, value, prev) }
    fn getParentNode(&self, node: &Value) -> R<Value> { (self.o().getParentNode)(node) }
    fn getFirstChild(&self, node: &Value) -> R<Value> { (self.o().getFirstChild)(node) }
    fn getNextSibling(&self, node: &Value) -> R<Value> { (self.o().getNextSibling)(node) }
    /// EDGE: a value read from a props object, as a children tree (see `RendererState::childIn`)
    fn childIn(&self, v: Value) -> R<Value> { match &self.0.childIn { Some(f) => f(v), None => Ok(v) } }

    /// `insert(parent, accessor, marker?, initial?, options?)`: `accessor` is a function (a thunk) or a children
    /// tree; `marker` `undefined` when absent (`null`: a region at the end of `parent`); `initial` `undefined` when
    /// absent
    pub fn insert(&self, parent: &Value, accessor: Value, marker: Value, initial: Value, options: Option<&RendererEffectOptions>) -> R<()> {
        let onUpdate = options.and_then(|o| o.onUpdate.clone());
        let mut effectOptions = options.cloned();
        if onUpdate.is_some() {
            effectOptions = options.map(|o| RendererEffectOptions { onUpdate: None, ..o.clone() });
        }
        effectOptions = named(effectOptions.as_ref(), "renderer insert");
        let multi = !marker.is_undefined();
        let mut initial = initial;
        if multi && !initial.truthy() { initial = Value::new(Array::<Value>::new()) }
        let mut accessor = accessor;
        if !isFunction(&accessor) {
            accessor = self.normalize(accessor, multi, true)?;
            if !isFunction(&accessor) {
                self.insertExpression(parent, &accessor, &initial, &marker)?;
                if let Some(onUpdate) = &onUpdate { onUpdate(&accessor)? }
                return Ok(());
            }
        }
        if multi && length(&initial) == Some(0) {
            let sentinel = self.createSentinel()?;
            self.insertNode(parent, &sentinel, &marker)?;
            initial = Value::new(arrayOf([sentinel]));
        }
        // let current = initial; let ran = false;
        let ctx = Obj::new(Insert {
            r: self.clone(), parent: parent.clone(), accessor, marker, multi, options: options.cloned(), effectOptions,
            onUpdate, current: Slot::new(initial), ran: Cell::new(false),
        });
        effect(
            Func::traced(ctx.clone(), |c: &Obj<Insert>, _prev: Option<Value>| {
                let value = c.r.normalize(callFunction(&c.accessor)?, c.multi, true)?;
                let again = c.ran.get();
                c.ran.set(true);
                if !isFunction(&value) { return Ok(value) }
                effect(
                    Func::traced((c.clone(), value), |(c, value): &(Obj<Insert>, Value), _prev: Option<Value>| {
                        c.r.normalize(value.clone(), c.multi, false)
                    }),
                    Func::traced(c.clone(), |c: &Obj<Insert>, inner: Value, _prev: Value| {
                        c.r.insertExpression(&c.parent, &inner, &c.current.get(), &c.marker)?;
                        c.current.set(inner);
                        if let Some(onUpdate) = &c.onUpdate { onUpdate(&c.current.get())? }
                        Ok(None)
                    }),
                    (if again && !c.options.as_ref().is_some_and(|o| o.schedule) {
                        Some(RendererEffectOptions { schedule: true, ..c.effectOptions.clone().unwrap_or_default() })
                    } else {
                        c.effectOptions.clone()
                    }).as_ref(),
                )?;
                Ok(INNER_OWNED())
            }),
            Func::traced(ctx.clone(), |c: &Obj<Insert>, value: Value, _prev: Value| {
                if value.strict_eq(&INNER_OWNED()) { return Ok(None) }
                c.r.insertExpression(&c.parent, &value, &c.current.get(), &c.marker)?;
                c.current.set(value);
                if let Some(onUpdate) = &c.onUpdate { onUpdate(&c.current.get())? }
                Ok(None)
            }),
            ctx.effectOptions.as_ref(),
        )
    }

    fn insertExpression(&self, parent: &Value, value: &Value, current: &Value, marker: &Value) -> R<()> {
        if value.strict_eq(current) { return Ok(()) }
        let t = typeOf(value);
        let multi = !marker.is_undefined();

        if t == "string" || t == "number" {
            // if (t === "number") value = value.toString();
            let value = toText(value);
            let tc = typeOf(current);
            if tc == "string" || tc == "number" {
                self.replaceText(&self.getFirstChild(parent)?, &value)?;
            } else {
                let text = self.createTextNode(&value)?;
                self.cleanChildren(parent, current, marker, &text)?;
            }
        } else if isNullish(value) {
            self.cleanChildren(parent, current, marker, &Value::undefined())?;
        } else if isArray(value) {
            let v = value.get::<Array<Value>>();
            if v.len() == 0 {
                self.cleanChildren(parent, current, marker, &Value::undefined())?;
            } else if isArray(current) {
                let c = current.get::<Array<Value>>();
                if c.len() == 0 {
                    self.appendNodes(parent, &v, marker)?;
                } else {
                    self.reconcileArrays(parent, &c, &v)?;
                }
            } else if isNullish(current) {
                self.appendNodes(parent, &v, &Value::undefined())?;
            } else {
                // (multi && current) || [getFirstChild(parent)] (a multi insert's current is always an array)
                let a = if multi && current.truthy() && isArray(current) { current.get::<Array<Value>>() } else { arrayOf([self.getFirstChild(parent)?]) };
                self.reconcileArrays(parent, &a, &v)?;
            }
        } else {
            if isArray(current) {
                self.cleanChildren(parent, current, &(if multi { marker.clone() } else { Value::null() }), value)?;
            } else if isNullish(current) || !self.getFirstChild(parent)?.truthy() {
                self.insertNode(parent, value, &Value::undefined())?;
            } else {
                self.replaceNode(parent, value, &self.getFirstChild(parent)?)?;
            }
        }
        Ok(())
    }

    fn normalize(&self, value: Value, multi: bool, doNotUnwrap: bool) -> R<Value> {
        let mut value = flatten(value, Some(FlattenOptions { skipNonRendered: true, doNotUnwrap }))?;
        if doNotUnwrap && isFunction(&value) { return Ok(value) }
        if multi && !isArray(&value) {
            value = Value::new(arrayOf([if !isNullish(&value) { value } else { Value::with_eq(String::new()) }]));
        }
        // An empty region keeps a sentinel: with a `null` marker it is the only thing holding the region's slot among
        // its siblings (#4274).
        else if multi && length(&value) == Some(0) {
            value = Value::new(arrayOf([self.createSentinel()?]));
        }
        if isArray(&value) {
            let a = value.get::<Array<Value>>();
            for i in 0..a.len() {
                let item = at(&a, i as isize);
                let t = typeOf(&item);
                if t == "string" || t == "number" { a.set(i, self.createTextNode(&toText(&item))?) }
            }
        }
        Ok(value)
    }

    fn reconcileArrays(&self, parentNode: &Value, a: &Array<Value>, b: &Array<Value>) -> R<()> {
        let bLength = b.len() as isize;
        let mut aEnd = a.len() as isize;
        let mut bEnd = bLength;
        let mut aStart: isize = 0;
        let mut bStart: isize = 0;
        let after = self.getNextSibling(&at(a, aEnd - 1))?;
        let mut map: Option<Map<Value, i64>> = None;

        // `a[]` can name a node that replace/swap already took out of this parent. Prefix/suffix must not treat those
        // as still-live common ends — same drop as the DOM reconcile (#574).
        let isLive = |n: &Value| -> R<bool> { Ok(n.truthy() && self.getParentNode(n)?.strict_eq(parentNode)) };

        while aStart < aEnd || bStart < bEnd {
            // common prefix
            if at(a, aStart).strict_eq(&at(b, bStart)) && isLive(&at(a, aStart))? {
                aStart += 1;
                bStart += 1;
                continue;
            }
            // common suffix
            while at(a, aEnd - 1).strict_eq(&at(b, bEnd - 1)) && isLive(&at(a, aEnd - 1))? {
                aEnd -= 1;
                bEnd -= 1;
            }
            // append
            if aEnd == aStart {
                let node = if bEnd < bLength {
                    if bStart != 0 { self.getNextSibling(&at(b, bStart - 1))? } else { at(b, bEnd - bStart) }
                } else {
                    after.clone()
                };

                while bStart < bEnd {
                    self.insertNode(parentNode, &at(b, bStart), &node)?;
                    bStart += 1;
                }
                // remove
            } else if bEnd == bStart {
                while aStart < aEnd {
                    if !map.as_ref().is_some_and(|m| m.has(&at(a, aStart))) { self.removeNode(parentNode, &at(a, aStart))? }
                    aStart += 1;
                }
                // swap backward — symmetric end-swap detected. Walk inward with a single stable front anchor
                // (a[aStart]); each move targets the same host position and avoids cross-anchored inserts on
                // reorder-heavy patterns.
            } else if at(a, aStart).strict_eq(&at(b, bEnd - 1)) && at(b, bStart).strict_eq(&at(a, aEnd - 1)) {
                let anchor = at(a, aStart);
                loop {
                    aEnd -= 1;
                    self.insertNode(parentNode, &at(a, aEnd), &anchor)?;
                    bStart += 1;
                    if aStart >= aEnd - 1 || bStart >= bEnd { break }
                    if !(at(a, aStart).strict_eq(&at(b, bEnd - 1)) && at(b, bStart).strict_eq(&at(a, aEnd - 1))) { break }
                }
                // fallback to map
            } else {
                if map.is_none() {
                    let m = Map::new();
                    let mut i = bStart;

                    while i < bEnd {
                        m.set(at(b, i), i as i64);
                        i += 1;
                    }
                    map = Some(m);
                }
                let m = map.as_ref().unwrap();

                let index = m.get(&at(a, aStart));
                if let Some(index) = index {
                    let index = index as isize;
                    if bStart < index && index < bEnd {
                        let mut i = aStart;
                        let mut sequence: isize = 1;

                        loop {
                            i += 1;
                            if !(i < aEnd && i < bEnd) { break }
                            match m.get(&at(a, i)) {
                                Some(t) if t as isize == index + sequence => {}
                                _ => break,
                            }
                            sequence += 1;
                        }

                        if sequence > index - bStart {
                            let node = at(a, aStart);
                            while bStart < index {
                                self.insertNode(parentNode, &at(b, bStart), &node)?;
                                bStart += 1;
                            }
                        } else {
                            self.replaceNode(parentNode, &at(b, bStart), &at(a, aStart))?;
                            bStart += 1;
                            aStart += 1;
                        }
                    } else {
                        aStart += 1;
                    }
                } else {
                    self.removeNode(parentNode, &at(a, aStart))?;
                    aStart += 1;
                }
            }
        }
        Ok(())
    }

    /// (`replacement`: `undefined` when absent)
    fn cleanChildren(&self, parent: &Value, current: &Value, marker: &Value, replacement: &Value) -> R<()> {
        if marker.is_undefined() {
            loop {
                let removed = self.getFirstChild(parent)?;
                if !removed.truthy() { break }
                self.removeNode(parent, &removed)?;
            }
            if replacement.truthy() { self.insertNode(parent, replacement, &Value::undefined())? }
            return Ok(()); // ("")
        }
        if length(current).is_some_and(|n| n > 0) {
            let current = current.get::<Array<Value>>();
            let mut inserted = false;
            for i in (0..current.len() as isize).rev() {
                let el = at(&current, i);
                if !replacement.strict_eq(&el) {
                    let isParent = self.getParentNode(&el)?.strict_eq(parent);
                    if replacement.truthy() && !inserted && i == 0 {
                        if isParent { self.replaceNode(parent, replacement, &el)? } else { self.insertNode(parent, replacement, marker)? }
                    } else if isParent {
                        self.removeNode(parent, &el)?;
                    }
                } else {
                    inserted = true;
                }
            }
        } else if replacement.truthy() {
            self.insertNode(parent, replacement, marker)?;
        }
        Ok(())
    }

    fn appendNodes(&self, parent: &Value, array: &Array<Value>, marker: &Value) -> R<()> {
        for i in 0..array.len() { self.insertNode(parent, &at(array, i as isize), marker)? }
        Ok(())
    }

    fn replaceNode(&self, parent: &Value, newNode: &Value, oldNode: &Value) -> R<()> {
        self.insertNode(parent, newNode, oldNode)?;
        self.removeNode(parent, oldNode)
    }

    fn collectNodes(&self, value: &Value, nodes: &Array<Value>) {
        if isArray(value) {
            let a = value.get::<Array<Value>>();
            for i in 0..a.len() { self.collectNodes(&at(&a, i as isize), nodes) }
        } else if !isNullish(value) && typeOf(value) != "string" && typeOf(value) != "number" {
            nodes.push(value.clone());
        }
    }

    fn collectMounted(&self, parent: &Value, value: &Value) -> R<Array<Value>> {
        let nodes = Array::new();
        self.collectNodes(value, &nodes);
        if nodes.len() == 0 && (typeOf(value) == "string" || typeOf(value) == "number") {
            let node = self.getFirstChild(parent)?;
            if node.truthy() { nodes.push(node) }
        }
        Ok(nodes)
    }

    fn defaultCleanupNodes(&self, parent: &Value, nodes: &Array<Value>) -> R<()> {
        for i in 0..nodes.len() {
            let node = at(nodes, i as isize);
            if self.getParentNode(&node)?.strict_eq(parent) { self.removeNode(parent, &node)? }
        }
        Ok(())
    }

    // Same contract as @solidjs/web's spread (#3388, #3419), minus the DOM specifics: at most TWO reactive nodes per
    // element, one when nothing flows through `children`.
    //
    // - The children `insert` stays separate. It OWNS the child subtree — components, memos and effects created while
    //   the children getter runs are disposed when it reruns — so folding it into the props effect would tear the
    //   children down and rebuild them on every prop change. A plain object whose `children` is a data property
    //   inserts the value directly, with no effect at all; a getter keeps the tracking scope.
    // - `ref` FOLDS into the props effect: collected with the other props and applied in the commit half only when
    //   its identity changed. `ref()` runs the callback untracked with NO owner, so anything a ref creates survives
    //   the effect rerunning.
    //
    // Sources. A single source is an object, a mergeProps() proxy or a bare accessor; an accessor resolves inside each
    // tracking scope, so a lone reactive spread needs no merge and no memo. An ARRAY of sources is the union of their
    // keys, later sources winning per key — only the winning source's value is read, so a shadowed getter never runs
    // — with function sources called inline, once per run. Nullish sources are empty.
    //
    // A caller-supplied name is shared by the child insertion and the props effect (#3063); without one, each gets its
    // own stable dev fallback.
    /// `spread(node, props, skipChildren?, options?)`: `props` is an object, a function (a thunk) returning one, an
    /// `Array` of those (nullish entries allowed), or nullish. Returns `prevProps`.
    pub fn spread(&self, node: &Value, props: Value, skipChildren: bool, options: Option<&RendererEffectOptions>) -> R<Object> {
        let prevProps = Object::new();
        let sp = Obj::new(Spread { r: self.clone(), node: node.clone(), props: props.clone(), prevProps: prevProps.clone() });
        // const apply = newProps => { ... } (`spreadApply`)
        let apply: EffectFunction = Func::traced(sp.clone(), |s: &Obj<Spread>, newProps: Value, _prev: Value| {
            s.r.spreadApply(&s.node, &s.prevProps, &objectOf(&newProps)?)?;
            Ok(None)
        });
        let childrenOptions = || named(options, "renderer spread children");
        if isArray(&props) {
            if !skipChildren {
                self.insert(
                    node,
                    Value::new::<Accessor>(Func::traced(sp.clone(), |s: &Obj<Spread>| {
                        let props = s.props.get::<Array<Value>>();
                        for i in (0..props.len() as isize).rev() {
                            let src = s.r.resolveSource(&at(&props, i))?;
                            if !isNullish(&src) && s.r.entryHas(&src, "children")? { return s.r.childIn(s.r.entryGet(&src, "children")?) }
                        }
                        Ok(Value::undefined())
                    })),
                    Value::undefined(),
                    Value::undefined(),
                    childrenOptions().as_ref(),
                )?;
            }
            effect(
                Func::traced(sp.clone(), |s: &Obj<Spread>, _prev: Option<Value>| {
                    Ok(s.r.collectSources(&Object::new(), &s.props.get::<Array<Value>>(), None)?.to_value())
                }),
                apply,
                named(options, "renderer spread props").as_ref(),
            )?;
            return Ok(prevProps);
        }
        if !skipChildren {
            if !isFunction(&props) && !isNullish(&props) && hasStaticKeys(&objectOf(&props)?)? {
                // A plain object's key set can't change reactively — nor can a merge/omit view's over plain objects, and
                // its descriptor trap tells the truth about the owning leaf: no `children` key means nothing to
                // insert, a data property inserts its value with no effect, only a getter needs the tracking scope.
                let desc = objectOf(&props)?.get_own_property_descriptor(&key("children"))?;
                if let Some(desc) = desc {
                    if desc.get.as_ref().map_or(true, |g| g.is_undefined()) {
                        self.insert(node, self.childIn(desc.value.unwrap_or_default())?, Value::undefined(), Value::undefined(), childrenOptions().as_ref())?;
                    } else {
                        self.insert(
                            node,
                            Value::new::<Accessor>(Func::traced(sp.clone(), |s: &Obj<Spread>| {
                                s.r.childIn(objectOf(&s.props)?.get(&key("children"))?)
                            })),
                            Value::undefined(),
                            Value::undefined(),
                            childrenOptions().as_ref(),
                        )?;
                    }
                }
            } else {
                self.insert(
                    node,
                    Value::new::<Accessor>(Func::traced(sp.clone(), |s: &Obj<Spread>| {
                        let src = s.r.resolveSource(&s.props)?;
                        if !isNullish(&src) { s.r.childIn(s.r.entryGet(&src, "children")?) } else { Ok(Value::undefined()) }
                    })),
                    Value::undefined(),
                    Value::undefined(),
                    childrenOptions().as_ref(),
                )?;
            }
        }
        effect(
            Func::traced(sp.clone(), |s: &Obj<Spread>, _prev: Option<Value>| {
                let r = &s.r;
                let src = r.resolveSource(&s.props)?;
                let newProps = Object::new();
                // A merge() proxy is read through its sources and an omit() proxy through its view record, never
                // through their traps; a view over plain objects through its resolved table, one read per key on
                // every rerun (see @solidjs/web).
                let table = resolvedTable(&src)?;
                if let Some(table) = table {
                    for (prop, leaf) in entries(&table) {
                        if prop.is_symbol() || isKey(&prop, "children") { continue }
                        newProps.set(&prop, leaf.get(&prop)?)?;
                    }
                    return Ok(newProps.to_value());
                }
                if !isNullish(&src) {
                    let view = viewOf(&src)?;
                    match view {
                        Some(ViewRecord::Omit(view)) => r.collectProps(&newProps, &Value::keyed(view), SOURCE_OMIT, None, None, 0)?,
                        Some(ViewRecord::Merge(view)) => { r.collectSources(&newProps, &view.sources, Some(&view.kinds))?; }
                        None => {
                            let kind = if objectOf(&src)?.has(&PROXY_KEY())? { SOURCE_PROXY } else { SOURCE_PLAIN };
                            r.collectProps(&newProps, &src, kind, None, None, 0)?
                        }
                    }
                }
                Ok(newProps.to_value())
            }),
            apply,
            named(options, "renderer spread props").as_ref(),
        )?;
        Ok(prevProps)
    }

    /// spread's `apply`: the commit half of its props effect
    fn spreadApply(&self, node: &Value, prevProps: &Object, newProps: &Object) -> R<()> {
        for prop in prevProps.keys()? {
            if newProps.has(&prop)? { continue }
            let name = prop.as_str().unwrap_or_default();
            if name != "ref" { self.setProperty(node, &name, &Value::undefined(), &prevProps.get(&prop)?)? }
            prevProps.delete(&prop)?;
        }
        for prop in newProps.keys()? {
            let value = newProps.get(&prop)?;
            if value.strict_eq(&prevProps.get(&prop)?) { continue }
            let name = prop.as_str().unwrap_or_default();
            if name == "ref" {
                if isFunction(&value) || isAnyArray(&value) {
                    let v = value.clone();
                    self.r#ref(&Func::from_rc(Rc::new(move || Ok(v.clone())) as Rc<dyn Fn() -> R<Value>>), node)?;
                }
            } else {
                self.setProperty(node, &name, &value, &prevProps.get(&prop)?)?;
            }
            prevProps.set(&prop, value)?;
        }
        Ok(())
    }

    fn resolveSource(&self, s: &Value) -> R<Value> { if isFunction(s) { callFunction(s) } else { Ok(s.clone()) } }

    // `key in s` / `s[key]` for one resolved, non-null spread source: an omit() proxy answers from its view record,
    // anything else as itself.
    fn entryHas(&self, s: &Value, k: &str) -> R<bool> {
        let view = viewOf(s)?;
        if let Some(ViewRecord::Omit(view)) = view { sourceHas(&Value::keyed(view), SOURCE_OMIT, &key(k)) } else { objectOf(s)?.has(&key(k)) }
    }
    fn entryGet(&self, s: &Value, k: &str) -> R<Value> {
        let view = viewOf(s)?;
        if let Some(ViewRecord::Omit(view)) = view { sourceGet(&Value::keyed(view), SOURCE_OMIT, &key(k)) } else { objectOf(s)?.get(&key(k)) }
    }

    // Layered sources into `out`. Every function source is resolved once, up front, a merge() proxy among them
    // contributes its flattened sources in place — each entry with its KIND, so the per-key walk asks nothing of a
    // proxy but the read; keys are then collected left-to-right (Object.assign order), and a key any LATER source has
    // is skipped unread. `sourceHas` is merge()'s own resolution test, so a proxy source answers through its `has`
    // trap and an omit view from its filter.
    fn collectSources(&self, out: &Object, sources: &Array<Value>, kinds: Option<&Array<SourceKind>>) -> R<Object> {
        let resolved: Array<Value> = Array::new();
        let resolvedKinds: Array<SourceKind> = Array::new();
        for i in 0..sources.len() {
            self.pushEntry(&resolved, &resolvedKinds, at(sources, i as isize), match kinds { Some(k) => k.get(i).unwrap_or_default(), None => SOURCE_MEMO })?;
        }
        for i in 0..resolved.len() {
            self.collectProps(out, &at(&resolved, i as isize), resolvedKinds.get(i).unwrap_or_default(), Some(&resolved), Some(&resolvedKinds), i + 1)?;
        }
        Ok(out.clone())
    }

    // One source into the resolved entry lists (see @solidjs/web).
    fn pushEntry(&self, resolved: &Array<Value>, kinds: &Array<SourceKind>, s: Value, kind: SourceKind) -> R<()> {
        if kind != SOURCE_MEMO {
            resolved.push(s);
            kinds.push(kind);
            return Ok(());
        }
        let s = self.resolveSource(&s)?;
        if isNullish(&s) { return Ok(()) }
        let view = viewOf(&s)?;
        match view {
            Some(ViewRecord::Omit(view)) => {
                resolved.push(Value::keyed(view));
                kinds.push(SOURCE_OMIT);
            }
            Some(ViewRecord::Merge(view)) => {
                let (f, k) = (&view.sources, &view.kinds);
                for j in 0..f.len() { self.pushEntry(resolved, kinds, at(f, j as isize), k.get(j).unwrap_or_default())? }
            }
            None => {
                let kind = if objectOf(&s)?.has(&PROXY_KEY())? { SOURCE_PROXY } else { SOURCE_PLAIN };
                resolved.push(s);
                kinds.push(kind);
            }
        }
        Ok(())
    }

    // One layer of a spread source into `out`: own string keys (one `ownKeys` trap for a renderer's proxy props, no
    // descriptor trap per key), `children` excluded (it has its own insert), `ref` carried through for the commit
    // half. With `later` (the sources after this one, from index `from`), a key one of them defines is shadowed and
    // never read here.
    fn collectProps(&self, out: &Object, s: &Value, kind: SourceKind, later: Option<&Array<Value>>, laterKinds: Option<&Array<SourceKind>>, from: usize) -> R<()> {
        let keys = sourceKeys(s, kind)?;
        'outer: for i in 0..keys.len() {
            let prop = &keys[i];
            if prop.is_symbol() || isKey(prop, "children") { continue }
            if let Some(later) = later {
                for j in from..later.len() {
                    if sourceHas(&at(later, j as isize), laterKinds.and_then(|k| k.get(j)).unwrap_or_default(), prop)? { continue 'outer }
                }
            }
            out.set(prop, sourceGet(s, kind, prop)?)?;
        }
        Ok(())
    }

    /// `applyRef(r, element)`: `r` a ref function, or an array of them (nested, with falsy holes)
    pub fn applyRef(&self, r: &Value, element: &Value) -> R<()> {
        if isAnyArray(r) {
            let mut flat = vec![];
            flatInfinity(r, &mut flat)?;
            for f in flat { if f.truthy() { callWith(&f, element)? } }
            Ok(())
        } else {
            callWith(r, element)
        }
    }

    /// `ref(fn, element)`
    pub fn r#ref(&self, f: &Accessor, element: &Value) -> R<()> {
        let resolved = untrack(|| f(), None)?;
        // Always through `runRefCallback` (#4761, #4767): see `@solidjs/web` `ref`.
        runRefCallback(|| self.applyRef(&resolved, element))
    }

    /// `cleanupNodes || defaultCleanupNodes`
    fn cleanup(&self, parent: &Value, nodes: &Array<Value>) -> R<()> {
        match &self.o().cleanupNodes { Some(f) => f(parent, nodes), None => self.defaultCleanupNodes(parent, nodes) }
    }

    // ---- the returned object's own members

    /// `render(code, element)`: mounts what `code()` returns into `element` under a root; the returned function
    /// disposes the root and removes what was mounted (natively a root must be disposed: call it)
    pub fn render(&self, code: &Accessor, element: &Value) -> R<Disposable> { self.render_with(code, element, None, Value::undefined()) }

    /// EDGE (hydration; Solid's universal renderer has none): `render` under a root with `id` (`Some("")` gives every
    /// owner below a stable id, `getNextChildId`, the same on the server and the client), and with `initial` as what
    /// `element` already holds (an array of its nodes: the server's, adopted instead of replaced)
    pub fn render_with(&self, code: &Accessor, element: &Value, id: Option<String>, initial: Value) -> R<Disposable> {
        // let disposer, disposed = false, mounted = [];
        let state = Obj::new(Render {
            r: self.clone(), element: element.clone(), disposer: Slot::new(None), disposed: Cell::new(false), mounted: Slot::new(Array::new()),
        });
        let r = (|| -> R<()> {
            root(|dispose| {
                state.disposer.set(Some(Func::from_rc(dispose)));
                // Accessor wrap: a concrete node would short-circuit insert and skip `schedule`. Evaluate `code()`
                // once; the accessor is stable.
                let tree = code()?;
                let mut renderOptions = RendererEffectOptions {
                    schedule: true,
                    onUpdate: Some(Func::traced(state.clone(), |s: &Obj<Render>, value: &Value| {
                        s.mounted.set(s.r.collectMounted(&s.element, value)?);
                        Ok(())
                    })),
                    ..Default::default()
                };
                if cfg!(feature = "dev") { renderOptions.name = Some("renderer render".into()) }
                self.insert(element, Value::new::<Accessor>(Func::traced(tree, |t: &Value| Ok(t.clone()))), Value::undefined(), initial, Some(&renderOptions))
            }, id, false)?;
            // Drain the queued mount so the no-async path is attached by return. Uncaught top-level async holds the
            // initial commit on the active transition and attaches atomically once it settles — same as
            // `@solidjs/web`'s `render`.
            flush()
        })();
        if let Err(err) = r {
            if let Some(disposer) = state.disposer.get() { disposer()? }
            self.cleanup(element, &state.mounted.get())?;
            return Err(err);
        }
        Ok(Func::traced(state, |s: &Obj<Render>| {
            if s.disposed.get() { return Ok(()) }
            s.disposed.set(true);
            if let Some(disposer) = s.disposer.get() { disposer()? }
            s.r.cleanup(&s.element, &s.mounted.get())?;
            s.mounted.set(Array::new());
            Ok(())
        }))
    }

    pub fn effect(&self, f: ComputeFunction, effectFn: EffectFunction, options: Option<&RendererEffectOptions>) -> R<()> { effect(f, effectFn, options) }
    pub fn memo(&self, f: &Accessor, equal: bool) -> R<Value> { memo(f, equal) }
    pub fn createComponent(&self, Comp: &crate::component::Component, props: Value) -> R<Value> { crate::component::createComponent(Comp, props) }
    pub fn setProp(&self, node: &Value, name: &str, value: Value, prev: &Value) -> R<Value> {
        self.setProperty(node, name, &value, prev)?;
        Ok(value)
    }
    pub fn mergeProps(&self, sources: &[PropsSource]) -> R<Value> { mergeProps(sources) }
}

// ---- what the cycle collector follows (natively)
#[cfg(not(limonite))]
mod trace {
    use super::*;
    use gcmodule::{Trace, Tracer};
    impl Trace for RendererOptions {
        fn trace(&self, t: &mut Tracer) {
            self.createElement.trace(t); self.createTextNode.trace(t); self.createSentinel.trace(t); self.replaceText.trace(t);
            self.isTextNode.trace(t); self.setProperty.trace(t); self.insertNode.trace(t); self.removeNode.trace(t);
            self.cleanupNodes.trace(t); self.getParentNode.trace(t); self.getFirstChild.trace(t); self.getNextSibling.trace(t);
        }
        fn is_type_tracked() -> bool { true }
    }
    impl Trace for RendererState {
        fn trace(&self, t: &mut Tracer) { self.options.trace(t); self.childIn.trace(t) }
        fn is_type_tracked() -> bool { true }
    }
    impl Trace for Renderer {
        fn trace(&self, t: &mut Tracer) { self.0.trace(t) }
        fn is_type_tracked() -> bool { true }
    }
    impl Trace for RendererEffectOptions {
        fn trace(&self, t: &mut Tracer) { self.onUpdate.trace(t) }
        fn is_type_tracked() -> bool { true }
    }
    impl Trace for Insert {
        fn trace(&self, t: &mut Tracer) {
            self.r.trace(t); self.parent.trace(t); self.accessor.trace(t); self.marker.trace(t); self.options.trace(t);
            self.effectOptions.trace(t); self.onUpdate.trace(t); self.current.trace(t);
        }
        fn is_type_tracked() -> bool { true }
    }
    impl Trace for Spread {
        fn trace(&self, t: &mut Tracer) { self.r.trace(t); self.node.trace(t); self.props.trace(t); self.prevProps.trace(t) }
        fn is_type_tracked() -> bool { true }
    }
    impl Trace for Render {
        fn trace(&self, t: &mut Tracer) { self.r.trace(t); self.element.trace(t); self.disposer.trace(t); self.mounted.trace(t) }
        fn is_type_tracked() -> bool { true }
    }
}
