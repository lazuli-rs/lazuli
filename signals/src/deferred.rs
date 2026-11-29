//! Port of `src/deferred.ts`: `createDeferred`, an async memo that may lag, but never leads (D-40,
//! docs/create-deferred.md).
//!
//! Once the node has a committed value, its own non-final work is invisible to the graph: its readers keep the
//! committed value and hold nothing, its landings are changes of their own, and only the verdict (`isPending`) and the
//! truth readers (`until`, `refresh`'s waiter) see the flight. Built from parts the engine already has:
//!
//! - **Read side: the loading window** (`_loading`, async.rs). Every pass of a node with a committed value opens the
//!   window before it asks, so a flight serves the committed value instead of throwing, and an unready source parks
//!   the node instead of pending it. `CONFIG_REDERIVE` makes a source going pending a question for the node's pass
//!   (which parks) rather than a status pushed through it to its readers.
//! - **Verdict: a mark** (affects-marks.ts) whose lifetime is the flight — started when a pass asks a new question (a
//!   `refresh()` re-ask is quiet, F-9), dropped at the landing, the rejection, a sync answer or the node's death.
//! - **Never leads:** a flight that lands while an input it read is held derived from that hold's world, so it lands
//!   into the hold (`holdNode`; `setSignal` stages it there).
//! - **Truth readers** wait the flight out (`GlobalQueue._lagging`, signals.rs `watch`).
//!
//! The module's load-time `GlobalQueue._lagging = ..` is [`install`], run at the first `createDeferred` (the hook
//! answers only while `lagging` is non-empty, which only `createDeferred` makes it).
use crate::affects::marks::{mark, repoll, unmark};
use crate::core::constants::*;
use crate::core::core::computed;
use crate::core::error::NotReadyError;
use crate::core::owner::{cleanup, getOwner};
use crate::core::r#async::{handleAsync, AsyncIterator, Flight, IterResult, IterStep};
use crate::core::scheduler::{holdNode, schedule, txOf, GlobalQueue__lagging};
use crate::core::types::{disposable, L, N};
use crate::core::{Global, R};
use crate::signals::{accessor, ComputeFunction, MemoOptions, SourceAccessor};
use port::{Func, Next, Out, Promise, Set, Slot, Thrown, Value};
use std::cell::Cell;
use std::rc::Rc;

port::thread_local! {
    /// Deferred nodes with a flight up.
    static lagging: Set<N> = Set::new();
    static INSTALLED: Cell<bool> = const { Cell::new(false) };
}
fn laggingSet() -> Set<N> { lagging.with(|s| s.clone()) }

/// `(c as any)._host?._fam?.node`: a store slot's family derive
fn storeFamilyNode(host: &Value) -> Option<N> {
    crate::store::target::asTarget(host).and_then(|t| t._fam.get()).and_then(|f| f.node.get())
}

/// The deferred node with a flight up that `c`'s value derives from, if any: `c` itself, or one reached through its
/// current dependencies.
fn lagOf(c: &N, seen: &Set<N>) -> Option<N> {
    if laggingSet().has(c) { return Some(c.clone()) }
    if seen.has(c) { return None }
    seen.add(c.clone());
    if c._config.get() & CONFIG_SLOT_NODE != 0 {
        let derive = c._host.get().and_then(|h| storeFamilyNode(&h)).unwrap_or_else(|| c.clone());
        return lagOf(&derive, seen);
    }
    // `undefined` (not recomputing: the whole list) is `None`; `null` (no validated prefix yet) is `Some(None)`
    let tail: Option<Option<L>> = if c._flags.get() & REACTIVE_RECOMPUTING_DEPS != 0 { Some(c._depsTail.get()) } else { None };
    if !matches!(tail, Some(None)) {
        let mut d = c._deps.get();
        while let Some(link) = d {
            let l = lagOf(&link._dep, seen);
            if l.is_some() { return l }
            if matches!(&tail, Some(Some(t)) if t.same(&link)) { break }
            d = link._nextDep.get();
        }
    }
    None
}

