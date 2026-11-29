//! Port of `src/map.ts`: `mapArray` and `repeat`, the list helpers under `<For>` and `<Repeat>`.
//!
//! JS shapes: a list is an `Array<Value>` in a `Value` (anything else falsy reads as `[]`); the mapped result is an
//! `Array<Value>` in a `Value`, the same `Value` while the mapped array keeps its identity. An index is a JS number,
//! `Value::with_eq(i as f64)`; an accessor passed to a mapper is a `Value` holding a `SourceAccessor`.
#![allow(dead_code)]
use crate::core::constants::*;
use crate::core::core::{computed, runWithOwner, setSignal, setStrictRead, signal};
use crate::signals::{accessor, Accessor, SourceAccessor};
use crate::core::error::JsError;
use crate::core::owner::{createOwner, disposeRootSelf, getOwner};
use crate::core::types::{ComputeFn, NodeOptions, WriteArg, N};
use crate::core::R;
use port::{Array, Func, Map, Obj, Slot, Thrown, Trace, Value};
use std::cell::Cell;
use std::rc::Rc;

/// `Maybe<T> = T | void | null | undefined | false`: a list `Value` that may be falsy (read as `[]`)
pub type Maybe = Value;

/// The mapping function. Its arity is part of the contract (`map.length > 1`: index accessors are made), so it is
/// said by the variant. In keyed mode (the default) the arguments are `(item, index accessor)`; with
/// `keyed: false`, `(item accessor, index number)`; with a key function, `(item accessor, index accessor)`.
#[derive(Clone)]
pub enum MapFn {
    /// `(value) => MappedItem`
    One(Func<dyn Fn(Value) -> R<Value>>),
    /// `(value, index) => MappedItem`
    Two(Func<dyn Fn(Value, Value) -> R<Value>>),
}
impl MapFn {
    /// `map(value, index)`: a one-argument function ignores the index, as JS's does
    fn call(&self, value: Value, index: Value) -> R<Value> {
        match self { MapFn::One(f) => f(value), MapFn::Two(f) => f(value, index) }
    }
}

/// `keyed?: boolean | ((item) => any)`
#[derive(Clone, Default)]
pub enum Keyed {
    /// `undefined` or `true`: rows keyed by identity (`===`)
    #[default]
    Identity,
    /// `false`: index-only mapping
    Index,
    /// `(item) => key`
    By(Func<dyn Fn(Value) -> R<Value>>),
}

/// `options?: { keyed?, fallback?, name? }`
#[derive(Clone, Default)]
pub struct MapArrayOptions {
    pub keyed: Keyed,
    pub fallback: Option<Accessor>,
    pub name: Option<String>,
}

/// `options?: { from?, fallback?, name? }`
#[derive(Clone, Default)]
pub struct RepeatOptions {
    pub from: Option<Accessor>,
    pub fallback: Option<Accessor>,
    pub name: Option<String>,
}

type KeyFn = Func<dyn Fn(Value) -> R<Value>>;

// ---- small helpers for JS array reads

/// `arr[i]`: a hole or an index past the end reads as `undefined`
fn at(a: &Array<Value>, i: isize) -> Value { if i < 0 { Value::undefined() } else { a.get(i as usize).unwrap_or_else(Value::undefined) } }
/// `new Array(n)`: `n` holes
fn newArr<T: Clone + Trace>(n: usize) -> Array<T> { let a = Array::new(); a.set_length(n); a }
/// `dst[di] = src[si]`, a hole copied as a hole
fn copyAt<T: Clone + Trace>(dst: &Array<T>, di: isize, src: &Array<T>, si: isize) {
    match if si < 0 { None } else { src.get(si as usize) } { Some(v) => dst.set(di as usize, v), None => dst.clear_at(di as usize) }
}
/// `arr.slice(start, end)`, holes kept
fn slice<T: Clone + Trace>(a: &Array<T>, start: usize, end: usize) -> Array<T> {
    let out = Array::new();
    let end = end.min(a.len());
    if end > start {
        out.set_length(end - start);
        for i in start..end { if let Some(v) = a.get(i) { out.set(i - start, v) } }
    }
    out
}
/// `arr.indexOf(x, from)`: `===`, holes skipped; -1 when absent
fn indexOfFrom(a: &Array<Value>, x: &Value, from: isize) -> isize {
    let mut k = from.max(0) as usize;
    while k < a.len() {
        if let Some(v) = a.get(k) { if v.strict_eq(x) { return k as isize } }
        k += 1;
    }
    -1
}
/// a list value as an array: `list || []`
fn listOf(v: &Value) -> Array<Value> { if v.is::<Array<Value>>() { v.get::<Array<Value>>() } else { Array::new() } }
/// a JS number for an index
fn num(i: isize) -> Value { Value::with_eq(i as f64) }
/// `Number(v)` for the numbers a `Value` can hold; `NaN` for anything else (`undefined`, `null`, `false`, ...)
fn toNumber(v: &Value) -> f64 { v.to_number() }
fn node(a: &Array<N>, i: isize) -> N { a.get(i as usize).expect("map.rs: a live row's node") }
/// `key ? key(item) : item`
fn keyOf(key: &Option<KeyFn>, item: Value) -> R<Value> { match key { Some(k) => k(item), None => Ok(item) } }

