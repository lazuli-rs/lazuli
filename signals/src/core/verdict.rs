//! Port of `src/core/verdict.ts`: verdicts, `latest(fn)` and `isPending(fn)`, the display-ahead reads (F-6, D-22,
//! D-23, D-25). A verdict reader runs in its holder's verdict lane: shown now, re-derived at the landing. The engine's
//! hooks are installed at load (`installVerdictHooks`, [`install`]).
#![allow(non_snake_case, dead_code)]
use super::constants::*;
use super::core::{
    adopter, bornInto, context, creatorPass, creatorReads, ext, isSame, joinPass, markLateLinker, prepareComputed,
    pullComputed, setAdopter, setVerdict, snapshotCaptureActive, spectating, strictRead, strictReadActive, tickBase,
    tracking, unflushedValue, verdict, VerdictFn,
};
use super::error::NotReadyError;
use super::graph::link;
use super::heap::{deleteFromHeap, enqueueSub};
use super::lanes::{ahead, heldMountUnder, isVerdict, keptGuess, screenOf, verdictLane, waiting};
use super::r#async::{handleAsync, notifyStatus, releaseFlightTeardown, settlePendingSource, Flight};
use super::scheduler::{
    blocked, clock, dirtyQueue, dropFlushTx, flushTransaction, globalQueue, guessing, heldRewrites, insertSubs,
    installVerdictHooks, joinFuture, list, passLane, pendingNodes, queuePendingNode, resolveTx, sameLane, schedule,
    setPassLane, stagedReaders, staleReader, txOf, GlobalQueue__marked, GlobalQueue__witnessMark, Tx,
};
use super::truth::{landed, latestOf};
use super::types::{AskedIn, N};
use super::{unported, Global, R};
use port::{Array, Func, Map, Next, Thrown, Value};
use std::cell::Cell;
use std::rc::Rc;

/// `NO_SNAPSHOT = {}`: one marker for the whole crate, core.rs's (it stores it; this file tests for it)
pub use super::core::NoSnapshot;
/// `NOT_PENDING = {}` where the TS hands the sentinel itself on as a value (to a comparator): equal to nothing else
#[derive(Clone, Copy, Debug)]
pub struct NotPending;
#[cfg(not(limonite))]
impl port::Trace for NotPending { fn is_type_tracked() -> bool { false } }
pub fn orNotPending(v: Option<Value>) -> Value { v.unwrap_or_else(|| Value::new(NotPending)) }

fn same(el: &N, a: &Value, b: &Value) -> R<bool> { isSame(el, a, b) }
/// `latestOf(el)`, `None` NOT_PENDING
fn latestV(el: &N) -> Option<Value> { latestOf(el) }
fn verdictFn() -> VerdictFn { Func::from_rc(Rc::new(|el: &N, c: Option<&N>| verdictValue(el, c))) }
/// A throw reached a hook the scheduler types as unable to throw: fails loudly until that hook returns `R`
fn hookThrew(hook: &str, _e: Thrown) -> ! { unported(&format!("scheduler.ts {hook} returning R (a throw reached it)")) }

/// `el._x?._inFlight` is a thenable
fn promiseInFlight(el: &N) -> bool { matches!(el._x.get().and_then(|x| x._inFlight.get()), Some(Flight::Promise(_))) }

/// The seam decides this reader's answer: it re-runs if the flush parks.
fn watchVerdict(c: &N, unanswered: bool) {
    if unanswered { c._flags.set(c._flags.get() | REACTIVE_PROBE_UNANSWERED) }
    stagedReaders.with(|s| s.push(c.clone()));
}

/// Seat the pass in the holder's verdict lane, unless it is already lane work or the hold's own work (D-25: a pass
/// the hold built reads plainly).
fn route(c: &N, t: &Tx) {
    if passLane.get().is_none()
        && c._flags.get() & (REACTIVE_JOINED | REACTIVE_STAGED_READ) == 0
        && !(c._config.get() & CONFIG_HELD_FRAME != 0 && bornInto(c, &resolveTx(t)))
    {
        setPassLane(Some(verdictLane(t)));
    }
    c._flags.set(c._flags.get() | REACTIVE_LANE_READ);
}

/// A verdict reader's plain read of a flight, served the committed value, still holds the frame on that flight
/// (D-23, D-25; #3458). True when the reader is served the committed value (not when that would tear, F-1, #3305,
/// nor for a reader born into the flight's hold, #4010).
fn observeFlight(c: &N, el: &N) -> bool {
    // Either read order holds the frame, a routed render effect too (D-25, S-52).
    if el._config.get() & CONFIG_INPUTS_PUBLISHED != 0 || (el._config.get() & CONFIG_HELD != 0 && bornInto(c, &txOf(el))) {
        return false;
    }
    // A derived store's derive with no reader is no display (F-3).
    if globalQueue()._running.get() && c._fam.get().map_or(true, |f| f.live.size() != 0) {
        joinFuture(None);
        if el._config.get() & CONFIG_HELD == 0 { queuePendingNode(el) }
        ahead.with(|a| if let Some(i) = a.index_of(c) { a.splice(i, 1, []); });
        verdictRead(c, &flushTransaction.get().unwrap(), true);
    }
    true
}

port::thread_local! {
    /// Which window is open, and whether an `isPending` probe found anything.
    pub static latestActive: Cell<bool> = const { Cell::new(false) };
    pub static probing: Cell<bool> = const { Cell::new(false) };
    pub static probeFound: Cell<bool> = const { Cell::new(false) };
}

/// A verdict read of a held node. A probe re-runs at the landing because nothing notifies its flip; `latest` needs
/// no re-run, the landing reaches it through its link.
fn verdictRead(c: &N, t: &Tx, plain: bool) {
    route(c, t);
    if plain { staleReader(c, t) }
    else if probing.get() && !t._reruns.len().checked_sub(1).and_then(|i| t._reruns.get(i)).is_some_and(|l| l.same(c)) {
        t._reruns.push(c.clone());
    }
}

