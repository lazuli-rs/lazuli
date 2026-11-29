//! Port of `src/reveal.ts`: reveal order, `createRevealOrder` (`<Reveal>`): the order in which a group of Loading
//! boundaries (its direct slots) may show their content.
//!
//! A controller owns each slot until the slot has shown content, and forces on the slots it owns the state the order
//! dictates: gated (the fallback, whatever the content's state) and, in a collapsed sequential tail, nothing at all.
//! A nested reveal order is a composite slot of its parent — gated, it gates all of its own; released, it runs its
//! own order.
//!
//! - `sequential`: slots reveal front to back. The first unready slot is the frontier — its fallback shows; the slots
//!   behind it are gated (collapsed when `collapsed`); the ones before it have revealed.
//! - `together`: every owned slot is gated until all are minimally ready; then all are released at once.
//! - `natural`: each slot reveals on its own as it becomes ready.
//!
//! A slot graduates when it shows content: a later re-arm of it gates nobody else, and slots appended after
//! graduation form a fresh frontier. The boundary tells the controller when its readiness changed (boundaries.ts:
//! caught, settled, shown, disposed); `order`/`collapsed` are tracked by a computed of the group's own.
#![allow(dead_code)]
use crate::boundaries::{ready, redraw, revealOf, revealValue, setRevealHooks, spreadContext, RevealHooks, B, REVEAL};
use crate::core::core::{computed, runWithOwner, untrack};
use crate::core::owner::{cleanup, createOwner, getOwner};
use crate::core::types::{disposable, ComputeFn};
use crate::core::R;
use port::{Array, Func, Obj, Value};
// (natively: the collector's tracing, implemented below)
#[cfg(not(limonite))]
use port::Trace;
use std::cell::Cell;
use std::rc::Rc;

/// `"sequential" | "together" | "natural"`
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RevealOrder { Sequential, Together, Natural }
/// `() => RevealOrder`
pub type OrderAccessor = Func<dyn Fn() -> R<RevealOrder>>;
/// `() => boolean`
pub type BoolAccessor = Func<dyn Fn() -> R<bool>>;
/// `Boundary | RevealController`
#[derive(Clone)]
pub enum Slot { Boundary(B), Controller(Obj<RevealController>) }
/// `===` on slots: identity
impl PartialEq for Slot {
    fn eq(&self, other: &Slot) -> bool {
        match (self, other) { (Slot::Boundary(a), Slot::Boundary(b)) => a.same(b), (Slot::Controller(a), Slot::Controller(b)) => a.same(b), _ => false }
    }
}

port::thread_local! {
    static FALSE_ACCESSOR_: BoolAccessor = Func::from_rc(Rc::new(|| Ok(false)) as Rc<dyn Fn() -> R<bool>>);
    static SEQUENTIAL_ACCESSOR_: OrderAccessor = Func::from_rc(Rc::new(|| Ok(RevealOrder::Sequential)) as Rc<dyn Fn() -> R<RevealOrder>>);
    static INSTALLED: Cell<bool> = const { Cell::new(false) };
}
/// `FALSE_ACCESSOR`
fn FALSE_ACCESSOR() -> BoolAccessor { FALSE_ACCESSOR_.with(|f| f.clone()) }
/// `SEQUENTIAL_ACCESSOR`
fn SEQUENTIAL_ACCESSOR() -> OrderAccessor { SEQUENTIAL_ACCESSOR_.with(|f| f.clone()) }

fn isController(slot: &Slot) -> bool { matches!(slot, Slot::Controller(_)) }

fn slotReady(slot: &Slot) -> R<bool> {
    match slot { Slot::Controller(c) => RevealController::_isReady(c), Slot::Boundary(b) => Ok(ready(b)) }
}
fn slotMinReady(slot: &Slot) -> R<bool> {
    match slot { Slot::Controller(c) => RevealController::_isMinReady(c), Slot::Boundary(b) => Ok(ready(b)) }
}

/// Force a slot's state. A boundary re-derives its output when it changes; a nested controller passes the state on
/// to its own slots. Released (`!gated`), a nested controller leaves its parent's ownership and runs its own order;
/// a boundary leaves when it has shown content (boundaries.ts).
fn setSlotState(slot: &Slot, controller: &Obj<RevealController>, gated: bool, collapsed: bool) -> R<()> {
    match slot {
        Slot::Controller(slot) => {
            slot._gated.set(gated);
            slot._collapsed.set(collapsed);
            RevealController::_evaluate(slot)?;
            // Released and ready — every slot of its own has shown — it graduates, as a boundary does when it shows
            // content. Released at the frontier but not ready, it stays the parent's frontier.
            if !gated && slot._ready.get() && slot._parent.get().is_some_and(|p| p.same(controller)) { slot._parent.set(None) }
            Ok(())
        }
        Slot::Boundary(b) => {
            if b._gated.get() != gated || b._collapsed.get() != collapsed {
                b._gated.set(gated);
                b._collapsed.set(collapsed);
                redraw(b);
            }
            Ok(())
        }
    }
}