/// Reactively maps an array, reusing the previously-mapped value for unchanged items. The callback shape follows
/// the keying mode (see [`MapFn`]). The helper under `<For>`. `options.keyed`: identity (default), `false`
/// (index-only), or a key function; `options.fallback`: shown when the list is empty.
pub fn mapArray(list: Accessor, map: MapFn, options: Option<MapArrayOptions>) -> R<SourceAccessor> {
    let options = options.unwrap_or_default();
    let keyFn = match &options.keyed { Keyed::By(f) => Some(f.clone()), _ => None };
    let keyedFalse = matches!(options.keyed, Keyed::Index);
    let indexes = matches!(map, MapFn::Two(_));
    let wrappedMap = match (&options.name, cfg!(feature = "dev")) {
        (Some(name), true) if !name.is_empty() => {
            let name = name.clone();
            // `(...args) => { setStrictRead(name); try { return map(...args) } finally { setStrictRead(false) } }`
            match map.clone() {
                MapFn::One(f) => MapFn::One(Func::from_rc(Rc::new(move |v: Value| {
                    setStrictRead(Some(name.clone()), None);
                    let r = f(v);
                    setStrictRead(None, None);
                    r
                }) as Rc<dyn Fn(Value) -> R<Value>>)),
                MapFn::Two(f) => MapFn::Two(Func::from_rc(Rc::new(move |v: Value, i: Value| {
                    setStrictRead(Some(name.clone()), None);
                    let r = f(v, i);
                    setStrictRead(None, None);
                    r
                }) as Rc<dyn Fn(Value, Value) -> R<Value>>)),
            }
        }
        _ => map,
    };
    let data = Obj::new(MapData {
        _owner: createOwner(None, false)?,
        _len: Cell::new(0),
        _list: list,
        _items: Slot::new(Array::new()),
        _map: wrappedMap,
        _mappings: Slot::new(Value::new(Array::<Value>::new())),
        _nodes: Slot::new(Array::new()),
        _rows: Slot::new(if keyFn.is_some() || keyedFalse { Some(Array::new()) } else { None }),
        _key: keyFn,
        _indexes: Slot::new(if indexes && !keyedFalse { Some(Array::new()) } else { None }),
        _byIndex: keyedFalse,
        _fallback: options.fallback,
    });
    // OBSERVE: `{ name: options.name }` for the node.
    // (traced: the computed holds this closure and the closure the list's state; natively a cycle through it is
    // freed only if the collector sees that edge)
    let f: ComputeFn = Func::traced(data.clone(), |d: &Obj<MapData>, _prev: Option<Value>| updateKeyedMap(d));
    let node = computed(f, None)?;
    node._config.set(node._config.get() & !CONFIG_AUTO_DISPOSE);
    Ok(accessor(node))
}

/// `const pureOptions = { ownedWrite: true }`
fn pureOptions() -> NodeOptions { NodeOptions { ownedWrite: true, ..NodeOptions::default() } }

// Exception safety (#2903): a map callback can throw NotReadyError mid-pass (async read), and the computed re-runs
// the whole pass after settle. Every pass therefore STAGES its work — new rows are created into temp arrays and
// removals are deferred — and commits to `this` only after every mapper succeeded. An aborted pass disposes just the
// owners it created and leaves `_items`/`_mappings`/`_nodes`/`_rows`/`_indexes`/`_len` exactly as they were, so the
// retry diffs against uncorrupted state. Consequence of the strong-abort ordering: removed rows now dispose AFTER the
// pass's new rows are created (you cannot destroy state before knowing the pass will land).

// SMALL-MOVE fast path: rotates, swaps, small displacements and removals leave a keyed window that is the old window
// SHIFTED, with 32-or-fewer genuinely displaced identities. Scoped to the PLAIN identity-keyed mode (no row signals,
// no index accessors). PHASE 1 (scan): a two-pointer walk records ALIGNED RUNS, realigning at boundaries with bounded
// lookahead; a compare BUDGET bails hopeless shapes (reverse, shuffle). PHASE 2 (commit, success only): slice() the
// live arrays (the fresh-identity contract downstream change propagation relies on), copy only shifted runs, patch
// displaced pairs, dispose leftover sources. Unmatched destinations (replacements, insertions) bail with nothing
// staged.
port::thread_local! {
    /// Dev-only engagement counter (tests prove the fast path actually ran).
    static smallMoveHits: Cell<u32> = const { Cell::new(0) };
}
/// @internal
pub fn __smallMoveHits() -> u32 { smallMoveHits.with(|c| c.get()) }