/// A verdict read of a node staged this flush but not held: whether it will be held is the seam's decision. Before
/// anything has joined a hold, the reader re-runs if the flush parks, so a plain sync write never reads as pending
/// (F-9). `latest` opens no transaction for its answer (#4365).
fn provisionalVerdict(c: &N, notFinal: bool) {
    if let Some(ft) = flushTransaction.get() {
        if probing.get() && notFinal { probeFound.set(true) }
        verdictRead(c, &ft, false);
        if probing.get() && c._flags.get() & REACTIVE_STAGED_READ != 0 { watchVerdict(c, false) }
        return;
    }
    // Unanswered: a later plain read may route this pass, and the seam must not take that as the probe's answer.
    watchVerdict(c, !probing.get() || notFinal);
}

/// A re-ask of the answered question is quiet (F-9); so is a node pending only through quiet flights.
fn quietPending(el: &N) -> bool {
    let Some(x) = el._x.get() else { return false };
    if let Some(sources) = x._pendingSources.get() {
        let mut quiet = true;
        sources.for_each(|source| if !source._x.get().is_some_and(|x| x._reask.get()) { quiet = false });
        return quiet;
    }
    x._reask.get()
}

/// `isPending` of a held node with a committed value (F-9, D-23): a flight is not final unless quiet; a staging is
/// not final unless it is a quiet re-ask, equal to the shown (non-error) value, or read inside `latest`, whose view is
/// the proposal. Truthy when not final. (`_equals` is user code.)
fn heldNotFinal(owner: &N) -> R<bool> {
    if owner._statusFlags.get() & STATUS_PENDING != 0 && (!quietPending(owner) || heldBeneath(owner)?) { return Ok(true) }
    let Some(pending) = owner._pendingValue.get() else { return Ok(false) };
    let x = owner._x.get().unwrap();
    if latestActive.get() || x._reask.get() { return Ok(false) }
    if x._shownError.with(|e| e.is_some()) { return Ok(true) }
    match owner._equals.get() {
        None => Ok(true),
        Some(equals) => Ok(!equals(&owner._value.get(), &pending)?),
    }
}

/// While a re-ask flies, the error is still `latest`'s newest answer (D-22, D-41): throws it.
fn aheadError(el: &N) -> R<()> {
    if el._statusFlags.get() & STATUS_PENDING != 0 {
        let e = el._x.get().and_then(|x| x._aheadError.get().or_else(|| x._shownError.get()));
        if let Some(e) = e { return Err(e) }
    }
    Ok(())
}

/// A source holds an answer to a new question, so a quiet flight does not make `el` final (F-9).
fn heldBeneath(el: &N) -> R<bool> {
    let mut d = el._deps.get();
    while let Some(l) = d {
        let dep = &l._dep;
        if dep._config.get() & CONFIG_HELD != 0 && !dep._x.get().is_some_and(|x| x._reask.get()) {
            if let Some(pending) = dep._pendingValue.get() {
                if !same(dep, &dep._value.get(), &pending)? { return Ok(true) }
            }
        }
        d = l._nextDep.get();
    }
    Ok(false)
}

fn pendingVerdict(c: Option<&N>, el: &N) -> R<()> {
    if probing.get() && (!quietPending(el) || heldBeneath(el)?) { probeFound.set(true) }
    if let Some(c) = c {
        if tracking.get() {
            if el._config.get() & CONFIG_HELD != 0 { verdictRead(c, &txOf(el), false) }
            else if globalQueue()._running.get() {
                // `latest` of a flight is the committed value in every world (D-22), so the reader joins the verdict
                // lane now; a seam re-derive would ask its question twice (F-9, #4397). A probe in a transaction only
                // `latest` opened takes no landing re-run, which would reopen it every flush (#4661).
                if !probing.get() {
                    if c._flags.get() & REACTIVE_LANE_READ == 0 { ahead.with(|a| a.push(c.clone())) }
                    if flushTransaction.get().is_none() {
                        joinFuture(None);
                        flushTransaction.get().unwrap().latest.set(true);
                    }
                } else if let Some(ft) = flushTransaction.get().filter(|t| t.latest.get()) {
                    route(c, &ft);
                    return Ok(());
                }
                provisionalVerdict(c, false); // decided above
            }
        }
    }
    Ok(())
}

/// Mark the pass entering a window as a verdict reader (truthy: the window reads plainly). An untracked window is a
/// snapshot like any untracked read (D-23, #3946). A restarting first probing pass throws a `NotReadyError`.
fn markVerdictReader(window: u32) -> R<bool> {
    let c = creatorPass(context.get().as_ref());
    if let Some(c) = c {
        if tracking.get() {
            // A pass `reask` returned to the frame answers for the hold's world (D-25).
            if left.with(|l| l.has(&c)) {
                watchVerdict(&c, true);
                return Ok(true);
            }
            // A pass created by one that read a held or staged value has no screen and stays that world's (D-25,
            // #4341). A first probing pass that already joined a hold by a plain read restarts as a verdict reader,
            // so its reads agree in either order (D-25, #4777).
            let restart = adopter.get().is_some_and(|a| a.same(&c))
                && flushTransaction.get().is_some()
                && c._flags.get() & REACTIVE_JOINED != 0
                && c._config.get() & CONFIG_VERDICT == 0
                && c._statusFlags.get() & STATUS_UNINITIALIZED == 0;
            let flags = c._flags.get();
            let reads = creatorReads(&c, 0);
            let reads = if reads != 0 { reads } else { c._config.set(c._config.get() | CONFIG_VERDICT); 0 };
            c._flags.set(flags | REACTIVE_PROBED | REACTIVE_WINDOW | (window << WINDOW_KINDS) | reads);
            if restart && c._config.get() & CONFIG_VERDICT != 0 {
                // Parks the pass with no visible pending; its tail re-runs it this flush.
                setAdopter(None);
                dropFlushTx();
                c._flags.set(c._flags.get() | REACTIVE_MISSED_WAKE);
                c._loading.set(true);
                return Err(Thrown::traced(NotReadyError::new(None)));
            }
            // TEST: shadowWindow(c)
            // OBSERVE: `c._devWindows |= window` (1 `isPending`, 2 `latest`)
        }
    }
    Ok(false)
}

