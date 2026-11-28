//! Port of `src/core/types.ts`. In JS one object is an owner, a signal, a computation or a root, told apart by its
//! fields (`_fn` present: a computation; `_root`: a root). Here one `Node` has every field, and the same tests.
//! Field names are Solid's, so each line can be checked against the TypeScript it came from.
#![allow(non_snake_case, dead_code)]
use crate::core::scheduler::Transaction;
#[cfg_attr(limonite, allow(unused_imports))] // (`Trace` impls are native only)
use port::{Array, Func, Obj, Set, Slot, Thrown, Trace, Value};
use std::cell::Cell;

/// A node: `Owner`, `Signal<T>`, `Computed<T>` or `Root` in the TypeScript
pub type N = Obj<Node>;
/// A dependency edge
pub type L = Obj<Link>;

/// `() => void`: a cleanup, a disposal, an `unobserved` hook
pub type Disposable = Func<dyn Fn() -> Result<(), Thrown>>;
/// a computation's function: `(prev?) => T`
pub type ComputeFn = Func<dyn Fn(Option<Value>) -> Result<Value, Thrown>>;
/// `equals: (prev, next) => boolean`; `false` (never equal) is `None`
pub type EqualsFn = Func<dyn Fn(&Value, &Value) -> Result<bool, Thrown>>;