fn trySmallMove(data: &Obj<MapData>, newItems: &Array<Value>, newLen: usize, start: isize) -> R<bool> {
    let oldItems = data._items.get();
    let oldEnd = data._len.get() as isize - 1;
    let newLen_ = newLen as isize;
    let srcPos: Array<isize> = Array::new();
    let dstPos: Array<isize> = Array::new();
    let runs: Array<isize> = Array::new(); // flat triples: oldStart, newStart, length
    let mut budget: isize = 256;
    let mut i = start;
    let mut j = start;
    while i <= oldEnd && j <= newLen_ - 1 {
        let oldItem = at(&oldItems, i);
        let newItem = at(newItems, j);
        if oldItem.strict_eq(&newItem) {
            let from = i;
            loop {
                j += 1;
                i += 1;
                if !(i <= oldEnd && j < newLen_ && at(&oldItems, i).strict_eq(&at(newItems, j))) { break }
            }
            runs.push(from);
            runs.push(j - i + from);
            runs.push(i - from);
            continue;
        }
        // Bounded realignment lookahead, shorter distance wins.
        let mut del: isize = -1;
        let mut lim = (32 - srcPos.len() as isize).min(oldEnd - i).min(budget);
        let mut a = 1;
        while a <= lim {
            if at(&oldItems, i + a).strict_eq(&newItem) { del = a; break }
            a += 1;
        }
        budget -= if del == -1 { lim } else { del };
        let mut ins: isize = -1;
        lim = (32 - dstPos.len() as isize).min(newLen_ - 1 - j).min(budget);
        a = 1;
        while a <= lim {
            if at(newItems, j + a).strict_eq(&oldItem) { ins = a; break }
            a += 1;
        }
        budget -= if ins == -1 { lim } else { ins };
        if del != -1 && (ins == -1 || del <= ins) {
            while del > 0 { del -= 1; srcPos.push(i); i += 1 }
            continue;
        }
        if ins != -1 {
            while ins > 0 { ins -= 1; dstPos.push(j); j += 1 }
            continue;
        }
        if budget <= 0 || srcPos.len() == 32 || dstPos.len() == 32 { return Ok(false) }
        srcPos.push(i);
        i += 1;
        dstPos.push(j);
        j += 1;
    }
    while i <= oldEnd {
        if srcPos.len() == 32 { return Ok(false) }
        srcPos.push(i);
        i += 1;
    }
    while j <= newLen_ - 1 {
        if dstPos.len() == 32 { return Ok(false) }
        dstPos.push(j);
        j += 1;
    }
    commitSmallMove(data, newItems, newLen, start, &srcPos, &dstPos, &runs)
}

/// PHASE 2 of the small-move path, in its own function (a pass that only scans and bails compiles nothing but the
/// scan). Pairs displaced sources with destinations (an unmatched destination is a replacement/insertion → general
/// path), then commits: slice() the live arrays, copy shifted runs, patch displaced pairs, dispose leftovers.
fn commitSmallMove(data: &Obj<MapData>, newItems: &Array<Value>, newLen: usize, start: isize, srcPos: &Array<isize>,
    dstPos: &Array<isize>, runs: &Array<isize>) -> R<bool> {
    let oldItems = data._items.get();
    let ix = |a: &Array<isize>, k: usize| a.get(k).unwrap();
    let mut consumed: Option<Array<bool>> = None;
    if dstPos.len() != 0 {
        let c: Array<bool> = newArr(srcPos.len());
        for j in 0..dstPos.len() {
            let mut found: isize = -1;
            for i in 0..srcPos.len() {
                if c.get(i) != Some(true) && at(&oldItems, ix(srcPos, i)).strict_eq(&at(newItems, ix(dstPos, j))) {
                    found = i as isize;
                    break;
                }
            }
            if found == -1 { return Ok(false) }
            c.set(found as usize, true);
            dstPos.set(j, (ix(dstPos, j) << 6) | found); // pack pairing (found < 32)
        }
        consumed = Some(c);
    }
    // DUPLICATES: the general path pairs equal identities by OCCURRENCE ORDER (the chained index map). Displaced ↔
    // displaced pairing above is ascending on both sides, so it agrees; but an aligned run was matched by POSITION,
    // and if a displaced identity also occurs inside a run the two algorithms can hand different occurrences
    // different owners. Decline that case — general path. Every displaced identity is a `srcPos` item; any other one
    // in the window sits in a run.
    for i in 0..srcPos.len() {
        let item = at(&oldItems, ix(srcPos, i));
        // `indexOf` skips holes, which the scan above read as `undefined` rows.
        if item.is_undefined() { return Ok(false) }
        let mut j = start - 1;
        loop {
            j = indexOfFrom(&oldItems, &item, j + 1);
            if j == -1 { break }
            if !srcPos.includes(&j) { return Ok(false) }
        }
    }
    // PHASE 2: commit.
    if cfg!(feature = "dev") { smallMoveHits.with(|c| c.set(c.get() + 1)) }
    let oldMappings = data._mappings.get().get::<Array<Value>>();
    let oldNodes = data._nodes.get();
    let mappings = slice(&oldMappings, 0, newLen);
    let nodes = slice(&oldNodes, 0, newLen);
    let mut r = 0;
    while r < runs.len() {
        let ro = ix(runs, r);
        let rn = ix(runs, r + 1);
        if ro != rn {
            for a in 0..ix(runs, r + 2) {
                copyAt(&mappings, rn + a, &oldMappings, ro + a);
                copyAt(&nodes, rn + a, &oldNodes, ro + a);
            }
        }
        r += 3;
    }
    for j in 0..dstPos.len() {
        let p = ix(dstPos, j) >> 6;
        let q = ix(srcPos, (ix(dstPos, j) & 63) as usize);
        copyAt(&mappings, p, &oldMappings, q);
        copyAt(&nodes, p, &oldNodes, q);
    }
    data._mappings.set(Value::new(mappings));
    data._nodes.set(nodes);
    data._len.set(newLen);
    data._items.set(newItems.clone());
    // Dispose unmatched sources LAST (general-path ordering).
    for i in 0..srcPos.len() {
        if consumed.as_ref().is_none_or(|c| c.get(i) != Some(true)) { disposeRootSelf(&node(&oldNodes, ix(srcPos, i)), true)? }
    }
    Ok(true)
}