/// `latest(fn)`: what `fn` reads, as its newest answer (display-ahead).
pub fn latest<T>(f: impl FnOnce() -> R<T>) -> R<T> {
    if markVerdictReader(2)? { return f() }
    let prev = latestActive.get();
    let prevVerdict = verdict.get();
    latestActive.set(true);
    setVerdict(Some(verdictFn()));
    let r = f();
    latestActive.set(prev);
    setVerdict(prevVerdict);
    r
}

/// Reports whether what `fn` reads is still waiting on an update: `true` while any of it depends on a change in
/// flight (a write, or an async source producing a new value that has not landed), `false` once the latest value is
/// the one on screen. Tracked like any read. A read with no value yet is loading, not pending.
pub fn isPending<T>(f: impl FnOnce() -> R<T>) -> R<bool> {
    let plain = markVerdictReader(1)?;
    let prevProbing = probing.get();
    let prevFound = probeFound.get();
    let prevVerdict = verdict.get();
    probing.set(!plain);
    probeFound.set(false);
    if !plain { setVerdict(Some(verdictFn())) }
    let r = match f() {
        Ok(_) => Ok(probeFound.get()),
        Err(e) => {
            // A node with no answer suspends when owned and reads false unowned; a real error is swallowed and the
            // probe keeps what it found (D-23, S-51).
            if e.is::<NotReadyError>() && !probeFound.get() && context.get().is_some() { Err(e) }
            else {
                // Dev: the probe's own swallow is not a user catch (D-42).
                if cfg!(feature = "dev") { super::dev::forgetThrownRead() }
                Ok(probeFound.get())
            }
        }
    };
    probing.set(prevProbing);
    probeFound.set(prevFound);
    setVerdict(prevVerdict);
    r
}

/// A staged error throws (D-41); else the staging (callers check it is staged).
fn staged(el: &N) -> R<Value> {
    let v = el._pendingValue.get().expect("verdict.ts staged: the node has a staging");
    if el._config.get() & CONFIG_STAGED_ERROR != 0 { return Err(v.get::<Thrown>()) }
    Ok(v)
}

/// `latest` of a held node: the flushed staging; an unflushed rewrite re-runs its reader in the flush that carries
/// it (F-10).
fn heldLatest(el: &N, c: Option<&N>) -> R<Value> {
    let Some(u) = unflushedValue(el) else { return staged(el) };
    if let Some(c) = c { markLateLinker(c); }
    Ok(u)
}