/// The module's load-time `GlobalQueue._lagging = ..`, run once.
pub fn install() {
    if INSTALLED.get() { return }
    INSTALLED.set(true);
    crate::affects_marks::install();
    GlobalQueue__lagging.set(Some(Func::from_rc(Rc::new(|c: &N| {
        if laggingSet().size() != 0 { lagOf(c, &Set::new()) } else { None }
    }) as Rc<dyn Fn(&N) -> Option<N>>)));
}

/// The state `createDeferred`'s closures share
struct Deferred {
    node: Slot<Option<N>>,
    /// The flight in force: a promise, a stream, or the error an unready source parked the node with. A `Value`
    /// compared by identity (`Value::same`): the result the compute returned, the wrapped iterator, or the error.
    flight: Slot<Option<Value>>,
    marked: Cell<bool>,
    answered: Cell<bool>,
}
impl Deferred {
    fn node(&self) -> N { self.node.get().expect("createDeferred: the node is set by its first pass") }
    /// The flight `r` is over. An async answer (`held`) arriving while an input is held lands into that hold first.
    fn land(&self, r: Option<Value>, held: bool) {
        let Some(r) = r else { return };
        if !self.flight.with(|f| f.as_ref().is_some_and(|f| f.same(&r))) { return }
        self.flight.set(None);
        let node = self.node();
        laggingSet().delete(&node);
        if held {
            let mut d = node._deps.get();
            while let Some(link) = d {
                if link._dep._config.get() & CONFIG_HELD != 0 {
                    holdNode(&node, &txOf(&link._dep));
                    break;
                }
                d = link._nextDep.get();
            }
        }
        if self.marked.get() {
            self.marked.set(false);
            unmark(&node);
            schedule();
        }
    }
    fn ask(&self, r: Value) {
        self.flight.set(Some(r));
        let node = self.node();
        laggingSet().add(node.clone());
        if !self.marked.get() && node._flags.get() & REACTIVE_REASK == 0 {
            self.marked.set(true);
            mark(&node);
            repoll(&node, None, None);
        }
    }
    /// Registers the flight and serves the pass's value: the committed one, or over a held landing the landing
    /// itself, which a lagging question does not replace (D-40) — restaged as the committed value, the hold's readers
    /// would re-derive against the old input.
    fn serve(&self, r: Value) -> R<Value> {
        let node = self.node();
        let v = handleAsync(&node, r, None, None)?;
        Ok(if node._config.get() & CONFIG_HELD != 0 && node._pendingValue.with(|p| p.is_some()) {
            node._pendingValue.get().unwrap()
        } else {
            v
        })
    }
}