/// Stage a PURE REMOVAL without the key map: when the new window is the old window with items dropped, in order, a
/// two-pointer walk lands every survivor in the window stage with one key call per item and returns the leavers; a
/// shape that is not an ordered subsequence returns null with the node stage cleared, and the map path starts from
/// scratch. The stage arrays are scratch — nothing live is touched.
fn stageRemoval(data: &Obj<MapData>, newItems: &Array<Value>, start: isize, end: isize, newEnd: isize, temp: &Array<Value>,
    tempNodes: &Array<N>, rows: Option<&Array<N>>, indexes: Option<&Array<N>>) -> R<Option<Array<N>>> {
    let key = &data._key;
    let oldItems = data._items.get();
    let nodes = data._nodes.get();
    let mappings = data._mappings.get().get::<Array<Value>>();
    let removed: Array<N> = Array::new();
    let mut i = start;
    let mut j = start;
    while j <= newEnd {
        let nk = keyOf(key, at(newItems, j))?;
        while i <= end && !keyOf(key, at(&oldItems, i))?.strict_eq(&nk) {
            removed.push(node(&nodes, i));
            i += 1;
        }
        if i > end {
            // `tempNodes.fill(undefined)`
            for k in 0..tempNodes.len() { tempNodes.clear_at(k) }
            return Ok(None);
        }
        copyAt(temp, j, &mappings, i);
        tempNodes.set((j - start) as usize, node(&nodes, i));
        if let Some(rows) = rows { rows.set((j - start) as usize, node(&data._rows.get().unwrap(), i)) }
        if let Some(indexes) = indexes { indexes.set((j - start) as usize, node(&data._indexes.get().unwrap(), i)) }
        i += 1;
        j += 1;
    }
    while i <= end {
        removed.push(node(&nodes, i));
        i += 1;
    }
    Ok(Some(removed))
}

/// Land a staged window into the live bookkeeping arrays in place: shift the suffix by `dif` (a loop walked from the
/// side that never overwrites an unread slot), take the window from the stage, write survivors' row and index
/// signals.
fn commitWindow(data: &Obj<MapData>, newItems: &Array<Value>, newLen: usize, start: isize, end: isize, newEnd: isize,
    tempNodes: &Array<N>, rows: Option<&Array<N>>, indexes: Option<&Array<N>>) -> R<()> {
    let nodes = data._nodes.get();
    let liveRows = data._rows.get();
    let liveIndexes = data._indexes.get();
    let oldLen = data._len.get() as isize;
    let newLen_ = newLen as isize;
    let dif = newLen_ - oldLen;
    let (mut i, mut j);
    if dif > 0 {
        // Grow first: a store past the end from the top is a third slower than filling a pre-sized tail.
        nodes.set_length(newLen);
        if let Some(r) = &liveRows { r.set_length(newLen) }
        if let Some(x) = &liveIndexes { x.set_length(newLen) }
        i = oldLen - 1;
        j = newLen_ - 1;
        while i > end {
            copyAt(&nodes, j, &nodes, i);
            if let Some(r) = &liveRows { copyAt(r, j, r, i) }
            if let Some(x) = &liveIndexes { copyAt(x, j, x, i) }
            i -= 1;
            j -= 1;
        }
    } else if dif < 0 {
        i = end + 1;
        j = newEnd + 1;
        while i < oldLen {
            copyAt(&nodes, j, &nodes, i);
            if let Some(r) = &liveRows { copyAt(r, j, r, i) }
            if let Some(x) = &liveIndexes { copyAt(x, j, x, i) }
            i += 1;
            j += 1;
        }
        nodes.set_length(newLen);
        if let Some(r) = &liveRows { r.set_length(newLen) }
        if let Some(x) = &liveIndexes { x.set_length(newLen) }
    }
    j = start;
    while j <= newEnd {
        copyAt(&nodes, j, tempNodes, j - start);
        if let Some(lr) = &liveRows {
            let row = node(rows.unwrap(), j - start);
            lr.set(j as usize, row.clone());
            writeRow(&row, &at(newItems, j))?;
        }
        if let Some(li) = &liveIndexes {
            let x = node(indexes.unwrap(), j - start);
            li.set(j as usize, x.clone());
            setSignal(&x, WriteArg::Value(num(j)))?;
        }
        j += 1;
    }
    j = newEnd + 1;
    while j < newLen_ {
        if let Some(lr) = &liveRows { writeRow(&node(lr, j), &at(newItems, j))? }
        if let Some(li) = &liveIndexes { if dif != 0 { setSignal(&node(li, j), WriteArg::Value(num(j)))?; } }
        j += 1;
    }
    Ok(())
}

/// `(row._value === v && row._pendingValue === NOT_PENDING) || setSignal(row, v)`. Checks the row itself, not
/// `_items`: an aborted pass can leave a row written or staged.
fn writeRow(row: &N, v: &Value) -> R<()> {
    if !(row._value.with(|x| x.strict_eq(v)) && row._pendingValue.with(|p| p.is_none())) {
        setSignal(row, WriteArg::Value(v.clone()))?;
    }
    Ok(())
}