/// The read inside a verdict window (D-22, D-23), off `read`'s hot path. Links and pulls like a plain read, then
/// answers by the node's state: a lane's node, a held node, a staging this flush, a flight, or an error.
fn verdictValue(el: &N, c: Option<&N>) -> R<Value> {
    let owner = el;
    let owned = c.is_some_and(|c| c._config.get() & CONFIG_CHILDREN_FORBIDDEN == 0);
    let tracked = owned && tracking.get();
    // A pulled memo's pass is its own, outside the window (D-25, #4366, #4429).
    let prevProbing = probing.get();
    let prevLatest = latestActive.get();
    probing.set(false);
    latestActive.set(false);
    setVerdict(None);
    prepareComputed(owner, false)?;
    if let Some(c) = c {
        if tracking.get() {
            link(el, c);
            // Record where this staging was asked, for `holdStaging` (#4544).
            if el._pendingValue.with(|p| p.is_some()) {
                ext(el)._askedIn.set(Some(if el._config.get() & CONFIG_HELD != 0 {
                    AskedIn::Transaction(txOf(el))
                } else {
                    match flushTransaction.get() { Some(t) => AskedIn::Transaction(t), None => AskedIn::Clock(clock.get()) }
                }));
            }
            if el.is_computed() { pullComputed(owner, c)? }
        }
    }
    setVerdict(Some(verdictFn()));
    latestActive.set(prevLatest);
    probing.set(prevProbing);
    // A hydration claim reads the server's frame, whole (F-1, #4570).
    let sv = if snapshotCaptureActive.get() && c.is_some_and(|c| c._config.get() & CONFIG_IN_SNAPSHOT_SCOPE != 0) {
        el._x.get().and_then(|x| x._snapshotValue.get())
    } else {
        None
    };
    let served = sv.is_some() && owner._statusFlags.get() & STATUS_ERROR == 0;
    // TEST: shadowExpect(c, el, tracking, latestActive ? 2 : 1, spectating, served)
    if served {
        let sv = sv.unwrap();
        let snapshot = if sv.is::<NoSnapshot>() { Value::undefined() } else { sv };
        let current = el._pendingValue.get().unwrap_or_else(|| el._value.get());
        if !current.strict_eq(&snapshot) { let c = c.unwrap(); c._flags.set(c._flags.get() | REACTIVE_SNAPSHOT_STALE) }
        // TEST: shadowActual(SLOT_SNAPSHOT)
        return Ok(snapshot);
    }
    // An `affects()` mark is a declared new question (F-9).
    if probing.get() && GlobalQueue__marked.get().is_some_and(|marked| marked(owner)) {
        probeFound.set(true);
        if tracked { if let Some(ft) = flushTransaction.get() { verdictRead(c.unwrap(), &ft, false) } }
    }
    if el._config.get() & CONFIG_OVERRIDE != 0
        && !(owner._statusFlags.get() & STATUS_ERROR != 0 && el._config.get() & CONFIG_GUESS == 0)
    {
        let l = txOf(el);
        let flying = owner._statusFlags.get() & STATUS_PENDING != 0 && !quietPending(owner);
        let guess = el._config.get() & CONFIG_GUESS != 0;
        // NOT_PENDING: born in the lane with no answer yet, so loading (F-9, #4363). (A guess: any value but it.)
        let v = if guess { Some(Value::undefined()) } else if latestActive.get() && !flying { latestV(el) } else { screenOf(el) };
        if let Some(v) = v {
            let inLane = passLane.get().is_some_and(|p| sameLane(&p, &l));
            let lp = l._parent.get().unwrap_or_else(|| l.clone());
            if tracked { verdictRead(c.unwrap(), &lp, false) }
            if guess {
                if probing.get()
                    && (flying
                        || (landed(el)
                            && match el._equals.get() {
                                None => true,
                                Some(equals) => !equals(&orNotPending(latestV(el)), &orNotPending(el._pendingValue.get()))?,
                            }))
                {
                    probeFound.set(true);
                }
                // A folded keyed arrangement reads its world whole; D-22's guess clause is not built for it.
                if latestActive.get() {
                    if let Some(folded) = l.folded.get() {
                        // TEST: shadowActual(landed(el) ? SLOT_P : SLOT_C)
                        return Ok(orNotPending(folded(None, el)?));
                    }
                }
                // TEST: shadowActual(SLOT_LV)
                return Ok(orNotPending(latestV(el)));
            }
            // A landed answer the lane has not shown is still pending (D-23, S-54), as is a parked frame flight of
            // its hold (#4365).
            if probing.get() && (flying || parkUp(&resolveTx(&lp))) {
                probeFound.set(true);
            } else if probing.get() && !inLane && l._held.get() && !el._x.get().unwrap()._shown.get() {
                if let Some(pending) = el._pendingValue.get() {
                    let differs = match el._equals.get() { None => true, Some(equals) => !equals(&el._value.get(), &pending)? };
                    if differs {
                        probeFound.set(true);
                        if tracked { staleReader(c.unwrap(), &l) }
                    }
                }
            }
            // TEST: shadowActual(latestActive && !flying ? SLOT_LV : SLOT_DV)
            return Ok(v);
        }
    }
    // Dev: strict-read scopes warn, but a verdict read of a pending node does not throw.
    if cfg!(feature = "dev") {
        if let Some(label) = strictRead.get() {
            if strictReadActive() {
                super::dev::warnStrictReadUntracked(&label, c.and_then(|c| c.id.get().to_option()), c.and_then(|c| c._name.get().to_option()), owner._name.get().to_option());
            }
        }
    }
    let uninitialized = owner._statusFlags.get() & STATUS_UNINITIALIZED != 0;
    if el._config.get() & CONFIG_HELD != 0 {
        if !uninitialized {
            let t = txOf(el);
            // A render effect run off a blocked verdict lane shows the committed value and re-derives at the reveal
            // (D-25, S-30).
            if tracked && !probing.get() && c.unwrap()._type.get() == EFFECT_RENDER && passLane.get().is_none() {
                if let Some(tv) = t._verdict.get().filter(|v| v._held.get()) {
                    if !flushTransaction.get().is_some_and(|f| f.same(&t)) {
                        staleReader(c.unwrap(), &tv);
                        // TEST: shadowActual(SLOT_C)
                        return Ok(el._value.get());
                    }
                }
            }
            // A pass that asks is display-ahead like any other (F-6, S-51).
            if tracked { verdictRead(c.unwrap(), &t, false) }
            // A pass the hold holds is the hold's work: its probe is final at the landing, never true beside the
            // fresh value (D-23, #4648). An async memo is not re-run, which would ask again (F-9).
            if probing.get() {
                if let Some(c) = c.filter(|c| c._config.get() & CONFIG_HELD != 0 && !c._x.get().unwrap()._transaction.get().is_some_and(|t| t._lane.get())) {
                    // In the landing flush the probe reads the landed world (F-1, #4662).
                    if el._pendingValue.with(|p| p.is_some()) && !blocked(&t) {
                        watchVerdict(c, false);
                        // TEST: shadowActual(SLOT_P)
                        return staged(el);
                    }
                    if c._x.get().unwrap()._q.get() == 0 { staleReader(c, &t) }
                } else {
                    if heldNotFinal(owner)? { probeFound.set(true) }
                    // Not held yet: re-run if the flush parks (D-23). Not an async or first pass, which would ask
                    // again (F-9).
                    if owned {
                        let c = c.unwrap();
                        if !tracked && !c._x.get().is_some_and(|x| x._q.get() != 0) && c._statusFlags.get() & STATUS_UNINITIALIZED == 0 {
                            watchVerdict(c, false);
                        }
                    }
                }
            }
            if latestActive.get() && el._pendingValue.with(|p| p.is_some()) {
                // A corrected shown guess stays `latest`'s value until the commit (D-34, #4689).
                if keptGuess(el) && blocked(&t) {
                    // TEST: shadowActual(SLOT_C)
                    return Ok(el._value.get());
                }
                // An action body reading another hold's proposal entangles with it (D-7).
                if !tracked && flushTransaction.get().is_some() && !globalQueue()._running.get() { joinFuture(Some(&t)) }
                // TEST: shadowActual(SLOT_P)
                return heldLatest(el, if tracked { c } else { None });
            }
            if latestActive.get() { aheadError(owner)? }
            // TEST: shadowActual(SLOT_C)
            return Ok(el._value.get());
        }
        // Born held: no committed value, so no verdict (F-9); `latest` shows the staging (D-22).
        if el._pendingValue.with(|p| p.is_some())
            && (owner._statusFlags.get() & STATUS_PENDING == 0 || (latestActive.get() && !probing.get()))
        {
            if probing.get() && owned { joinPass(c.unwrap(), el)? }
            // TEST: shadowActual(SLOT_P)
            return staged(el);
        }
    } else if let Some(pending) = el._pendingValue.get() {
        // A first answer re-asked in its own tick has a verdict (F-9, D-22); an error is no value (D-41).
        if owner._statusFlags.get() & STATUS_PENDING != 0
            && (!uninitialized || (probing.get() && el._config.get() & CONFIG_STAGED_ERROR == 0))
        {
            pendingVerdict(if tracked { c } else { None }, owner)?;
        }
        // Writes that net to the committed value are no proposal: final (D-8, #4485).
        else if tracked && globalQueue()._running.get() {
            match flushTransaction.get() {
                Some(ft) if !el.is_computed() && { let v = el._value.get(); pending.strict_eq(&v) && pending.object_is(&v) } => route(c.unwrap(), &ft),
                _ => provisionalVerdict(c.unwrap(), !latestActive.get() && !uninitialized),
            }
        }
        // An unflushed write is invisible (F-10); watch the flush that carries it (#3078).
        else if tracked && probing.get() { watchVerdict(c.unwrap(), false) }
        if latestActive.get() || uninitialized || (owned && !tracked) {
            // In a flush the staging is visible (F-10); outside one, re-run in the carrying flush.
            if globalQueue()._running.get() {
                // TEST: shadowActual(SLOT_P)
                return staged(el);
            }
            if let Some(c) = c { markLateLinker(c); }
        }
        // TEST: shadowActual(SLOT_C)
        return Ok(el._value.get());
    }
    if owner._statusFlags.get() & STATUS_PENDING != 0 {
        if !uninitialized {
            pendingVerdict(if tracked { c } else { None }, owner)?;
            if latestActive.get() { aheadError(owner)? }
            // TEST: shadowActual(SLOT_C)
            return Ok(el._value.get());
        }
        // As in `read`: an untracked read of a pending node still links.
        if let Some(c) = c { if !tracking.get() && !spectating.get() && !el.same(c) { link(el, c); } }
        return Err(owner._x.get().and_then(|x| x._error.get()).unwrap_or_else(|| Thrown::new(Value::undefined())));
    }
    if el.is_computed() && owner._statusFlags.get() & STATUS_ERROR != 0 { return Err(owner._x.get().unwrap()._error.get().unwrap()) }
    // TEST: shadowActual(SLOT_C)
    Ok(el._value.get())
}

