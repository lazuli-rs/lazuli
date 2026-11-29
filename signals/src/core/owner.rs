//! Port of `src/core/owner.ts`: the owner tree, cleanups and disposal, ids, roots.
use super::constants::*;
use super::core::{context, runWithOwner, tracking};
use super::graph::{clearDeps, unobserved};
use super::heap::deleteFromHeap;
use super::r#async::clearInFlight;
use super::scheduler::{dirtyQueue, globalQueue, pendingNodes, schedule};
use super::types::{Disposable, Disposal, Node, N};
use super::{Global, R};
use port::{Array, Obj, Slot, Thrown};
use std::rc::Rc;

pub const PRIMITIVE_IN_FORBIDDEN_SCOPE_MESSAGE: &str = super::core::PRIMITIVE_IN_FORBIDDEN_SCOPE_MESSAGE;

// L2 (step 2): the parked frame. A pass parks the previous frame's children and `_disposal` list on
// `_x._pendingFirstChild` / `_x._pendingDisposal`; they keep reacting until the node's commit disposes them or the
// owner dies. `markDisposal` flags the parked subtree REACTIVE_ZOMBIE.
pub fn markDisposal(el: &N) {
    let mut child = el._firstChild.get();
    while let Some(c) = child {
        c._flags.set(c._flags.get() | REACTIVE_ZOMBIE);
        markDisposal(&c);
        child = c._nextSibling.get();
    }
}

/// Direct disposal is death, not dormancy: strip the observation lifecycle so a later read freezes at the last
/// committed value instead of reawakening the node (#3024).
pub fn dispose(node: &N) {
    node._config.set(node._config.get() & !CONFIG_AUTO_DISPOSE);
    unobserved(node);
}

port::thread_local! {
    /// The first error a cleanup threw (boxed so a thrown `undefined` still counts). Every cleanup runs; the error
    /// is rethrown once the teardown is over: by a root's dispose call outside a flush, otherwise when the flush ends.
    pub static cleanupError: Slot<Option<Thrown>> = const { Slot::new(None) };
}

/// Runs a cleanup or `unobserved` hook; a throw is collected, not raised. @internal
pub fn runCleanup(f: &Disposable) {
    if let Err(e) = f() {
        // (D-42, dev: collected and rethrown when the teardown is over.)
        if cfg!(feature = "dev") { super::dev::forgetThrownRead() }
        if cleanupError.get().is_none() { cleanupError.set(Some(e)) }
        schedule();
    }
}

/// Rethrows the error `runCleanup` collected, once; `drop` discards it. @internal
pub fn rethrowCleanupError(drop: bool) -> R<()> {
    let error = cleanupError.get();
    cleanupError.set(None);
    match error { Some(e) if !drop => Err(e), _ => Ok(()) }
}