fn updateKeyedMap(this: &Obj<MapData>) -> R<Value> {
    // Untracked reads inside the internal owner resolve via _parentComputed: routed through the node, a store-proxy
    // lookup sees pending writes (not a stale _value) and an async read in a row callback registers the node as the
    // flight's reader (pending tracking + post-settle retry) instead of vanishing. Set per pass: the first pass runs
    // inside `computed()`, before the node exists to the caller.
    this._owner._parentComputed.set(getOwner());
    let listV = (this._list)()?;
    // A JS array (a store's proxy among them) is read through `port::Object`, so a trap's throw is an `Err`.
    let newItems = match port::Object::from_value(&listV) {
        Some(o) => {
            o.get(&crate::store::types::TRACK_KEY())?; // top level tracking (a store array's container node)
            // A shallow store array diffs its backing: its slots are raw records, and a trap per slot read was most
            // of a one-row write on a 1k-row list.
            let view = crate::store::types::shallowView.with(|v| v.get());
            let src = match view { Some(view) => view(&o.get(&crate::store::types::TARGET_KEY())?)?.unwrap_or(o), None => o };
            // (the slots taken at once: `updateKeyedRows` diffs an `Array`)
            let a = Array::new();
            let n = src.get(&port::PropertyKey::str("length"))?.to_number() as usize;
            for i in 0..n { a.push(src.get(&port::PropertyKey::index(i as u32))?) }
            a
        }
        None => listOf(&listV),
    };
    let newLen = newItems.len();

    let t = this.clone();
    runWithOwner(Some(this._owner.clone()), move || updateKeyedRows(&t, &newItems, newLen))?;

    Ok(this._mappings.get())
}