/// An async memo with no window of its own (it read a verdict memo) is the hold's work while its flight is up, in a
/// lane, or re-asked: it drops the verdict posture and waits like any derivation (D-25, F-9; #3884, #4408). Called at
/// a pass's head and when `source` goes pending. Truthy: CONFIG_ASYNC stays set.
fn holdWork(n: &N, source: &N) -> bool {
    if n._config.get() & (CONFIG_ASYNC | CONFIG_OWN_PROBE) == CONFIG_ASYNC
        && (n._statusFlags.get() & STATUS_PENDING == 0
            || n._x.get().unwrap()._transaction.get().is_some_and(|t| t._lane.get())
            || source._flags.get() & REACTIVE_REASK != 0)
    {
        n._config.set(n._config.get() & !CONFIG_VERDICT);
        return true;
    }
    false
}

/// A derivation of a staged error carries it with the same frame, marked rather than re-run, so the frame its content
/// owns is kept (D-41, #4562). `EFFECT_TRACKED << 23` spans CONFIG_FRAME and every effect type.
fn stageMark(node: &N, el: &N) -> R<()> {
    if el._config.get() & CONFIG_STAGED_ERROR != 0
        && node._config.get() & (CONFIG_REDERIVE | CONFIG_STAGED_ERROR | (EFFECT_TRACKED << 23)) == 0
    {
        // Only a direct reader of the staged error carries it (#4640). A lane reader does not: the staged truth is
        // the hold's, shown at its reveal (F-1, F-11, D-34; #4751, #4841).
        let mut d = node._deps.get();
        while let Some(l) = d {
            let dep = &l._dep;
            let nodeTx = node._x.get().and_then(|x| x._transaction.get());
            if dep._config.get() & CONFIG_STAGED_ERROR != 0
                && !(nodeTx.as_ref().is_some_and(|t| t._lane.get())
                    && (dep._config.get() & CONFIG_GUESS == 0
                        || dep._x.get().unwrap()._transaction.get().is_some_and(|t| nodeTx.as_ref().is_some_and(|n| n.same(&t)))))
            {
                node._pendingValue.set(el._pendingValue.get());
                node._config.set(node._config.get() | CONFIG_STAGED_ERROR);
                queuePendingNode(node);
                // A derived store's readers re-derive from the staging (#4189).
                if let Some(f) = node._fam.get() { if let Some(st) = f.st.get() { st(&f, STATUS_ERROR, None)? } }
                return settlePendingSource(node, None);
            }
            d = l._nextDep.get();
        }
    }
    Ok(())
}

/// `el` was republished mainline with the value it had staged: a held reader whose only held read was `el` keeps its
/// pass and publishes as is (#4417).
fn keepReaders(el: &N) {
    let mut s = el._subs.get();
    while let Some(sl) = s {
        s = sl._nextSub.get();
        let r = &sl._sub;
        if r._config.get() & (CONFIG_HELD | CONFIG_STAGED) != (CONFIG_HELD | CONFIG_STAGED) || r._type.get() != 0 { continue }
        let mut d = r._deps.get();
        while let Some(l) = d.clone() {
            if l._dep.same(el) || l._dep._config.get() & CONFIG_HELD == 0 { d = l._nextDep.get() } else { break }
        }
        if d.is_some() { continue }
        // A mount a probing pass opened attaches at the landing, not now (D-25, S-46).
        if heldMountUnder(Some(r), None) { continue }
        deleteFromHeap(r, &dirtyQueue());
        r._flags.set(r._flags.get() & !(REACTIVE_DIRTY | REACTIVE_CHECK));
        r._config.set(r._config.get() & !CONFIG_HELD);
        queuePendingNode(r);
        insertSubs(r);
    }
}