pub fn disposeChildren(node: &N, selfToo: bool, zombie: bool) {
    let flags = node._flags.get();
    if flags & REACTIVE_DISPOSED != 0 { return }
    // A parked frame dies with its owner (#3024, #3561). Death only (`self`).
    if selfToo {
        if !zombie && node._x.get().is_some_and(|x| x._pendingFirstChild.with(|c| c.is_some()) || x._pendingDisposal.with(|d| !matches!(d, Disposal::None))) {
            disposeChildren(node, false, true);
        }
        node._flags.set(flags | REACTIVE_DISPOSED);
        if cfg!(feature = "dev") { super::dev::clearSignals(node) }
        if node.is_computed() {
            clearInFlight(node);
            // A death that can unblock the future (L2, `futureBlocked`): make sure a seam comes.
            if (node._statusFlags.get() & STATUS_PENDING != 0 && node._x.get().is_some_and(|x| x._transaction.with(|t| t.is_some())))
                || flags & REACTIVE_FRAME_READ != 0
                || pendingNodes.with(|p| p.len()) != 0
            {
                schedule();
            }
        }
    }
    let mut child = if zombie { node._x.get().unwrap()._pendingFirstChild.get() } else { node._firstChild.get() };
    if zombie { node._x.get().unwrap()._pendingFirstChild.set(None) } else { node._firstChild.set(None) }
    while let Some(c) = child {
        // Owner teardown is death regardless of the child's own lifecycle (#3024).
        c._config.set(c._config.get() & !CONFIG_AUTO_DISPOSE);
        // Heap removal must not be gated on `_deps` (#2983).
        deleteFromHeap(&c, &dirtyQueue());
        clearDeps(&c);
        // The chain is detached above so a node a cleanup links mid-drain lands on the fresh head and survives.
        c._prevSibling.set(Some(c.clone()));
        disposeChildren(&c, true, false);
        // Read after, not before: a sibling this disposal made dormant spliced itself out of the detached chain.
        child = c._nextSibling.get();
    }
    if !zombie { node._childCount.set(0) }
    // O(1) splice out of parent's chain on individual dispose. We leave node._nextSibling intact so outer walks
    // that already advanced past us still reach later siblings.
    if selfToo && !zombie && flags & REACTIVE_ZOMBIE == 0 {
        if let Some(parent) = node._parent.get() { if parent._flags.get() & REACTIVE_DISPOSED == 0 {
            let prev = node._prevSibling.get();
            let next = node._nextSibling.get();
            // A node with no predecessor must be the chain's head (#3543).
            if cfg!(feature = "dev") {
                super::dev::assertInvariant(prev.is_some() || parent._firstChild.get().is_some_and(|f| f.same(node)), "owner-chain-head",
                    "head node is not parent._firstChild — a node was spliced while flagged live but not in the chain (see #3543)");
            }
            match &prev { Some(p) => p._nextSibling.set(next.clone()), None => parent._firstChild.set(next.clone()) }
            if let Some(n) = &next { n._prevSibling.set(prev) }
            node._prevSibling.set(None);
        } }
    }
    runDisposal(node, zombie);
    // Final effect-returned cleanup fires at true disposal, after `_disposal` to mirror rerun ordering.
    if selfToo { if let Some(effectCleanup) = node._cleanup.get() {
        node._cleanup.set(None);
        if cfg!(feature = "dev") { super::core::enterDisposal() }
        runCleanup(&effectCleanup);
        if cfg!(feature = "dev") { super::core::exitDisposal() }
    } }
}

pub fn linkChild(parent: &N, node: &N) {
    let head = parent._firstChild.get();
    node._prevSibling.set(None);
    node._nextSibling.set(head.clone());
    if let Some(h) = &head { h._prevSibling.set(Some(node.clone())) }
    parent._firstChild.set(Some(node.clone()));
}

fn runDisposal(node: &N, zombie: bool) {
    // Detach the list BEFORE running it (#3601): a cleanup that disposes an ancestor re-enters this node.
    let disposal = if zombie { node._x.get().unwrap()._pendingDisposal.get() } else { node._disposal.get() };
    if matches!(disposal, Disposal::None) { return }
    if zombie { node._x.get().unwrap()._pendingDisposal.set(Disposal::None) } else { node._disposal.set(Disposal::None) }
    if cfg!(feature = "dev") { super::core::enterDisposal() }
    match disposal {
        // Unwind order (#3572, restores 1.x #1562): later registrations run before earlier ones.
        Disposal::Many(list) => { let mut i = list.len(); while i > 0 { i -= 1; if let Some(f) = list.get(i) { runCleanup(&f) } } }
        Disposal::One(f) => runCleanup(&f),
        Disposal::None => {}
    }
    if cfg!(feature = "dev") { super::core::exitDisposal() }
}

fn childId(counter: &N, consume: bool) -> R<String> {
    let mut counter = counter.clone();
    while counter._config.get() & CONFIG_TRANSPARENT != 0 { match counter._parent.get() { Some(p) => counter = p, None => break } }
    if let Some(id) = counter.id.get().to_option() {
        let n = counter._childCount.get();
        if consume { counter._childCount.set(n + 1) }
        return Ok(formatId(&id, n));
    }
    Err(Thrown::new(JsError(if cfg!(feature = "dev") { "Cannot get child id from owner without an id".into() } else { String::new() })))
}

pub use super::error::JsError;

/// Allocates and returns the next stable child id for `owner`. @internal
pub fn getNextChildId(owner: &N) -> R<String> { childId(owner, true) }