fn updateKeyedRows(this: &Obj<MapData>, list: &Array<Value>, newLen: usize) -> R<()> {
    // The next pass's `_items`, taken first: a store list answers each read of a slot through a trap.
    let newItems = slice(list, 0, list.len());
    let newLen_ = newLen as isize;
    let mappingsOf = |d: &Obj<MapData>| d._mappings.get().get::<Array<Value>>();
    // `j` and `slot` are read by the mapper; `rows`/`indexes` are assigned after it is made.
    let j: Cell<isize> = Cell::new(0);
    // The stage slot a mapper writes its row/index signal into: `j` on the create-all path, `j - start` on the
    // general path, whose stage arrays are sized to the changed WINDOW, not the list.
    let slot: Cell<usize> = Cell::new(0);
    // Mappers write freshly-created row/index signals into the STAGE arrays (`rows`/`indexes`), never into
    // `this._rows`/`this._indexes`.
    let rows: Slot<Option<Array<N>>> = Slot::new(None);
    let indexes: Slot<Option<Array<N>>> = Slot::new(None);
    let mode = if this._rows.with(|r| r.is_some()) { if this._byIndex { 0 } else { 1 } }
        else if this._indexes.with(|x| x.is_some()) { 2 } else { 3 };
    let mapper = || -> R<Value> {
        let (jj, s) = (j.get(), slot.get());
        match mode {
            0 => {
                let row = signal(at(&newItems, jj), Some(&pureOptions()));
                rows.get().unwrap().set(s, row.clone());
                this._map.call(Value::new(accessor(row.clone())), num(jj))
            }
            1 => {
                let row = signal(at(&newItems, jj), Some(&pureOptions()));
                rows.get().unwrap().set(s, row.clone());
                let index = indexes.get().map(|x| {
                    let n = signal(num(jj), Some(&pureOptions()));
                    x.set(s, n.clone());
                    n
                });
                this._map.call(Value::new(accessor(row.clone())), match &index { Some(n) => Value::new(accessor(n.clone())), None => Value::undefined() })
            }
            2 => {
                let item = at(&newItems, jj);
                let n = signal(num(jj), Some(&pureOptions()));
                indexes.get().unwrap().set(s, n.clone());
                this._map.call(item, Value::new(accessor(n.clone())))
            }
            _ => {
                let item = at(&newItems, jj);
                this._map.call(item, Value::undefined())
            }
        }
    };

    // fast path for empty arrays
    if newLen == 0 {
        if this._len.get() != 0 {
            disposeRootSelf(&this._owner, false)?;
            this._nodes.set(Array::new());
            this._items.set(Array::new());
            this._mappings.set(Value::new(Array::<Value>::new()));
            this._len.set(0);
            if this._rows.with(|r| r.is_some()) { this._rows.set(Some(Array::new())) }
            if this._indexes.with(|x| x.is_some()) { this._indexes.set(Some(Array::new())) }
        }
        if let Some(fb) = &this._fallback {
            if mappingsOf(this).len() == 0 {
                // an aborted fallback attempt leaves an owner without a mapping; dispose it before re-creating
                if let Some(n0) = this._nodes.get().get(0) { disposeRootSelf(&n0, true)? }
                let mappings = mappingsOf(this);
                let o = createOwner(None, false)?;
                this._nodes.get().set(0, o.clone());
                let v = runWithOwner(Some(o), || fb())?;
                mappings.set(0, v);
            }
        }
    }
    // fast path for new create
    else if this._len.get() == 0 {
        let mappings: Array<Value> = newArr(newLen);
        let nodes: Array<N> = newArr(newLen);
        rows.set(this._rows.get().map(|_| newArr(newLen)));
        indexes.set(this._indexes.get().map(|_| newArr(newLen)));

        let r = (|| -> R<()> {
            j.set(0);
            while j.get() < newLen_ {
                slot.set(j.get() as usize);
                let o = createOwner(None, false)?;
                nodes.set(j.get() as usize, o.clone());
                let v = runWithOwner(Some(o), || mapper())?;
                mappings.set(j.get() as usize, v);
                j.set(j.get() + 1);
            }
            Ok(())
        })();
        if let Err(err) = r {
            for i in 0..=j.get() { if let Some(n) = nodes.get(i as usize) { disposeRootSelf(&n, true)? } }
            return Err(err);
        }

        // commit
        if let Some(n0) = this._nodes.get().get(0) { disposeRootSelf(&n0, true)? } // previous fallback
        this._mappings.set(Value::new(mappings));
        this._nodes.set(nodes);
        if let Some(r) = rows.get() { this._rows.set(Some(r)) }
        if let Some(x) = indexes.get() { this._indexes.set(Some(x)) }
        this._items.set(newItems);
        this._len.set(newLen);
    } else {
        let mut start: isize;
        let mut end: isize;
        let mut newEnd: isize;
        let mut removed: Option<Array<N>> = None;
        let created: Slot<Option<Array<N>>> = Slot::new(None);
        let items = this._items.get();
        let len = this._len.get() as isize;
        let liveRows = this._rows.get();
        // OBSERVE: `removedItems`/`createdItems`, the items behind the exited and entered rows (list-identity census).

        // The pass's write to a per-slot signal is the lane's frame too under a LANE pass (F1).
        // CARVE 2: the lane-slot arm (`_landOnOverride`, F1) went with the engine.

        // skip common prefix
        start = 0;
        end = len.min(newLen_);
        while start < end {
            let (a, b) = (at(&items, start), at(&newItems, start));
            if !(a.strict_eq(&b) || (liveRows.is_some() && compare(&this._key, &a, &b)?)) { break }
            if let Some(lr) = &liveRows { writeRow(&node(lr, start), &b)? }
            start += 1;
        }

        // skip common suffix — counted only; retained entries land in one pass at commit instead of being staged and
        // copied twice
        end = len - 1;
        newEnd = newLen_ - 1;
        while end >= start && newEnd >= start {
            let (a, b) = (at(&items, end), at(&newItems, newEnd));
            if !(a.strict_eq(&b) || (liveRows.is_some() && compare(&this._key, &a, &b)?)) { break }
            end -= 1;
            newEnd -= 1;
        }

        // no structural change (every position matched in place at equal length — the common post-reconcile
        // shape): keep the same mapped array identity so downstream consumers don't re-run at all
        if start == newLen_ && len == newLen_ {
            this._items.set(newItems);
            return Ok(());
        }

        // SMALL-MOVE FAST PATH, in its own function. Gated to LARGE trimmed windows: when the trims already shrank the
        // window, the general path is window-proportional and cheap.
        if newLen_ <= len && end - start > 64 && liveRows.is_none() && this._indexes.with(|x| x.is_none()) {
            // PROBE before the scan: a small move keeps a mid-window item within ±32 of its old position; a REPLACE
            // has it nowhere. ~65 compares, no allocation.
            let m = start + ((newEnd - start) >> 1);
            let probe = at(&newItems, m);
            let hi = end.min(m + 32);
            let mut k = start.max(m - 32);
            while k <= hi && !at(&items, k).strict_eq(&probe) { k += 1 }
            if k <= hi && trySmallMove(this, &newItems, newLen, start)? { return Ok(()) }
        }

        let dif = newLen_ - len;
        // WINDOW-SIZED STAGING, IN-PLACE COMMIT. The strong-abort contract (#2903) only needs the pass to touch
        // nothing live before every mapper has succeeded. Only the changed window [start, newEnd] is staged — the
        // prefix and suffix are, by construction, the rows that did not move relative to each other — and at commit
        // the bookkeeping arrays (`_nodes`, `_rows`, `_indexes`) take the window in place with the suffix shifted.
        // `_mappings` alone is rebuilt: its fresh identity is the change signal downstream relies on.
        let wLen = (newEnd - start + 1) as usize;
        let temp: Array<Value> = newArr(newLen);
        let tempNodes: Array<N> = newArr(wLen);
        rows.set(if liveRows.is_some() { Some(newArr(wLen)) } else { None });
        indexes.set(if this._indexes.with(|x| x.is_some()) { Some(newArr(wLen)) } else { None });

        // A shrinking pass is tried as a pure removal first (stageRemoval: no key map, one key call per item);
        // anything else takes the map path.
        let pure = if dif < 0 {
            stageRemoval(this, &newItems, start, end, newEnd, &temp, &tempNodes, rows.get().as_ref(), indexes.get().as_ref())?
        } else {
            None
        };
        if let Some(pure) = pure {
            // (The list-churn census wants removals AND creations in one pass; a pure removal has none.)
            if pure.len() != 0 { removed = Some(pure) }
        } else {
            let mappings = mappingsOf(this);
            let nodes = this._nodes.get();
            // 0) prepare a map of all indices in the changed window of newItems, scanning backwards so we encounter
            // them in natural order
            let newIndices: Map<Value, isize> = Map::new();
            let newIndicesNext: Array<isize> = newArr(wLen);
            let mut jj = newEnd;
            while jj >= start {
                let item = at(&newItems, jj);
                let key = keyOf(&this._key, item)?;
                let i = newIndices.get(&key);
                newIndicesNext.set((jj - start) as usize, i.unwrap_or(-1));
                newIndices.set(key, jj);
                jj -= 1;
            }

            // 1) step through the old changed window and see if items can be found in the new set; if so, stage them
            // at their new positions; if not, queue them for disposal at commit
            let mut i = start;
            while i <= end {
                let item = at(&items, i);
                let key = keyOf(&this._key, item)?;
                match newIndices.get(&key) {
                    Some(jn) if jn != -1 => {
                        copyAt(&temp, jn, &mappings, i);
                        tempNodes.set((jn - start) as usize, node(&nodes, i));
                        if let Some(r) = rows.get() { r.set((jn - start) as usize, node(&liveRows.clone().unwrap(), i)) }
                        if let Some(x) = indexes.get() { x.set((jn - start) as usize, node(&this._indexes.get().unwrap(), i)) }
                        let next = newIndicesNext.get((jn - start) as usize).unwrap();
                        newIndices.set(key, next);
                    }
                    _ => {
                        removed.get_or_insert_with(Array::new).push(node(&nodes, i));
                        // OBSERVE: `removedItems.push(item)`.
                    }
                }
                i += 1;
            }

            // 2) create new rows into the window stage; an abort disposes only these
            let r = (|| -> R<()> {
                j.set(start);
                while j.get() <= newEnd {
                    let w = (j.get() - start) as usize;
                    if tempNodes.get(w).is_some() {
                        j.set(j.get() + 1);
                        continue;
                    }
                    if created.with(|c| c.is_none()) { created.set(Some(Array::new())) }
                    let o = createOwner(None, false)?;
                    tempNodes.set(w, o.clone());
                    created.get().unwrap().push(o.clone());
                    // OBSERVE: `createdItems.push(newItems[j])`.
                    slot.set(w);
                    let v = runWithOwner(Some(o), || mapper())?;
                    temp.set(j.get() as usize, v);
                    j.set(j.get() + 1);
                }
                Ok(())
            })();
            if let Err(err) = r {
                if let Some(created) = created.get() { for i in 0..created.len() { disposeRootSelf(&created.get(i).unwrap(), true)? } }
                return Err(err);
            }
        }

        // 3) commit: the retained prefix and suffix land in the fresh mapped array; the bookkeeping arrays take the
        // staged window IN PLACE (commitWindow); then the exited rows dispose
        let mappings = mappingsOf(this);
        for i in 0..start { copyAt(&temp, i, &mappings, i) }
        for jj in (newEnd + 1)..newLen_ { copyAt(&temp, jj, &mappings, jj - dif) }
        commitWindow(this, &newItems, newLen, start, end, newEnd, &tempNodes, rows.get().as_ref(), indexes.get().as_ref())?;
        this._mappings.set(Value::new(temp));
        this._len.set(newLen);
        this._items.set(newItems);
        if let Some(removed) = removed { for i in 0..removed.len() { disposeRootSelf(&removed.get(i).unwrap(), true)? } }
        // OBSERVE: `attrHooks.listChurn(_parentComputed, removedItems, createdItems, newLen, keyed)`.
    }
    Ok(())
}