/// a `Disposable` from a closure
pub fn disposable(f: impl Fn() -> Result<(), Thrown> + 'static) -> Disposable { Func::from_rc(std::rc::Rc::new(f)) }

/// `v: T | ((prev: T) => T)`, a write's argument (`typeof v === "function"`): setSignal, setMemo, guesses
#[derive(Clone)]
pub enum WriteArg { Value(Value), Update(Func<dyn Fn(Value) -> Result<Value, Thrown>>) }

/// `NodeOptions<T>`: an option left out is `None` (or `false`/`0`); `equals: false` is `Some(None)`, and
/// `"loadingValue" in options` is `loadingValue.is_some()` (it may be `undefined`: `Some(Value::undefined())`)
#[derive(Clone, Default)]
pub struct NodeOptions {
    pub id: Option<String>,
    pub name: Option<String>,
    pub loc: Option<String>,
    pub transparent: bool,
    pub equals: Option<Option<EqualsFn>>,
    pub ownedWrite: bool,
    pub _noSnapshot: bool,
    pub _extraConfig: u32,
    pub _plumbing: bool,
    pub _wide: bool,
    pub _supersedes: bool,
    pub unobserved: Option<Disposable>,
    pub lazy: bool,
    pub sync: bool,
    pub loadingValue: Option<Value>,
}

/// `_disposal: Disposable | Disposable[] | null`
#[derive(Clone, Default)]
pub enum Disposal { #[default] None, One(Disposable), Many(Array<Disposable>) }

pub struct Link {
    pub _dep: N,
    pub _sub: N,
    pub _nextDep: Slot<Option<L>>,
    pub _prevSub: Slot<Option<L>>,
    pub _nextSub: Slot<Option<L>>,
    pub _gen: Cell<u32>,
}

/// `NodeExtension`: the rarely used state, allocated on first need (`ext()`)
#[derive(Default)]
pub struct NodeExtension {
    /// `PromiseLike | AsyncIterable | null`
    pub _inFlight: Slot<Option<super::r#async::Flight>>,
    pub _flightTeardown: Slot<Option<Disposable>>,
    pub _error: Slot<Option<Thrown>>,
    pub _blocked: Cell<Option<bool>>,
    pub _pendingSources: Slot<Option<Set<N>>>,
    pub _served: Cell<Option<u32>>,
    pub _unobserved: Slot<Option<Disposable>>,
    pub _snapshotValue: Slot<Option<Value>>,
    pub _pendingFirstChild: Slot<Option<N>>,
    pub _pendingDisposal: Slot<Disposal>,
    pub _transaction: Slot<Option<Obj<Transaction>>>,
    pub _reask: Cell<bool>,
    pub _flushed: Slot<Option<Value>>,
    pub _flushedAt: Cell<u32>,
    pub _q: Cell<u32>,
    pub _shown: Cell<bool>,
    pub _revert: Cell<bool>,
    /// `Transaction | number`
    pub _askedIn: Slot<Option<AskedIn>>,
    pub _readIn: Slot<Option<Obj<Transaction>>>,
    pub _marks: Cell<u32>,
    pub _shownError: Slot<Option<Thrown>>,
    pub _aheadError: Slot<Option<Thrown>>,
    pub _parked: Slot<Option<port::Promise<Value>>>,
}
#[derive(Clone)]
pub enum AskedIn { Transaction(Obj<Transaction>), Clock(u32) }

#[derive(Default)]
pub struct Node {
    // ---- Owner
    /// `string | undefined`, a JS string on the web (JS code reads `owner.id`)
    pub id: Slot<port::MaybeStr>,
    pub _config: Cell<u32>,
    pub _flags: Cell<u32>,
    pub _snapshotScope: Cell<bool>,
    pub _cleanup: Slot<Option<Disposable>>,
    pub _disposal: Slot<Disposal>,
    pub _parent: Slot<Option<N>>,
    /// `Record<symbol | string, unknown>`; `None` until a context is set (Solid's shared `defaultContext`)
    pub _context: Slot<Option<Value>>,
    pub _childCount: Cell<u32>,
    pub _firstChild: Slot<Option<N>>,
    pub _nextSibling: Slot<Option<N>>,
    pub _prevSibling: Slot<Option<N>>,
    pub _x: Slot<Option<Obj<NodeExtension>>>,
    /// `string | undefined` (JS code assigns them: `owner._name = "<App>"`)
    pub _name: Slot<port::MaybeStr>,
    pub _loc: Slot<port::MaybeStr>,
    // ---- RawSignal
    pub _subs: Slot<Option<L>>,
    pub _subsTail: Slot<Option<L>>,
    pub _value: Slot<Value>,
    pub _owner: Slot<Option<N>>,
    pub _equals: Slot<Option<EqualsFn>>,
    pub _time: Cell<u32>,
    /// signed: `LEFT_SHOWN` is -2
    pub _notifiedAt: Cell<i32>,
    /// `T | typeof NOT_PENDING`: `None` is NOT_PENDING
    pub _pendingValue: Slot<Option<Value>>,
    // ---- Computed
    pub _deps: Slot<Option<L>>,
    pub _depsTail: Slot<Option<L>>,
    pub _depGen: Cell<u32>,
    pub _statusFlags: Cell<u32>,
    pub _height: Cell<i32>,
    pub _nextHeap: Slot<Option<N>>,
    /// a node alone at its height points at itself
    pub _prevHeap: Slot<Option<N>>,
    /// present: a computation
    pub _fn: Slot<Option<ComputeFn>>,
    pub _loading: Cell<bool>,
    // ---- Root
    pub _root: Cell<bool>,
    pub _parentComputed: Slot<Option<N>>,
    // ---- Effect (effect.ts) and TrackedEffect
    pub _effectFn: Slot<Option<super::core::EffectFn>>,
    pub _errorFn: Slot<Option<super::core::ErrorFn>>,
    pub _modified: Cell<bool>,
    pub _prevValue: Slot<Value>,
    pub _type: Cell<u32>,
    pub _boundRunEffect: Slot<Option<Func<dyn Fn(u32) -> Result<(), Thrown>>>>,
    pub _run: Slot<Option<Disposable>>,
    // ---- store slot nodes (CONFIG_SLOT_NODE): the target and key they stand for
    pub _host: Slot<Option<Value>>,
    pub _key: Slot<Option<Value>>,
    /// the accessor verdict a slot node is created with
    pub acc: Cell<bool>,
    /// the wrap cache: the proxy and the value it wraps
    pub px: Slot<Option<Value>>,
    pub pxv: Slot<Option<Value>>,
    // ---- a derived store's derive node (store/projection.ts): `(node as any)._fam`, the family it derives
    pub _fam: Slot<Option<Obj<crate::store::target::StoreFamily>>>,
    /// (natively) this node's entries in `WeakMap`s keyed by nodes
    #[cfg(not(limonite))]
    pub _weak: port::Ephemerons,
}
/// natively a `WeakMap`'s entries under this key live in it (an ephemeron), so they die with it, as in JS
impl port::WeakKeyed for Node {
    #[cfg(not(limonite))]
    fn ephemerons(&self) -> Option<&port::Ephemerons> { Some(&self._weak) }
}


impl Node {
    /// `(n as any)._fn`: a computation
    pub fn is_computed(&self) -> bool { self._fn.with(|f| f.is_some()) }
}

/// `Heap`: computations by height, each height a doubly linked list through the nodes
pub struct Heap {
    pub _heap: Array<N>,
    pub _marked: Cell<bool>,
    pub _min: Cell<i32>,
    pub _max: Cell<i32>,
}

// ---- what the cycle collector follows (natively): every field holding a node, link or collection of them
#[cfg(not(limonite))]
mod trace {
    use super::*;
    use gcmodule::Tracer;
    impl Trace for Disposal {
        fn trace(&self, t: &mut Tracer) { match self { Disposal::Many(a) => a.trace(t), Disposal::One(f) => f.trace(t), Disposal::None => {} } }
        fn is_type_tracked() -> bool { true }
    }
    impl Trace for AskedIn {
        fn trace(&self, t: &mut Tracer) { if let AskedIn::Transaction(x) = self { x.trace(t) } }
        fn is_type_tracked() -> bool { true }
    }
    impl Trace for Link {
        fn trace(&self, t: &mut Tracer) {
            self._dep.trace(t); self._sub.trace(t); self._nextDep.trace(t); self._prevSub.trace(t); self._nextSub.trace(t);
        }
        fn is_type_tracked() -> bool { true }
    }
    impl Trace for NodeExtension {
        fn trace(&self, t: &mut Tracer) {
            self._pendingSources.trace(t); self._pendingFirstChild.trace(t); self._pendingDisposal.trace(t);
            self._transaction.trace(t); self._askedIn.trace(t); self._readIn.trace(t);
            // values and functions (a `Value` or a `Func::traced` is a node of its own)
            self._inFlight.trace(t); self._flightTeardown.trace(t); self._unobserved.trace(t); self._snapshotValue.trace(t);
            self._flushed.trace(t);
            // errors (`Thrown::traced` ones are nodes: a `NotReadyError` names its node)
            self._error.trace(t); self._shownError.trace(t); self._aheadError.trace(t);
        }
        fn is_type_tracked() -> bool { true }
    }
    impl Trace for Node {
        fn trace(&self, t: &mut Tracer) {
            self._disposal.trace(t); self._parent.trace(t); self._firstChild.trace(t); self._nextSibling.trace(t);
            self._prevSibling.trace(t); self._x.trace(t); self._subs.trace(t); self._subsTail.trace(t); self._owner.trace(t);
            self._deps.trace(t); self._depsTail.trace(t); self._nextHeap.trace(t); self._prevHeap.trace(t);
            self._parentComputed.trace(t); self._fam.trace(t); self._weak.trace(t);
            // values and functions (a `Value` or a `Func::traced` is a node of its own): a slot node's `_host` and
            // `_equals` hold its store target, which holds the node
            self._cleanup.trace(t); self._context.trace(t); self._value.trace(t); self._equals.trace(t);
            self._pendingValue.trace(t); self._fn.trace(t); self._effectFn.trace(t); self._errorFn.trace(t);
            self._prevValue.trace(t); self._boundRunEffect.trace(t); self._run.trace(t); self._host.trace(t);
            self._key.trace(t); self.px.trace(t); self.pxv.trace(t);
        }
        fn is_type_tracked() -> bool { true }
    }
    impl Trace for Heap {
        fn trace(&self, t: &mut Tracer) { self._heap.trace(t) }
        fn is_type_tracked() -> bool { true }
    }
}