/// The id a freshly-created node inherits: an explicit `options.id` wins; transparent nodes share their parent's
/// id; otherwise the parent's next child id is consumed (or `undefined` outside an id-carrying tree).
pub fn inheritId(id: Option<String>, transparent: bool, parent: Option<&N>) -> R<Option<String>> {
    if id.is_some() { return Ok(id) }
    let Some(parent) = parent else { return Ok(None) };
    if transparent { return Ok(parent.id.get().to_option()) }
    if parent.id.with(|i| i.is_some()) { getNextChildId(parent).map(Some) } else { Ok(None) }
}

pub fn peekNextChildId(owner: &N) -> R<String> { childId(owner, false) }

/// `prefix + (len ? String.fromCharCode(64 + len) : "") + id.toString(36)`
fn formatId(prefix: &str, id: u32) -> String {
    let mut digits = vec![];
    let mut n = id;
    loop { digits.push(char::from_digit(n % 36, 36).unwrap()); n /= 36; if n == 0 { break } }
    let num: String = digits.into_iter().rev().collect();
    let len = num.len() - 1;
    let mut s = String::from(prefix);
    if len != 0 { s.push(char::from(64 + len as u8)) }
    s + &num
}

pub fn getObserver() -> Option<N> { if tracking.get() { context.get() } else { None } }
pub fn getOwner() -> Option<N> { context.get() }

/// `cleanup(fn, owner = context)`
pub fn cleanup(f: Disposable, owner: Option<N>) -> Disposable {
    let Some(owner) = owner else { return f };
    match owner._disposal.get() {
        Disposal::None => owner._disposal.set(Disposal::One(f.clone())),
        Disposal::Many(list) => list.push(f.clone()),
        Disposal::One(first) => { let list = Array::new(); list.push(first); list.push(f.clone()); owner._disposal.set(Disposal::Many(list)) }
    }
    f
}

pub fn isDisposed(node: &N) -> bool { node._flags.get() & REACTIVE_DISPOSED != 0 }

/// a root's `dispose(self = true)`
pub fn disposeRootSelf(root: &N, selfToo: bool) -> R<()> {
    disposeChildren(root, selfToo, false);
    // Outside a flush the dispose call rethrows; inside one, the flush does.
    if cleanupError.with(|e| e.with(|e| e.is_some())) && !globalQueue()._running.get() { rethrowCleanupError(false)? }
    Ok(())
}

/// `createOwner({ id, transparent })`
pub fn createOwner(id: Option<String>, transparent: bool) -> R<N> {
    let parent = context.get();
    let owner = Obj::new(Node::default());
    owner.id.set(port::MaybeStr::from_option(inheritId(id, transparent, parent.as_ref())?));
    owner._config.set(if transparent { CONFIG_TRANSPARENT } else { 0 });
    owner._flags.set(REACTIVE_NONE);
    owner._root.set(true);
    owner._parentComputed.set(match &parent { Some(p) if p._root.get() => p._parentComputed.get(), p => p.clone() });
    owner._context.set(parent.as_ref().and_then(|p| p._context.get()));
    owner._parent.set(parent.clone());
    if cfg!(feature = "dev") { if let Some(p) = &parent { if p._config.get() & CONFIG_CHILDREN_FORBIDDEN != 0 {
        super::dev::emitDiagnostic("PRIMITIVE_IN_FORBIDDEN_SCOPE", "lifecycle", "error", PRIMITIVE_IN_FORBIDDEN_SCOPE_MESSAGE);
        return Err(Thrown::new(JsError(PRIMITIVE_IN_FORBIDDEN_SCOPE_MESSAGE.into())));
    } } }
    if cfg!(feature = "dev") { super::core::assertNotInEffectCallback()? }
    if let Some(p) = &parent { linkChild(p, &owner) }
    if cfg!(feature = "dev") { super::dev::onOwner(&owner)? }
    Ok(owner)
}

/// `createRoot((dispose) => T, { id, transparent })`
pub fn createRoot<T>(init: impl FnOnce(Rc<dyn Fn() -> R<()>>) -> R<T>, id: Option<String>, transparent: bool) -> R<T> {
    super::core::init();
    let owner = createOwner(id, transparent)?;
    if cfg!(feature = "dev") { super::copies::markCopyRooted() }
    let o = owner.clone();
    let disposeFn: Rc<dyn Fn() -> R<()>> = Rc::new(move || disposeRootSelf(&o, true));
    runWithOwner(Some(owner), move || init(disposeFn))
}