/// Creates an async memo that may lag, but never leads. Before its first answer it is an ordinary async memo
/// (readers suspend to the nearest `<Loading>`). After it, a refetch holds nothing: readers keep the last committed
/// value until the new one lands, and the rest of the screen moves on without it; `isPending` reports the refetch, on
/// the node and on what derives from it. It never shows a value ahead of a held change; a rejected refetch errors
/// like any memo; `refresh(d)` is a quiet re-ask, and `await refresh(d)` and `until` wait for the landing. Combine
/// with `loadingValue` for a node that never suspends at all.
///
/// ```text
/// const rows = createDeferred(() => fetchRows(store.period));
/// ```
pub fn createDeferred(f: ComputeFunction, options: Option<&MemoOptions>) -> R<SourceAccessor> {
    install();
    let s = Rc::new(Deferred { node: Slot::new(None), flight: Slot::new(None), marked: Cell::new(false), answered: Cell::new(false) });
    let end = {
        let s = s.clone();
        disposable(move || {
            if s.node()._flags.get() & REACTIVE_DISPOSED != 0 { s.land(s.flight.get(), false) }
            Ok(())
        })
    };
    let node = computed(
        Func::from_rc(Rc::new(move |prev: Option<Value>| -> R<Value> {
            let node = getOwner().expect("createDeferred: a pass runs under its computed");
            s.node.set(Some(node.clone()));
            node._config.set(node._config.get() | CONFIG_REDERIVE);
            cleanup(end.clone(), getOwner());
            // Answered: the node has a real committed answer — not a first load, not a `loadingValue` window still
            // open (both are loading, F-9). Sticky, and read before this wrapper ever opens the window itself.
            let open = s.answered.get() || (node._statusFlags.get() & STATUS_UNINITIALIZED == 0 && !node._loading.get());
            s.answered.set(open);
            if open {
                node._loading.set(true);
                node._config.set(node._config.get() | CONFIG_LAGS);
            }
            let attempt = (|| -> R<Value> {
                let r = f(prev)?;
                if open && r.is::<Flight>() {
                    match r.get::<Flight>() {
                        Flight::Promise(p) => {
                            s.ask(r.clone());
                            let (s1, s2, r1, r2) = (s.clone(), s.clone(), r.clone(), r.clone());
                            let _ = p.then(
                                move |_: Value| -> Out<Value> { s1.land(Some(r1), true); Ok(Next::Value(Value::undefined())) },
                                move |_: Thrown| -> Out<Value> { s2.land(Some(r2), true); Ok(Next::Value(Value::undefined())) },
                            );
                            return s.serve(r);
                        }
                        Flight::Iterable(iterate) => {
                            // A stream's flight ends at its first yield (or its end).
                            let it = iterate()?;
                            let first = Rc::new(Cell::new(true));
                            // `s` of the TypeScript: the wrapped iterator, as the flight's identity
                            let sv: Rc<Slot<Option<Value>>> = Rc::new(Slot::new(None));
                            let done = {
                                let (st, sv) = (s.clone(), sv.clone());
                                Rc::new(move || st.land(sv.get(), true))
                            };
                            let next = {
                                let (it, done) = (it.clone(), done.clone());
                                // Registered ahead of the engine's own reaction to the same promise, as for a plain
                                // flight: verdict and value in one flush.
                                Func::from_rc(Rc::new(move || -> R<IterStep> {
                                    let p = (it.next)()?;
                                    if first.get() {
                                        first.set(false);
                                        match &p {
                                            IterStep::Later(p) => {
                                                let (d1, d2) = (done.clone(), done.clone());
                                                let _ = p.then(
                                                    move |_: IterResult| -> Out<Value> { d1(); Ok(Next::Value(Value::undefined())) },
                                                    move |_: Thrown| -> Out<Value> { d2(); Ok(Next::Value(Value::undefined())) },
                                                );
                                            }
                                            IterStep::Ready(_) => done(),
                                        }
                                    }
                                    Ok(p)
                                }) as Rc<dyn Fn() -> R<IterStep>>)
                            };
                            // `return: v => it.return?.(v) ?? Promise.resolve({ done: true, value: v })`
                            let ret = {
                                let it = it.clone();
                                Func::from_rc(Rc::new(move || -> R<Option<Promise<IterResult>>> {
                                    let returned = match &it.r#return { Some(r) => r()?, None => None };
                                    Ok(Some(returned.unwrap_or_else(|| Promise::resolve(IterResult { done: true, value: Value::undefined() }))))
                                }) as Rc<dyn Fn() -> R<Option<Promise<IterResult>>>>)
                            };
                            let wrapped = AsyncIterator { next, r#return: Some(ret) };
                            sv.set(Some(Value::new(wrapped.clone())));
                            s.ask(sv.get().unwrap());
                            let iterable = Func::from_rc(Rc::new(move || Ok(wrapped.clone())) as Rc<dyn Fn() -> R<AsyncIterator>>);
                            return s.serve(Value::new(Flight::Iterable(iterable)));
                        }
                    }
                }
                s.land(s.flight.get(), false);
                Ok(r)
            })();
            match attempt {
                Ok(v) => Ok(v),
                Err(e) => {
                    // The wrapping form: an unready source parks the node in the window, and the wait is its flight
                    // until the source's settle re-runs it.
                    if open && e.is::<NotReadyError>() { s.ask(Value::new(e.clone())) } else { s.land(s.flight.get(), false) }
                    Err(e)
                }
            }
        })),
        options,
    )?;
    Ok(accessor(node))
}