/// A run the landing holds (lanes.ts `waiting`) runs next round with its held runs.
fn attachWaits(node: &N) -> bool {
    if waiting.get().is_some_and(|w| w.has(node)) {
        let bound = match node._boundRunEffect.get() {
            Some(b) => b,
            None => {
                // (traced: it holds the effect)
                let b: Func<dyn Fn(u32) -> R<()>> = Func::traced(node.clone(), super::effect::runEffect);
                node._boundRunEffect.set(Some(b.clone()));
                b
            }
        };
        globalQueue().enqueue(node._type.get(), bound, None);
        return true;
    }
    false
}

/// Whether a plain read of `el` is served the hold's staging. A pass that opened no window of its own inherits no
/// posture (D-25, #4544): it is the hold's work where it reads the hold's own sync write, unless a window asked of
/// that staging under the same hold (`_askedIn`). A frame reads the screen. `None`: a plain store key with no node,
/// decided by posture alone.
fn holdStaging(c: &N, el: Option<&N>) -> bool {
    let r = c._x.get().and_then(|x| x._readIn.get());
    let a = el.and_then(|el| el._x.get()).and_then(|x| x._askedIn.get());
    // (`resolveTx(.. ! )`: absent only where the TS would throw; then nothing matches it.)
    let h = el.and_then(|el| {
        let t = if el._config.get() & CONFIG_HELD != 0 { el._x.get().and_then(|x| x._transaction.get()) } else { flushTransaction.get() };
        t.map(|t| resolveTx(&t))
    });
    // A sync verdict memo's value staged this flush is read plainly, as the window inline would be (D-25, #4778).
    if let Some(el) = el {
        if c._type.get() == 0
            && passLane.get().is_none()
            && el.is_computed()
            && el._config.get() & (CONFIG_VERDICT | CONFIG_ASYNC | CONFIG_HELD | CONFIG_OVERRIDE) == CONFIG_VERDICT
        {
            return true;
        }
    }
    let Some(r) = r else { return false };
    if c._config.get() & (CONFIG_OWN_PROBE | CONFIG_FRAME) != 0 || c._flags.get() & (REACTIVE_WINDOW | REACTIVE_PROBE_UNANSWERED) != 0 {
        return false;
    }
    if let Some(el) = el {
        let ok = el._pendingValue.with(|p| p.is_some())
            && el._config.get() & (CONFIG_ASYNC | CONFIG_OVERRIDE) == 0
            && !matches!(a, Some(AskedIn::Clock(n)) if n == clock.get())
            && !matches!(&a, Some(AskedIn::Transaction(t)) if h.as_ref().is_some_and(|h| resolveTx(t).same(h)))
            && h.as_ref().is_some_and(|h| resolveTx(&r).same(h));
        if !ok { return false }
    }
    match passLane.get() {
        None => true,
        Some(pl) => {
            if pl._parent.get().unwrap()._verdict.get().is_some_and(|v| v.same(&pl)) { setPassLane(None); true } else { false }
        }
    }
}

port::thread_local! {
    /// Parked frame flights. When the seam re-derives a verdict reader in its lane, the frame pass's flight already
    /// asked the hold's question; the landing adopts it instead of asking again (F-9, D-25; #4365, #4393), at the
    /// reader's own turn in the next round (F-1), through a promise of its own.
    pub static armed: Array<N> = Array::new();
    /// Readers whose parked frame flight is up: the hold waits on it, however the lane pass came out (F-2, #3884).
    pub static parks: Array<N> = Array::new();
    /// Passes `reask` returned to the frame; truthy when the lane pass was unanswered.
    pub static left: Map<N, bool> = Map::new();
}

/// Parks `r`'s flight (`_parked`) when a reader on screen waits on it, judged as `blockedBy` does and before the
/// lane's passes replace the frame's pending (F-3, #4504).
fn park(r: &N, t: &Tx) {
    let x = r._x.get().unwrap();
    // (`r5` parks only a thenable flight.)
    let Some(Flight::Promise(p)) = x._inFlight.get() else { return };
    x._parked.set(Some(p.clone()));
    let done = {
        let (r, p) = (r.clone(), p.clone());
        Rc::new(move || {
            let i = parks.with(|a| a.index_of(&r));
            if let Some(i) = i {
                if r._x.get().unwrap()._parked.get().is_some_and(|q| q.same(&p)) {
                    parks.with(|a| { a.splice(i, 1, []); });
                    schedule();
                }
            }
        })
    };
    let mut waits = false;
    let mut i = 0;
    while !waits && i < t._nodes.len() {
        if let Some(n) = t._nodes.get(i) {
            if n._statusFlags.get() & STATUS_PENDING != 0 && (n.same(r) || pendingHasSource(&n, r)) {
                if n._type.get() == EFFECT_RENDER { waits = true }
                let mut s = n._subs.get();
                while let Some(l) = s.clone().filter(|_| !waits) {
                    let e = &l._sub;
                    if if e._type.get() == EFFECT_RENDER {
                        e._statusFlags.get() & STATUS_PENDING != 0 || e._flags.get() & REACTIVE_FRAME_READ != 0
                    } else {
                        e._config.get() & CONFIG_REDERIVE != 0 && e._statusFlags.get() == STATUS_PENDING
                    } {
                        waits = true;
                    }
                    s = l._nextSub.get();
                }
            }
        }
        i += 1;
    }
    if waits {
        parks.with(|a| if !a.includes(r) { a.push(r.clone()) });
        let d2 = done.clone();
        p.then(move |_| { done(); Ok(Next::Value(())) }, move |_| { d2(); Ok(Next::Value(())) });
    }
}
fn pendingHasSource(n: &N, s: &N) -> bool { n._x.get().and_then(|x| x._pendingSources.get()).is_some_and(|p| p.has(s)) }