pub struct RevealController {
    pub _slots: Array<Slot>,
    /// The controller gating this one, until it releases this one.
    pub _parent: port::Slot<Option<Obj<RevealController>>>,
    /// The state a parent forces on this whole group.
    pub _gated: Cell<bool>,
    pub _collapsed: Cell<bool>,
    pub _ready: Cell<bool>,
    pub _minReady: Cell<bool>,
    pub _evaluating: Cell<bool>,
    pub _order: OrderAccessor,
    pub _collapse: BoolAccessor,
}

impl RevealController {
    /// `new RevealController(_order, _collapse)`
    pub fn new(_order: OrderAccessor, _collapse: BoolAccessor) -> RevealController {
        RevealController {
            _slots: Array::new(),
            _parent: port::Slot::new(None),
            _gated: Cell::new(false),
            _collapsed: Cell::new(false),
            _ready: Cell::new(true),
            _minReady: Cell::new(true),
            _evaluating: Cell::new(false),
            _order,
            _collapse,
        }
    }
    /// A slot that has left this controller's ownership: a boundary that has shown content, a nested group that is
    /// ready. Shown is shown — it counts as ready whatever happens to it later (a re-arm gates nobody else).
    fn _done(this: &Obj<RevealController>, slot: &Slot) -> bool {
        let owner = match slot { Slot::Controller(c) => c._parent.get(), Slot::Boundary(b) => b._reveal.get() };
        !owner.is_some_and(|o| o.same(this))
    }
    /// The slots this controller still owns, in registration order — the ones the order's state is forced on. `f`
    /// answering `false` stops the walk (and the answer is `false`).
    fn _owned(this: &Obj<RevealController>, mut f: impl FnMut(&Slot) -> R<bool>) -> R<bool> {
        let mut i = 0;
        while i < this._slots.len() {
            let slot = this._slots.get(i).unwrap();
            if !Self::_done(this, &slot) && !f(&slot)? { return Ok(false) }
            i += 1;
        }
        Ok(true)
    }
    /// Readiness is judged over every slot, done ones as ready.
    fn _isReady(this: &Obj<RevealController>) -> R<bool> {
        let mut i = 0;
        while i < this._slots.len() {
            let slot = this._slots.get(i).unwrap();
            if !Self::_done(this, &slot) && !slotReady(&slot)? { return Ok(false) }
            i += 1;
        }
        Ok(true)
    }
    /// Something visible to show under its own order — what an enclosing `together` waits for: `together` — every
    /// slot minimally ready; `sequential` — the first slot; `natural` — any.
    fn _isMinReady(this: &Obj<RevealController>) -> R<bool> {
        let order = untrack(|| (this._order)(), None)?;
        let slots = &this._slots;
        if slots.len() == 0 { return Ok(true) }
        if order == RevealOrder::Sequential {
            let s0 = slots.get(0).unwrap();
            return Ok(Self::_done(this, &s0) || slotMinReady(&s0)?);
        }
        let mut i = 0;
        while i < slots.len() {
            let s = slots.get(i).unwrap();
            let min = Self::_done(this, &s) || slotMinReady(&s)?;
            if if order == RevealOrder::Natural { min } else { !min } { return Ok(order == RevealOrder::Natural) }
            i += 1;
        }
        Ok(order != RevealOrder::Natural)
    }
    pub fn _register(this: &Obj<RevealController>, slot: Slot) -> R<()> {
        if this._slots.includes(&slot) { return Ok(()) }
        this._slots.push(slot.clone());
        // Gated from the start (collapsed in a collapsed sequential tail); the evaluation releases what the order
        // allows.
        let collapsed = untrack(|| (this._order)(), None)? == RevealOrder::Sequential && untrack(|| (this._collapse)(), None)?;
        match &slot {
            Slot::Controller(c) => {
                c._parent.set(Some(this.clone()));
                c._gated.set(true);
                c._collapsed.set(collapsed);
                Self::_evaluate(c)?;
            }
            Slot::Boundary(b) => {
                b._reveal.set(Some(this.clone()));
                b._gated.set(true);
                b._collapsed.set(collapsed);
            }
        }
        untrack(|| Self::_evaluate(this), None)
    }
    pub fn _unregister(this: &Obj<RevealController>, slot: &Slot) -> R<()> {
        if let Some(index) = this._slots.index_of(slot) { this._slots.splice(index, 1, []); }
        untrack(|| Self::_evaluate(this), None)
    }
    /// Apply the order to the owned slots — or, gated by a parent, its state to all of them.
    pub fn _evaluate(this: &Obj<RevealController>) -> R<()> {
        if this._evaluating.get() { return Ok(()) }
        this._evaluating.set(true);
        let wasReady = this._ready.get();
        let wasMinReady = this._minReady.get();
        let r = (|| -> R<()> {
            let order = untrack(|| (this._order)(), None)?;
            let collapseTail = order == RevealOrder::Sequential && untrack(|| (this._collapse)(), None)?;
            if this._gated.get() {
                Self::_owned(this, |slot| { setSlotState(slot, this, true, this._collapsed.get())?; Ok(true) })?;
            } else if order == RevealOrder::Natural {
                Self::_owned(this, |slot| {
                    match slot {
                        Slot::Controller(_) => setSlotState(slot, this, false, false)?,
                        Slot::Boundary(b) => setSlotState(slot, this, !ready(b), false)?,
                    }
                    Ok(true)
                })?;
            } else if order == RevealOrder::Together {
                let minReady = Self::_owned(this, slotMinReady)?;
                Self::_owned(this, |slot| { setSlotState(slot, this, !minReady, false)?; Ok(true) })?;
            } else {
                let mut pendingSeen = false;
                Self::_owned(this, |slot| {
                    if pendingSeen { setSlotState(slot, this, true, collapseTail)?; return Ok(true) }
                    if slotReady(slot)? { setSlotState(slot, this, false, false)?; return Ok(true) }
                    pendingSeen = true;
                    // The frontier: its fallback shows; a nested controller at the frontier runs its own order.
                    setSlotState(slot, this, !isController(slot), false)?;
                    Ok(true)
                })?;
            }
            Ok(())
        })();
        // finally
        this._ready.set(Self::_isReady(this)?);
        this._minReady.set(Self::_isMinReady(this)?);
        this._evaluating.set(false);
        r?;
        if let Some(parent) = this._parent.get() {
            if wasReady != this._ready.get() || wasMinReady != this._minReady.get() { Self::_evaluate(&parent)? }
        }
        Ok(())
    }
}