/// Reactively renders a callback `count` times, reusing previously-rendered entries when only the count changes.
/// The helper under `<Repeat>`. `options.from`: start index (default 0); `options.fallback`: shown when count is 0.
pub fn repeat(count: Accessor, map: Func<dyn Fn(f64) -> R<Value>>, options: Option<RepeatOptions>) -> R<SourceAccessor> {
    let options = options.unwrap_or_default();
    let wrappedMap = match (&options.name, cfg!(feature = "dev")) {
        (Some(name), true) if !name.is_empty() => {
            let name = name.clone();
            Func::from_rc(Rc::new(move |i: f64| {
                setStrictRead(Some(name.clone()), None);
                let r = map(i);
                setStrictRead(None, None);
                r
            }) as Rc<dyn Fn(f64) -> R<Value>>)
        }
        _ => map,
    };
    let data = Obj::new(RepeatData {
        _owner: createOwner(None, false)?,
        _len: Cell::new(0),
        _offset: Cell::new(0),
        _count: count,
        _map: wrappedMap,
        _nodes: Slot::new(Array::new()),
        _mappings: Slot::new(Value::new(Array::<Value>::new())),
        _from: options.from,
        _fallback: options.fallback,
    });
    let d = data.clone();
    let f: ComputeFn = Func::from_rc(Rc::new(move |_prev: Option<Value>| updateRepeat(&d)) as Rc<dyn Fn(Option<Value>) -> R<Value>>);
    let node = computed(f, None)?;
    node._config.set(node._config.get() & !CONFIG_AUTO_DISPOSE);
    Ok(accessor(node))
}

// Same staged-commit discipline as `updateKeyedMap` (#2903): the retained window overlap is copied into fresh arrays,
// missing indexes are created into them, and `this` is only touched — including disposal of rows leaving the window
// — after every `_map` call succeeded. A NotReadyError mid-pass disposes only the owners this pass created and leaves
// prior state intact for the post-settle retry.
fn updateRepeat(this: &Obj<RepeatData>) -> R<Value> {
    // As in updateKeyedMap: the node is the row callbacks' reader, per pass.
    this._owner._parentComputed.set(getOwner());
    let newLen = toNumber(&(this._count)()?);
    // `this._from?.() || 0`
    let from = match &this._from {
        Some(f) => { let v = toNumber(&f()?); if v.is_nan() || v == 0.0 { 0.0 } else { v } }
        None => 0.0,
    };
    let t = this.clone();
    runWithOwner(Some(this._owner.clone()), move || updateRepeatRows(&t, newLen, from))?;
    Ok(this._mappings.get())
}