fn parkUp(t: &Tx) -> bool {
    let mut i = parks.with(|a| a.len());
    while i > 0 {
        i -= 1;
        let Some(p) = parks.with(|a| a.get(i)) else { continue };
        let x = p._x.get().unwrap();
        let l = x._transaction.get();
        if x._parked.with(|q| q.is_none()) || p._flags.get() & REACTIVE_DISPOSED != 0 {
            parks.with(|a| { a.splice(i, 1, []); });
        } else if l.is_some_and(|l| l._lane.get() && resolveTx(&l._parent.get().unwrap()).same(t)) {
            return true;
        }
    }
    false
}

/// A write the hold took reached lane member `c` while the hold waits on a parked flight of it: that flight answers
/// a superseded question, so the new one is asked now by returning `c` (and the lane members it reads) to the frame
/// (F-2, F-9, D-25; #3884).
fn reask(c: &N, l: &Tx, cur: &N) {
    if left.with(|m| m.has(c)) { return }
    let i = parks.with(|a| a.index_of(c));
    let Some(i) = i else {
        if c._type.get() == 0 && c._x.get().and_then(|x| x._transaction.get()).is_some_and(|t| t.same(l)) {
            let mut s = c._subs.get();
            while let Some(sl) = s { reask(&sl._sub, l, cur); s = sl._nextSub.get(); }
        }
        return;
    };
    parks.with(|a| { a.splice(i, 1, []); });
    leave(c, l, cur);
}

/// Seat a lane pass from its first read.
fn seat(r: &N, t: &Tx) {
    list(r, &verdictLane(t));
    r._flags.set(r._flags.get() | REACTIVE_LANE_DIRTY);
}

fn leave(c: &N, l: &Tx, cur: &N) {
    let x = c._x.get().unwrap();
    left.with(|m| m.set(c.clone(), !x._shown.get() && c._statusFlags.get() & STATUS_PENDING != 0));
    x._shown.set(false);
    x._transaction.set(None);
    x._parked.set(None);
    c._pendingValue.set(None);
    c._config.set(c._config.get() & !(CONFIG_OVERRIDE | CONFIG_VERDICT));
    if !c.same(cur) {
        c._flags.set(c._flags.get() | REACTIVE_DIRTY);
        enqueueSub(c);
    }
    let mut d = c._deps.get();
    while let Some(dl) = d {
        let n = &dl._dep;
        if n.is_computed() && n._x.get().and_then(|x| x._transaction.get()).is_some_and(|t| t.same(l)) && !left.with(|m| m.has(n)) {
            leave(n, l, cur);
        }
        d = dl._nextDep.get();
    }
}

/// `adoptParked(r, visit?)`: 2 asks again over a parked flight; another visit adopts an armed one; none arms it.
fn adoptParked(r: &N, visit: Option<u32>) -> R<bool> {
    if visit == Some(2) {
        let l = r._x.get().unwrap()._transaction.get();
        if parks.with(|a| a.len()) != 0 && isVerdict(l.as_ref()) { reask(r, &l.unwrap(), r) }
        return Ok(false);
    }
    if visit.is_some_and(|v| v != 0) {
        let Some(i) = armed.with(|a| a.index_of(r)) else { return Ok(false) };
        armed.with(|a| { a.splice(i, 1, []); });
        let x = r._x.get().unwrap();
        let parked = x._parked.get().unwrap();
        deleteFromHeap(r, &dirtyQueue());
        r._flags.set(r._flags.get() & !(REACTIVE_DIRTY | REACTIVE_CHECK));
        x._parked.set(None);
        releaseFlightTeardown(r)?;
        // try { handleAsync(r, parked.then()) } catch {}
        let own = parked.then(|v| Ok(Next::Value(v)), Err);
        let _ = handleAsync(r, Value::new(Flight::Promise(own)), None, None);
        x._blocked.set(Some(true));
        notifyStatus(r, STATUS_PENDING, Some(Thrown::traced(NotReadyError::new(Some(r.clone())))))?;
        return Ok(true);
    }
    // A sync memo re-derived at a landing voids its readers' held runs: they re-run in the landing's frame (F-1).
    if !(r._type.get() != 0 || r._config.get() & CONFIG_ASYNC != 0) {
        let mut s = r._subs.get();
        while let Some(sl) = s {
            let e = &sl._sub;
            if e._type.get() != 0 && e._modified.get() {
                e._modified.set(false);
                enqueueSub(e);
            }
            arm(e);
            s = sl._nextSub.get();
        }
    }
    arm(r);
    Ok(false)
}

fn arm(r: &N) -> bool {
    if r._x.get().is_some_and(|x| x._parked.with(|p| p.is_some()))
        && r._flags.get() & (REACTIVE_DIRTY | REACTIVE_CHECK | REACTIVE_IN_HEAP) == 0
        && !armed.with(|a| a.includes(r))
    {
        armed.with(|a| a.push(r.clone()));
        return true;
    }
    false
}

/// The seam's park step (lanes.ts `laneSeams`, `lanesBlocked`). `r` set: its probe is unanswered, truthy when nothing
/// re-derives. `r` null: does hold `t` wait on a parked flight. Both null: the seam's end, clear.
fn r5(r: Option<&N>, t: Option<&Tx>) -> bool {
    let Some(r) = r else {
        if let Some(t) = t { return parkUp(t) }
        armed.with(|a| a.set_length(0));
        left.with(|m| m.clear());
        return false;
    };
    let t = t.unwrap();
    if promiseInFlight(r) {
        if !blocked(t) { return true }
        park(r, t);
        // Seated from its first read, so a plain read before its window does not ask again (D-25).
        seat(r, t);
    } else if blocked(t) {
        if left.with(|m| m.has(r)) { seat(r, t) }
        // Async memos over a sync reader: their frame flights are adopted too (F-9).
        let mut s = r._subs.get();
        while let Some(sl) = s {
            let n = &sl._sub;
            if promiseInFlight(n)
                && pendingHasSource(n, n)
                && n._config.get() & CONFIG_HELD != 0
                && txOf(n).same(t)
                // A flight asked over the screen is no frame question.
                && n._flags.get() & REACTIVE_FRAME_READ == 0
            {
                park(n, t);
                // An unanswered lane pass `reask` took asks again; nothing else would.
                if left.with(|m| m.get(n)) == Some(true) {
                    seat(n, t);
                    enqueueSub(n);
                }
            }
            s = sl._nextSub.get();
        }
    }
    false
}