/// `options?: { order?, collapsed? }`
#[derive(Clone, Default)]
pub struct RevealOrderOptions {
    pub order: Option<OrderAccessor>,
    pub collapsed: Option<BoolAccessor>,
}

/// The primitive behind `<Reveal>`: coordinates the order in which the Loading boundaries created directly inside
/// `fn` reveal their content (a nested `createRevealOrder` is a composite slot). `options.order`: `Sequential`
/// (default: front to back, the first unready slot showing its fallback), `Together` (all at once), `Natural` (each
/// on its own); `options.collapsed`: in a sequential group, the slots behind the frontier render nothing instead of
/// their fallbacks.
pub fn createRevealOrder<T>(f: impl FnOnce() -> R<T>, options: Option<RevealOrderOptions>) -> R<T> {
    install();
    let options = options.unwrap_or_default();
    let owner = createOwner(None, false)?;
    let parent = revealOf(&owner);
    let controller = Obj::new(RevealController::new(
        options.order.unwrap_or_else(SEQUENTIAL_ACCESSOR),
        options.collapsed.unwrap_or_else(FALSE_ACCESSOR),
    ));
    spreadContext(&owner, &[(REVEAL(), revealValue(Some(controller.clone())))]);
    runWithOwner(Some(owner), move || {
        let value = f()?;
        let c = controller.clone();
        let evaluateFn: ComputeFn = Func::from_rc(Rc::new(move |_: Option<Value>| {
            (c._order)()?;
            (c._collapse)()?;
            RevealController::_evaluate(&c)?;
            Ok(Value::undefined())
        }) as Rc<dyn Fn(Option<Value>) -> R<Value>>);
        let _evaluate = computed(evaluateFn, None)?;
        // OBSERVE: `evaluate._name = "reveal order"`.
        if let Some(parent) = parent {
            RevealController::_register(&parent, Slot::Controller(controller.clone()))?;
            let c = controller.clone();
            cleanup(disposable(move || RevealController::_unregister(&parent, &Slot::Controller(c.clone()))), getOwner());
        }
        Ok(value)
    })
}

/// Module evaluation: `setRevealHooks(..)` — present exactly when something imports `createRevealOrder`; a Loading
/// boundary without one pays a null check. Runs once; `createRevealOrder` calls it (core.rs `init` should too:
/// `index.ts` imports this module).
pub fn install() {
    if INSTALLED.with(|c| c.replace(true)) { return }
    setRevealHooks(RevealHooks {
        _register: Func::from_rc(Rc::new(|c: &Obj<RevealController>, b: &B| RevealController::_register(c, Slot::Boundary(b.clone())))
            as Rc<dyn Fn(&Obj<RevealController>, &B) -> R<()>>),
        _unregister: Func::from_rc(Rc::new(|c: &Obj<RevealController>, b: &B| RevealController::_unregister(c, &Slot::Boundary(b.clone())))
            as Rc<dyn Fn(&Obj<RevealController>, &B) -> R<()>>),
        _changed: Func::from_rc(Rc::new(|c: &Obj<RevealController>| RevealController::_evaluate(c)) as Rc<dyn Fn(&Obj<RevealController>) -> R<()>>),
    });
}

// ---- what the cycle collector follows (natively)
#[cfg(not(limonite))]
mod trace {
    use super::*;
    use gcmodule::Tracer;
    impl Trace for Slot {
        fn trace(&self, t: &mut Tracer) { match self { Slot::Boundary(b) => b.trace(t), Slot::Controller(c) => c.trace(t) } }
        fn is_type_tracked() -> bool { true }
    }
    impl Trace for RevealController {
        fn trace(&self, t: &mut Tracer) { self._slots.trace(t); self._parent.trace(t) }
        fn is_type_tracked() -> bool { true }
    }
}