fn updateRepeatRows(this: &Obj<RepeatData>, newLen: f64, from: f64) -> R<()> {
    let mappingsOf = |d: &Obj<RepeatData>| d._mappings.get().get::<Array<Value>>();
    if newLen == 0.0 || newLen.is_nan() {
        if this._len.get() != 0 {
            disposeRootSelf(&this._owner, false)?;
            this._nodes.set(Array::new());
            this._mappings.set(Value::new(Array::<Value>::new()));
            this._len.set(0);
            // Reset offset to match the cleared data (#2767, repro 2).
            this._offset.set(0);
        }
        if let Some(fb) = &this._fallback {
            if mappingsOf(this).len() == 0 {
                // an aborted fallback attempt leaves an owner without a mapping; dispose it before re-creating
                if let Some(n0) = this._nodes.get().get(0) { disposeRootSelf(&n0, true)? }
                let mappings = mappingsOf(this);
                let o = createOwner(None, false)?;
                this._nodes.get().set(0, o.clone());
                let v = runWithOwner(Some(o), || fb())?;
                mappings.set(0, v);
            }
        }
        return Ok(());
    }
    // `new Array(newLen)` below throws for a length that is not an array length
    if !(newLen >= 0.0 && newLen.fract() == 0.0 && newLen <= u32::MAX as f64) {
        return Err(Thrown::new(JsError("Invalid array length".into())));
    }
    let newLen_ = newLen as usize;
    let from = from as isize;
    let to = from + newLen_ as isize;
    let offset = this._offset.get();
    let prevTo = offset + this._len.get() as isize;
    // Retained overlap [keepStart, keepEnd) in global indexes; empty when the windows are disjoint or when coming
    // from empty/fallback.
    let keepStart = from.max(offset);
    let keepEnd = to.min(prevTo);

    let mappings: Array<Value> = newArr(newLen_);
    let nodes: Array<N> = newArr(newLen_);
    let oldNodes = this._nodes.get();
    let oldMappings = mappingsOf(this);
    for i in keepStart..keepEnd {
        copyAt(&nodes, i - from, &oldNodes, i - offset);
        copyAt(&mappings, i - from, &oldMappings, i - offset);
    }
    let r = (|| -> R<()> {
        for i in from..to {
            if i >= keepStart && i < keepEnd { continue }
            let o = createOwner(None, false)?;
            nodes.set((i - from) as usize, o.clone());
            let v = runWithOwner(Some(o), || (this._map)(i as f64))?;
            mappings.set((i - from) as usize, v);
        }
        Ok(())
    })();
    if let Err(err) = r {
        for i in from..to {
            if i < keepStart || i >= keepEnd { if let Some(n) = nodes.get((i - from) as usize) { disposeRootSelf(&n, true)? } }
        }
        return Err(err);
    }

    // commit: dispose the previous fallback or the rows leaving the window
    if this._len.get() == 0 {
        if let Some(n0) = oldNodes.get(0) { disposeRootSelf(&n0, true)? }
    } else {
        for i in offset..prevTo { if i < from || i >= to { disposeRootSelf(&node(&oldNodes, i - offset), true)? } }
    }
    this._mappings.set(Value::new(mappings));
    this._nodes.set(nodes);
    this._offset.set(from);
    this._len.set(newLen_);
    Ok(())
}

/// `key ? key(a) === key(b) : true`
fn compare(key: &Option<KeyFn>, a: &Value, b: &Value) -> R<bool> {
    match key { Some(k) => Ok(k(a.clone())?.strict_eq(&k(b.clone())?)), None => Ok(true) }
}

pub struct RepeatData {
    pub _owner: N,
    pub _len: Cell<usize>,
    pub _count: Accessor,
    pub _map: Func<dyn Fn(f64) -> R<Value>>,
    /// `MappedItem[]`: an `Array<Value>` in a `Value` (the computed's result, identity kept)
    pub _mappings: Slot<Value>,
    pub _nodes: Slot<Array<N>>,
    pub _offset: Cell<isize>,
    pub _from: Option<Accessor>,
    pub _fallback: Option<Accessor>,
}

pub struct MapData {
    pub _owner: N,
    pub _len: Cell<usize>,
    pub _list: Accessor,
    pub _items: Slot<Array<Value>>,
    /// `MappedItem[]`: an `Array<Value>` in a `Value` (the computed's result, identity kept)
    pub _mappings: Slot<Value>,
    pub _nodes: Slot<Array<N>>,
    pub _map: MapFn,
    pub _key: Option<KeyFn>,
    pub _rows: Slot<Option<Array<N>>>,
    pub _indexes: Slot<Option<Array<N>>>,
    pub _byIndex: bool,
    pub _fallback: Option<Accessor>,
    // (`_laneSlots`, a lane pass's mark (F1), went with the lane-slot arm: CARVE 2.)
}

// ---- what the cycle collector follows (natively)
#[cfg(not(limonite))]
mod trace {
    use super::*;
    use gcmodule::Tracer;
    impl Trace for MapData {
        fn trace(&self, t: &mut Tracer) { self._owner.trace(t); self._nodes.trace(t); self._rows.trace(t); self._indexes.trace(t) }
        fn is_type_tracked() -> bool { true }
    }
    impl Trace for RepeatData {
        fn trace(&self, t: &mut Tracer) { self._owner.trace(t); self._nodes.trace(t) }
        fn is_type_tracked() -> bool { true }
    }
}