/// At the flush: writes that net to the tick's start made no change (D-8), so readers with every source unchanged
/// leave the heap and ask nothing (F-9). Verdict readers still re-run. Done here rather than per write: an extra arm
/// in the setter cost it its inlining.
fn revert() -> R<()> {
    let nodes = pendingNodes.with(|p| p.clone());
    let mut i = 0;
    while i < nodes.len() {
        if let Some(n) = nodes.get(i) {
            // Netting writes are staged as the committed value itself, so only those reach the comparator. A
            // derivation's staging is an answer, not a write.
            if n._pendingValue.get().is_some_and(|p| p.strict_eq(&n._value.get()))
                && (!n.is_computed() || n._flags.get() & REACTIVE_MANUAL_WRITE != 0)
            {
                unwake(&n)?;
            }
        }
        i += 1;
    }
    // Held slots rewritten since the last flush are not in `pendingNodes` (F-10).
    let rewrites = heldRewrites.with(|h| h.clone());
    if rewrites.len() != 0 {
        let list = rewrites.splice(0, rewrites.len(), []);
        let mut i = 0;
        while i < list.len() { if let Some(n) = list.get(i) { unwake(&n)? } i += 1 }
    }
    Ok(())
}

fn unwake(n: &N) -> R<()> {
    let Some(pending) = n._pendingValue.get() else { return Ok(()) };
    if !same(n, &tickBase(n), &pending)? { return Ok(()) }
    let mut s = n._subs.get();
    while let Some(sl) = s {
        s = sl._nextSub.get();
        let sub = &sl._sub;
        if sub._flags.get() & REACTIVE_IN_HEAP == 0
            || sub._flags.get() & REACTIVE_MISSED_WAKE != 0
            || sub._config.get() & CONFIG_VERDICT != 0
        {
            continue;
        }
        let mut sameAll = true;
        let mut d = sub._deps.get();
        while let Some(dl) = d.clone().filter(|_| sameAll) {
            let dep = &dl._dep;
            let isFn = dep.is_computed();
            // A user write on a derivation counts as a written source (#4991).
            sameAll = !(isFn && dep._flags.get() & (REACTIVE_IN_HEAP | REACTIVE_DIRTY | REACTIVE_CHECK) != 0)
                && match dep._pendingValue.get() {
                    None => true,
                    Some(_) if isFn && dep._flags.get() & REACTIVE_MANUAL_WRITE == 0 => true,
                    Some(p) => same(dep, &tickBase(dep), &p)?,
                };
            d = dl._nextDep.get();
        }
        if sameAll {
            deleteFromHeap(sub, &dirtyQueue());
            sub._flags.set(sub._flags.get() & !(REACTIVE_DIRTY | REACTIVE_CHECK));
        }
    }
    Ok(())
}

/// A pass whose every source is at its committed value is a quiet re-ask (F-9). Not under a guess or in a lane, nor
/// with no committed value. Without `tail` (the pass's head), records `_aheadError` and returns false.
fn pass(el: &N, tail: bool) -> R<bool> {
    if !tail {
        // Not on the extension's literal: writing it on every `_x` would change its shape.
        el._x.get().unwrap()._aheadError.set(
            if el._config.get() & (CONFIG_STAGED_ERROR | CONFIG_HELD) == (CONFIG_STAGED_ERROR | CONFIG_HELD) {
                el._pendingValue.get().map(|v| v.get::<Thrown>())
            } else {
                None
            },
        );
        return Ok(false);
    }
    if guessing.get() || passLane.get().is_some() || el._statusFlags.get() & STATUS_UNINITIALIZED != 0 { return Ok(false) }
    let tail = el._depsTail.get();
    let mut d = el._deps.get();
    while let Some(l) = d {
        let dep = &l._dep;
        let moved = match dep._pendingValue.get() {
            Some(p) => !same(dep, &dep._value.get(), &p)?,
            None => dep.is_computed() && dep._statusFlags.get() & STATUS_PENDING != 0,
        };
        if moved { return Ok(false) }
        if tail.as_ref().is_some_and(|t| t.same(&l)) { break }
        d = l._nextDep.get();
    }
    Ok(true)
}

/// `GlobalQueue._witnessMark`: an `affects()` mark on a store record with no node (store/affects.ts).
fn witnessMark() {
    if probing.get() { probeFound.set(true) }
}

/// The module's load: `installVerdictHooks(observeFlight, holdWork, stageMark, keepReaders, attachWaits, holdStaging,
/// adoptParked, r5, revert, pass)` and `GlobalQueue._witnessMark = ..`.
pub fn install() {
    installVerdictHooks(
        Func::from_rc(Rc::new(observeFlight)),
        Func::from_rc(Rc::new(holdWork)),
        // (The store's `_fam.st` is the only throw `stageMark` could reach.)
        Func::from_rc(Rc::new(|n: &N, el: &N| if let Err(e) = stageMark(n, el) { hookThrew("stageMarkHook", e) })),
        Func::from_rc(Rc::new(keepReaders)),
        Func::from_rc(Rc::new(attachWaits)),
        Func::from_rc(Rc::new(holdStaging)),
        Func::from_rc(Rc::new(|r: &N, visit: Option<u32>| adoptParked(r, visit).unwrap_or_else(|e| hookThrew("laneAdoptHook", e)))),
        Func::from_rc(Rc::new(r5)),
        Func::from_rc(Rc::new(revert)),
        Func::from_rc(Rc::new(|el: &N, tail: bool| pass(el, tail).unwrap_or_else(|e| hookThrew("passHook", e)))),
    );
    GlobalQueue__witnessMark.set(Some(Func::from_rc(Rc::new(witnessMark))));
}
