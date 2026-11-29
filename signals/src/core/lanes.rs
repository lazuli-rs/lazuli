//! Port of `src/core/lanes.ts`: the lane engine. A lane is "a new base of a transition": the sub-frame an optimistic
//! write opens in the transition of the frame it is made in. It sees the screen plus its own guesses, breaks out of
//! the parent's hold (its effects run now), holds itself if its own derivations hit async, and ends when the parent
//! lands. Two places per node: `_value` is what the screen shows, `_pendingValue` what its hold will commit.
//! Installed on `GlobalQueue` when something imports it (`createOptimistic`, or verdict.ts).
//!
//! Values: `Option<Value>` where `NOT_PENDING` (`None`) can come back, as scheduler.rs.
#![allow(non_snake_case, dead_code, unused_variables)]
use super::constants::*;
use super::core::{bornInto, creatorReads, ext, stagedRead, tracking};
use super::error::NotReadyError;
use super::heap::enqueueSub;
use super::owner::disposeChildren;
use super::r#async::{removePendingSource, settlePendingSource};
use super::scheduler::*;
use super::truth::{covers, underOf};
use super::types::{Disposal, N};
use super::{Global, R};
use port::{Array, Func, Obj, Set, Slot, Thrown, Trace, TypeError, Value, WeakMap, WeakSet};
use std::cell::Cell;
use std::rc::Rc;

/// `export { latestOf }` (truth.ts)
pub use super::truth::latestOf;

/// `guessWriteHook`: a write landing on a guess, judged against the guess or held beneath it (guesses.ts)
pub type GuessWriteFn = Func<dyn Fn(&N, Value) -> R<()>>;

/// `[flight, gen]`: the flight a lane pass was served the committed value of, and the pass (`_depGen`)
#[derive(Clone)]
pub struct Served(pub N, pub u32);

/// A pass left a shown lane (`laneStage`): the node's notify stamp (`_notifiedAt`), never negative once it notifies
/// (`insertSubs` overwrites it). The seam wakes its readers (#3892).
pub const LEFT_SHOWN: i32 = -2;

port::thread_local! {
    /// Live lanes (parented). Scanned at every seam while non-empty.
    pub static lanes: Array<Tx> = Array::new();
    /// This module's copy of scheduler.ts `guessing` (foldable when bundles split the two modules).
    static guessed: Cell<bool> = const { Cell::new(false) };
    pub static guessWriteHook: Slot<Option<GuessWriteFn>> = const { Slot::new(None) };
    /// Shown guesses a correction re-homed into their hold (D-34): the slot's value for the screen and untracked
    /// reads until that hold lands. Each keeps the hold open on its own flight (`lanesBlocked`).
    pub static marked: WeakSet<N> = WeakSet::new();
    /// #4788: the lanes whose guesses an action read imperatively, each with the reading action's question, as
    /// `[l, question, ..]`.
    pub static readGuesses: Array<Mixed> = Array::new();
    /// Mounts a probing pass opened and a hold holds (CONFIG_MOUNT_AHEAD): collected, pruned as they attach.
    static aheadMounts: Array<N> = Array::new();
    /// Parents whose lane revealed this seam with readers to re-derive there (#4393).
    static revealing: Array<Tx> = Array::new();
    /// The lanes alive before this seam's guesses opened theirs (a prefix of `lanes`).
    static judged: Cell<usize> = const { Cell::new(0) };
    /// The effects that derive plainly from a landing that re-derives a stale reader (#4677). Dropped at the end of
    /// the round's effect phase.
    pub static waiting: Slot<Option<Set<N>>> = const { Slot::new(None) };
    /// Each lane pass served a flight's committed value: that flight, and the pass (#4927).
    static served: WeakMap<N, Served> = WeakMap::new();
    /// This flush's verdict readers that read a flight ahead of the frame (#4661, the seam).
    pub static ahead: Array<N> = Array::new();
    /// Render effects that read a verdict and entered a lane before its seam (#4284).
    static entered: Array<N> = Array::new();
}

/// `arr.some(f)`
fn some<T: Clone + Trace>(a: &Array<T>, mut f: impl FnMut(&T) -> bool) -> bool {
    let mut i = 0;
    while i < a.len() {
        if let Some(x) = a.get(i) { if f(&x) { return true } }
        i += 1;
    }
    false
}
/// `l._parent!`
fn parentOf(l: &Tx) -> Tx { l._parent.get().unwrap() }
/// `(l._links || [l])`
fn groupOf(l: &Tx) -> Vec<Tx> {
    match l._links.get() {
        Some(g) => { let mut v = Vec::new(); g.for_each(|x| v.push(x)); v }
        None => vec![l.clone()],
    }
}
/// `x._pendingFirstChild !== null || x._pendingDisposal !== null`
fn hasParkedFrame(n: &N) -> bool {
    n._x.get().is_some_and(|x| x._pendingFirstChild.with(|c| c.is_some()) || x._pendingDisposal.with(|d| !matches!(d, Disposal::None)))
}

pub fn newLane(parent: &Tx) -> Tx {
    let l = newTransaction(true, Some(parent.clone()));
    arr(&lanes).push(l.clone());
    l
}

/// `v` is lane `l`'s value of `n` from now: a guess goes to the lane's record (revealed at once when the lane has
/// shown, unless `wait`: a shown guess re-asked reveals with its lane's passes, F-1, S-30).
pub fn setLaneValue(n: &N, l: &Tx, v: Value, wait: bool) {
    let x = n._x.get().unwrap();
    if n._config.get() & CONFIG_GUESS != 0 {
        covers.with(|c| c.set(n.clone(), v));
        if !wait && (l._shown.get() || x._shown.get()) { reveal(n) }
    } else if l._shown.get() || x._shown.get() {
        n._value.set(v);
        x._shown.set(true);
        if n._statusFlags.get() & STATUS_UNINITIALIZED != 0 { n._statusFlags.set(n._statusFlags.get() & !STATUS_UNINITIALIZED) }
    } else {
        n._pendingValue.set(Some(v));
    }
}
/// A guess leaves its lane's record for the screen; with no truth held beneath it, what it showed over is staged as
/// its revert: the revert is its hold's write (F-11).
pub fn reveal(n: &N) {
    let g = covers.with(|c| c.get(n));
    covers.with(|c| c.delete(n));
    let x = n._x.get().unwrap();
    if n._pendingValue.with(|p| p.is_none()) {
        n._pendingValue.set(Some(n._value.get()));
        x._revert.set(true);
    }
    n._value.set(g.unwrap_or_else(Value::undefined));
    x._shown.set(true);
    if n._statusFlags.get() & STATUS_UNINITIALIZED != 0 { n._statusFlags.set(n._statusFlags.get() & !STATUS_UNINITIALIZED) }
}
/// What the screen shows of a node: NOT_PENDING (`None`) when nothing (uninitialized).
pub fn screenOf(el: &N) -> Option<Value> {
    if el._statusFlags.get() & STATUS_UNINITIALIZED != 0 { None } else { Some(el._value.get()) }
}
/// A truth landed beneath a guess: the parent's staging, held for its landing (A18, A24). `None`: NOT_PENDING.
pub fn landBeneath(n: &N, truth: Option<Value>) {
    n._pendingValue.set(truth);
    n._x.get().unwrap()._revert.set(false);
    n._config.set(n._config.get() | CONFIG_HELD);
}

/// A guess was written (guesses.ts `optimisticWrite`).
pub fn armGuessed() { guessed.set(true) }
pub fn installGuessLayer(write: GuessWriteFn) { guessWriteHook.set(Some(write)) }
/// A shown guess a correction re-homed into its hold: the screen's and untracked reads' value until the commit
/// (D-34, #4689).
pub fn keptGuess(n: &N) -> bool { guessed.get() && marked.with(|m| m.has(n)) }
/// `n`'s readers are stale readers of `t` (re-derived at its landing).
pub fn rerun(n: &N, t: &Tx) {
    let mut s = n._subs.get();
    while let Some(l) = s { staleReader(&l._sub, t); s = l._nextSub.get() }
    // A store's guess carrier: the readers of the keys it changed read their leaves.
    if n._config.get() & CONFIG_SLOT_NODE != 0 { if let Some(h) = GlobalQueue__slotRerun.get() { h(n, t) } }
}
/// A guess's own truth is in flight: its refetch, or a store leaf's family derive (A17).
pub fn inFlight(n: &N) -> bool {
    n._statusFlags.get() & STATUS_PENDING != 0
        || (n._config.get() & CONFIG_SLOT_NODE != 0 && GlobalQueue__slotFlight.get().is_some_and(|f| f(n)))
}

/// The running pass read lane `l`'s work as a derivation: it is `l`'s — or, already another lane's, the two lanes
/// are linked (#3335, #2912). R: a staged read can throw (core.ts `stagedRead`, #4859).
pub fn enterLane(l: &Tx, c: &N) -> R<()> {
    c._flags.set(c._flags.get() | REACTIVE_LANE_READ);
    let f = c._flags.get();
    let p = passLane.get();
    match p {
        None => {
            let verdict = isVerdict(Some(l));
            // A verdict lane's value read by a derivation that read the frame's staging or joined its hold (or a
            // pass created by one), by a member of a frame a held pass built, or by a pass that re-entered its hold:
            // the read does not break it out (D-25, D-26, D-27, #4399, #4050).
            let hold: Tx;
            let stays = verdict
                && (creatorReads(c, if c._type.get() != 0 { c._type.get() } else { f }) != 0
                    || {
                        let h = resolveTx(&parentOf(l));
                        hold = h.clone();
                        c._config.get() & (CONFIG_HELD | CONFIG_VERDICT | CONFIG_FRAME | CONFIG_LAGS | CONFIG_OVERRIDE) == CONFIG_HELD
                            && txOf(c) != h
                    }
                    || (c._config.get() & CONFIG_HELD_FRAME != 0 && bornInto(c, &hold)));
            if !stays {
                setPassLane(Some(l.clone()));
                // The pass read a held write before its first lane read: lane work sees the screen — the seam
                // re-derives it on the committed world next round (#3969, #4336).
                if f & REACTIVE_STAGED_READ != 0 && (guessed.get() || verdict || f & REACTIVE_JOINED != 0) { stagedRead(c, None)? }
            }
        }
        Some(p) if sameLane(&p, l) => setPassLane(Some(l.clone())),
        Some(p) => {
            linkLanes(&p, l);
            setPassLane(Some(l.clone()));
        }
    }
    Ok(())
}
/// Is `l` a verdict lane (its parent's `_verdict`)? False for none.
pub fn isVerdict(l: Option<&Tx>) -> bool {
    l.is_some_and(|l| l._parent.get().and_then(|p| p._verdict.get()).is_some_and(|v| v == *l))
}
/// One link group (a shared array) for both lanes' groups.
fn linkLanes(a: &Tx, b: &Tx) {
    let ga = match a._links.get() {
        Some(g) => g,
        None => { let g = Obj::new(Array::new()); g.push(a.clone()); a._links.set(Some(g.clone())); g }
    };
    let gb = b._links.get();
    if gb.as_ref() == Some(&ga) { return }
    match gb {
        None => { ga.push(b.clone()); b._links.set(Some(ga)) }
        Some(gb) => {
            let mut i = 0;
            while i < gb.len() {
                let k = gb.get(i).unwrap();
                ga.push(k.clone());
                k._links.set(Some(ga.clone()));
                i += 1;
            }
        }
    }
}
/// A linked lane blocked on its own account blocks the group — `blocked(k)` without the group recursion.
fn linkBlocked(l: &Tx) -> bool {
    if let Some(g) = l._links.get() {
        let mut i = 0;
        while i < g.len() {
            let k = g.get(i).unwrap();
            if k != *l && (k._open.get() != 0 || ownFlights(&k) || nestedBlocked(&k)) { return true }
            i += 1;
        }
    }
    false
}
fn unlink(l: &Tx) {
    let Some(g) = l._links.get() else { return };
    if let Some(k) = g.index_of(l) { g.splice(k, 1, std::iter::empty()); }
    l._links.set(None);
}

/// Verdicts: `isPending` and `latest` are optimistic state the system supplies — the verdict lane of `t`, opened
/// on first need.
pub fn verdictLane(t: &Tx) -> Tx {
    match t._verdict.get() {
        Some(v) => v,
        None => { let v = newLane(t); t._verdict.set(Some(v.clone())); v }
    }
}

/// A lane pass's node: listed, carrying the lane's value from now (true); or the pass left the lane (false: its
/// result is the frame's, #3698). `errored`: the pass has no answer, or the node gone pending.
pub fn laneStage(el: &N, l: &Tx, create: bool, errored: &LaneErrored) -> bool {
    let mut errored = errored.clone();
    // F-2's producer clause (S-57): a pass this flush dirtied that ran as a lane's and asked.
    if !create && el._statusFlags.get() & STATUS_PENDING != 0 && el._flags.get() & REACTIVE_STAGED_READ != 0 {
        // Pending on a flight it waits on as the frame's work, with none of the lane's world read: it left the
        // lane (F-4).
        if el._flags.get() & REACTIVE_LANE_READ == 0 && el._config.get() & CONFIG_ASYNC == 0 { errored = LaneErrored::False }
        else { laneWait(el, l) }
    }
    if !(create || errored.is() || el._flags.get() & REACTIVE_LANE_READ != 0 || el._config.get() & CONFIG_GUESS != 0) {
        if let Some(x) = el._x.get() {
            if let Some(tx) = x._transaction.get().filter(|t| t._lane.get()) {
                // Left a shown lane: the seam wakes the readers (#3892, #4367).
                if tx._shown.get()
                    && el._statusFlags.get() & STATUS_PENDING == 0
                    && (flushTransaction.get().is_none() || !blocked(&resolveTx(&parentOf(&tx))))
                {
                    el._notifiedAt.set(LEFT_SHOWN);
                }
                x._shown.set(false);
                x._transaction.set(None);
            }
            // The lane's staging of it is void, and so is what its readers derived from it (#4990).
            if el._pendingValue.with(|p| p.is_some()) { insertSubs(el) }
            el._pendingValue.set(None);
        }
        el._config.set(el._config.get() & !(CONFIG_OVERRIDE | CONFIG_HELD | CONFIG_HELD_FRAME));
        // A store derive's pass: the leaves it wrote in the lane's seat leave with it (F-1, D-33).
        if guessed.get() {
            let mut i = 0;
            while i < l._nodes.len() {
                let n = l._nodes.get(i).unwrap();
                i += 1;
                if crate::store::store::hostFamilyNode(&n).is_some_and(|f| f.same(el))
                    && n._x.get().and_then(|x| x._transaction.get()).is_some_and(|t| t.same(l))
                {
                    let v = n._pendingValue.get();
                    laneStage(&n, l, false, &LaneErrored::False);
                    if let Some(v) = v { queuePendingNode(&n); n._pendingValue.set(Some(v)) }
                }
            }
        }
        return false;
    }
    if el._type.get() == 0 {
        if el._config.get() & CONFIG_OVERRIDE == 0 {
            // A hold's staging of it is void in a guess lane: its readers re-derive (#4825, #4378); a verdict lane's
            // display-ahead pass leaves the frame's question with its readers (S-51).
            if el._config.get() & CONFIG_HELD != 0 && el._pendingValue.with(|p| p.is_some()) && parentOf(l)._verdict.get().as_ref() != Some(l) {
                insertSubs(el);
            }
            el._pendingValue.set(None);
            el._config.set((el._config.get() & !(CONFIG_HELD | CONFIG_HELD_FRAME)) | CONFIG_OVERRIDE);
            ext(el);
        }
        // A written guess whose own pass is the lane's work is confirmed or corrected by the lane. Another hold's
        // guess on this slot: the two holds merge (D-33, D-34).
        let gt = if guessed.get() && el._config.get() & CONFIG_GUESS != 0 { xTx(el).filter(|t| t._lane.get()) } else { None };
        if let Some(gt) = gt.filter(|gt| resolveTx(&parentOf(gt)) != resolveTx(&parentOf(l))) {
            let h = resolveTx(&parentOf(&gt));
            merge(&resolveTx(&parentOf(l)), &h);
            l.over.set(Some(resolveTx(&h)));
            l._held.set(true);
            return false;
        } else if !errored.is() {
            // No longer a guess: what it waited to show and what it would have reverted to are void.
            if guessed.get() && el._config.get() & CONFIG_GUESS != 0 {
                covers.with(|c| c.delete(el));
                let x = el._x.get().unwrap();
                if x._revert.get() { el._pendingValue.set(None); x._revert.set(false) }
            }
            el._config.set(el._config.get() & !CONFIG_GUESS);
        }
    }
    // A leaf left waiting on the lane's flight runs its next pass as the lane's (A31, A17; #3766), unless its seat
    // is its frame's: held (A29), or its own mainline pass is running (#4998, D-2, F-1).
    else if errored.is() {
        if let LaneErrored::Node(e) = &errored {
            if (el._config.get() & CONFIG_HELD != 0
                || (e._statusFlags.get() & STATUS_UNINITIALIZED == 0 && el._flags.get() & REACTIVE_RECOMPUTING_DEPS != 0))
                && !xTx(el).is_some_and(|t| t._lane.get())
            {
                queuePendingNode(el);
                return false;
            }
        }
        el._flags.set(el._flags.get() | REACTIVE_LANE_DIRTY);
    }
    list(el, l);
    true
}

/// A lane's end: `into` `None`, the parent landed (its values are the truth); otherwise it dissolves into `into` (a
/// correction: its values are void, what it showed stays the screen). `except` is skipped.
pub fn dissolveLane(l: &Tx, into: Option<&Tx>, except: Option<&N>) -> R<()> {
    let ls = arr(&lanes);
    if let Some(k) = ls.index_of(l) { ls.splice(k, 1, std::iter::empty()); }
    unlink(l);
    // Its verdicts end with it.
    if let Some(v) = l._verdict.get() {
        l._verdict.set(None);
        if arr(&lanes).includes(&v) { dissolveLane(&v, None, None)? }
    }
    let mut i = 0;
    while i < l._nodes.len() {
        let n = l._nodes.get(i).unwrap();
        i += 1;
        let x = n._x.get().unwrap();
        // A member disposed since it joined the lane is no reader any more (F-3, D-11, #3024, #4613).
        if except == Some(&n) || x._transaction.get().as_ref() != Some(l) || n._flags.get() & REACTIVE_DISPOSED != 0 { continue }
        let effect = n._type.get();
        let guess = n._config.get() & CONFIG_GUESS;
        // What the screen shows of it.
        let shown = n._value.get();
        // A guess's truth: a landing held beneath it, else the value it covered.
        let truth = if guess != 0 { underOf(&n) } else { None };
        n._config.set(n._config.get() & !(CONFIG_OVERRIDE | CONFIG_GUESS));
        x._shown.set(false);
        x._revert.set(false);
        covers.with(|c| c.delete(&n));
        match into {
            None => {
                // The parent landed: a guess lands the truth beneath it or reverts; a derivation's latest commits
                // (#3648, #3651, #3305; D-22, A19 exc. 1).
                x._transaction.set(None);
                if guess != 0 { n._pendingValue.set(truth) }
                commitPendingNode(&n)?;
                if effect == 0 {
                    if n._flags.get() & (REACTIVE_IN_HEAP | REACTIVE_DIRTY | REACTIVE_CHECK) != 0 || n._statusFlags.get() & STATUS_PENDING != 0 {
                        n._config.set(n._config.get() | CONFIG_INPUTS_PUBLISHED);
                    }
                    let same = match n._equals.get() { Some(eq) => eq(&shown, &n._value.get())?, None => false };
                    if !same { insertSubs(&n) }
                }
                // A stale reader's own error over the committed value re-derives on the landing (A10, A15, D-39).
                if n._flags.get() & REACTIVE_FRAME_READ != 0
                    && n._statusFlags.get() & STATUS_ERROR != 0
                    && x._error.get().and_then(|e| errorSource(&e)).as_ref() == Some(&n)
                {
                    enqueueSub(&n);
                }
            }
            Some(into) if guess != 0 || (guessed.get() && n._config.get() & CONFIG_SLOT_NODE != 0 && n._pendingValue.with(|p| p.is_some())) => {
                // A guess of a dissolving lane: its truth is the parent's to land (A18 (c), D-34, #4642).
                if guess != 0 { n._pendingValue.set(truth) }
                if l._shown.get() && guessed.get() { marked.with(|m| m.add(n.clone())) }
                holdNode(&n, into);
                insertSubs(&n);
            }
            Some(_) => {
                // A correction: the lane's derivations are void.
                x._transaction.set(None);
                if effect == 0 {
                    // Its readers re-derive unless the lane was held (F-1, D-34, #4971).
                    if !l._held.get() && n._pendingValue.with(|p| p.is_some()) { insertSubs(&n) }
                    // A staged error is a staging too (#4748).
                    n._pendingValue.set(None);
                    n._config.set(n._config.get() & !CONFIG_STAGED_ERROR);
                    if n._statusFlags.get() & STATUS_PENDING != 0 {
                        x._inFlight.set(None);
                        enqueueSub(&n);
                    }
                }
                if l._shown.get() {
                    // A derivation born in the lane whose frame stays re-derives on the truth now (#4861).
                    let born = effect == 0 && n._statusFlags.get() & STATUS_UNINITIALIZED != 0;
                    commitPendingNode(&n)?;
                    if effect == 0 {
                        n._config.set(n._config.get() | CONFIG_INPUTS_PUBLISHED);
                        if born { enqueueSub(&n) }
                    }
                    // A render effect born in the lane's frame whose first run the held lane parked (F-1, #4831).
                    else if l._held.get() && n._prevValue.with(|v| v.is_undefined()) { enqueueSub(&n) }
                } else {
                    if hasParkedFrame(&n) { disposeChildren(&n, false, true) }
                    n._config.set(n._config.get() & !(CONFIG_STAGED | CONFIG_HELD | CONFIG_HELD_FRAME));
                }
            }
        }
    }
    // The parent landed: the runs the lane held are the landing's. A correction of a shown lane keeps its runs; a
    // never-shown or blocked lane's runs are void.
    if into.is_none() || (l._shown.get() && !l._held.get()) { releaseQueues(l) }
    else {
        let q = l._queues.get();
        queueAt(&q, 0).set_length(0);
        queueAt(&q, 1).set_length(0);
    }
    Ok(())
}

/// A read of a lane's node, by the reader's kind (`c` `None`: untracked, outside a computation). NOT_PENDING
/// (`None`) falls through to the plain read; throws NotReadyError when a leaf waits on nothing on screen.
pub fn laneRead(c: Option<&N>, el: &N) -> R<Option<Value>> {
    let guess = el._config.get() & CONFIG_GUESS;
    let l = txOf(el);
    // A lane a correction folded under (D-34, D-31): store/optimistic.ts reads it.
    if let Some(c) = c {
        if let Some(folded) = l.folded.get() {
            let v = folded(Some(c), el)?;
            // TEST: shadowActual(SLOT_P / SLOT_C)
            if v.is_some() { return Ok(v) }
        }
        if c._config.get() & CONFIG_AUTHORITATIVE != 0 {
            // TEST: shadowActual(SLOT_T)
            return GlobalQueue__truth.get().unwrap()(el);
        }
    }
    let status = el._statusFlags.get();
    // An errored member's lane value predates its error; the error is the answer (#4106).
    if guess == 0 && status & STATUS_ERROR != 0 {
        if let Some(c) = c { if tracking.get() && c._config.get() & CONFIG_CHILDREN_FORBIDDEN == 0 { enterLane(&l, c)? } }
        return Ok(None);
    }
    let Some(c) = c else {
        // TEST: shadowActual(SLOT_LV)
        // #4788 (D-33): an action's imperative read of a guess that a guess it writes next may derive from.
        if guess != 0 && actionDepth.get() != 0 && el._config.get() & CONFIG_SLOT_NODE == 0 {
            let rg = arr(&readGuesses);
            rg.push(Mixed::Tx(l.clone()));
            rg.push(Mixed::Num(question.get()));
        }
        return Ok(latestOf(el));
    };
    let pending = guess == 0 && status & STATUS_PENDING != 0;
    if !tracking.get() || c._config.get() & CONFIG_CHILDREN_FORBIDDEN != 0 {
        // An untracked read inside lane work derives from the lane like a tracked one; outside lane work, the screen.
        if passLane.get().is_none() || c._config.get() & CONFIG_CHILDREN_FORBIDDEN != 0 {
            // TEST: shadowActual(SLOT_DV)
            return Ok(screenOf(el));
        }
    } else if c._type.get() == EFFECT_RENDER {
        // A flight whose value has never shown: the leaf waits on it, and its own frame holds (A15, #3334). Not a
        // member pending only on re-asks (D-34 ¶3, F-11, #4889).
        let never = pending && !el._x.get().unwrap()._shown.get() && !reasks(el, None);
        // D-28 (S-39, #4275, #4284).
        let p = passLane.get();
        let seated = isVerdict(p.as_ref());
        if seated && (never || p.as_ref() != Some(&l)) { setPassLane(None) }
        if passLane.get().map_or(true, |pl| !sameLane(&pl, &l)) {
            // (A lane that has never shown: the screen is the committed value.)
            if never && l._shown.get() { return Ok(None) }
            // A held leaf reads a shown verdict lane's staging as its frame's (#4275, S-39; F-11, D-26, #4666).
            if guess == 0
                && l._shown.get()
                && isVerdict(Some(&l))
                && el._pendingValue.with(|p| p.is_some())
                && c._config.get() & CONFIG_HELD != 0
                && flushTransaction.get().is_some_and(|f| resolveTx(&f) == txOf(c))
            {
                // TEST: shadowActual(SLOT_P)
                return Ok(el._pendingValue.get());
            }
            if l._held.get() || pending {
                // S-58 (D-25): a mount a probing pass opened waits on the flight instead.
                if pending && c._config.get() & CONFIG_MOUNT_AHEAD != 0 && c._statusFlags.get() & STATUS_UNINITIALIZED != 0 { return Ok(None) }
                // Re-derived at the reveal; once per pass (#4338, #4840).
                if c._flags.get() & REACTIVE_SCREEN_READ == 0 && (l._held.get() || !l._shown.get()) {
                    c._flags.set(c._flags.get() | REACTIVE_FRAME_READ | REACTIVE_SCREEN_READ);
                    l._reruns.push(c.clone());
                }
                // Nothing on screen yet (uninitialized: NOT_PENDING).
                let v = screenOf(el);
                if v.is_none() { return Err(Thrown::traced(NotReadyError::new(None))) }
                // TEST: shadowActual(SLOT_DV)
                return Ok(v);
            }
            // A verdict reader reads ahead of the seam's verdict: re-derived on the screen if the lane holds (#4284).
            if c._config.get() & CONFIG_VERDICT != 0 && !isVerdict(Some(&l)) { arr(&entered).push(c.clone()) }
        }
    }
    // A reader of a member that waits on re-asks only reads what it shows (D-34 ¶3, F-1, #4864, #5090); a
    // boundary's tree flattens what its insert effects would show (D-33, #4999).
    enterLane(&l, c)?;
    // TEST: shadowActual(SLOT_LV) when not pending
    let notPending = pending
        && !(guessed.get() && !(c._type.get() > EFFECT_RENDER) && reasks(el, None))
        && !(c._config.get() & CONFIG_FRAME != 0 && c._type.get() == 0 && el._x.get().unwrap()._shown.get());
    Ok(if notPending { None } else { latestOf(el) })
}

/// A guess in `l` whose own truth is in flight (its refetch — authoritative).
pub fn guessFlights(l: &Tx) -> bool {
    some(&l._nodes, |n| n._config.get() & CONFIG_GUESS != 0 && xTx(n).as_ref() == Some(l) && inFlight(n))
}

/// The seam's verdict on a lane: blocked, nothing moves; unblocked, the lane shows (its staging commits, its stale
/// readers re-derive #3460, its runs go).
fn laneSeam(l: &Tx, leaked: bool) -> R<()> {
    // Blocked — or one of its passes read a write the frame holds this seam; or re-based over a question still
    // parked (#4525, F-1, D-34 ¶3, #4559).
    if leaked || blocked(l) || l.over.get().is_some_and(|o| blocked(&liveTx(&o).unwrap_or_else(|| l.clone()))) {
        l._held.set(true);
        return Ok(());
    }
    l._held.set(false);
    l._shown.set(true);
    let p = resolveTx(&parentOf(l));
    let mut v: Vec<N> = Vec::new();
    p._reruns.for_each(|r| if r._modified.get() && xTx(&r).as_ref() == Some(l) { v.push(r) });
    if reruns(l) { arr(&revealing).push(p) }
    // The parent lands this seam and re-derives readers whose runs the lane stashed: beside other runs of the lane
    // they show first (F-6, #4677).
    else if queueAt(&l._queues.get(), 0).len() > v.len() {
        let f: QueueCallback = Func::from_rc(Rc::new(move |_: u32| { for r in &v { r._modified.set(true) } Ok(()) }));
        queueAt(&l._queues.get(), 0).splice(0, 0, [f]);
    }
    let mut i = 0;
    while i < l._nodes.len() {
        let n = l._nodes.get(i).unwrap();
        i += 1;
        // (Not once a pass since has notified them — D-37.)
        if n._notifiedAt.get() == LEFT_SHOWN { insertSubs(&n) }
        let x = n._x.get().unwrap();
        if x._transaction.get().as_ref() != Some(l) { continue }
        // The lane's value is the screen's: a guess moves to `_value`; a derivation's staging commits (D-41).
        if n._type.get() == 0 {
            if n._config.get() & CONFIG_GUESS != 0 {
                if covers.with(|c| c.has(&n)) { reveal(&n) }
            } else if n._pendingValue.with(|p| p.is_some()) {
                commitPendingNode(&n)?;
                n._x.get().unwrap()._shown.set(true);
            }
        }
        // The frame this pass built is the screen's now; the one it replaced goes.
        if hasParkedFrame(&n) { disposeChildren(&n, false, true) }
        n._config.set(n._config.get() & !CONFIG_STAGED);
    }
    releaseQueues(l);
    Ok(())
}
/// The parent landed: its lanes end, nested first. (None is blocked: a blocked lane blocks its parent.)
fn endLanes(u: &Tx) -> R<()> {
    if guessed.get() { u._nodes.for_each(|n| { marked.with(|m| m.delete(&n)); }) }
    let ls = arr(&lanes);
    let mut k = ls.len() as isize - 1;
    while k >= 0 {
        // (An index the nested dissolutions emptied: `lanes[k]._parent` throws in JS.)
        let Some(l) = ls.get(k as usize) else {
            return Err(Thrown::new(TypeError("Cannot read properties of undefined (reading '_parent')".into())));
        };
        if resolveTx(&parentOf(&l)) == *u {
            endLanes(&l)?;
            dissolveLane(&l, None, None)?;
        }
        k -= 1;
    }
    Ok(())
}
/// A blocked lane blocks its parent; so do a guess's own flight, a re-homed shown guess's (F-11, D-34, D-7, D-35,
/// #4690), a frame's lane waits (S-57), a verdict lane's held mounts (S-46, #4417), an R5 parked flight.
fn lanesBlocked(t: &Tx) -> bool {
    if guessed.get() && !t._lane.get() && some(&t._nodes, |n| marked.with(|m| m.has(n)) && inFlight(n)) { return true }
    // A lane flight one of the frame's own passes asked (`laneWait`, S-57): kept on the lane, found through `over`.
    if !t._lane.get() {
        let ls = arr(&lanes);
        let mut i = 0;
        while i < ls.len() {
            let l = ls.get(i).unwrap();
            i += 1;
            if let (Some(waits), Some(over)) = (l.waits.get(), l.over.get()) {
                if liveTx(&over).as_ref() == Some(t) && some(&waits, |n| n._statusFlags.get() & STATUS_PENDING != 0) { return true }
            }
        }
    }
    // S-46 (D-25): a mount a display-ahead read gates attaches at the landing; its verdict lane reveals with it.
    if t._lane.get()
        && parentOf(t)._verdict.get().as_ref() == Some(t)
        && ((t._opened.get().is_some_and(|o| o != 0) && holdsOn(&resolveTx(&parentOf(t)))) || heldMountUnder(None, Some(t)))
    {
        return true;
    }
    // A frame flight the seam parked beside its reader's lane pass (R5) is the hold's question still.
    if !t._lane.get() && r5Hook.get().is_some_and(|h| h(None, Some(t))) { return true }
    (t._lane.get() && linkBlocked(t)) || nestedBlocked(t)
}
/// Mounts a probing pass opened and a hold holds: collected from the live transactions' node lists, each scanned
/// once past where it was last scanned.
fn collectMounts() {
    let ts = arr(&transactions);
    let mut k = 0;
    while k < ts.len() {
        let t = ts.get(k).unwrap();
        k += 1;
        let nodes = &t._nodes;
        let mut i = t.scanned.get().unwrap_or(0);
        while i < nodes.len() {
            let r = nodes.get(i).unwrap();
            // (A node re-held into a second transaction is listed twice; the second entry is pruned with the first.)
            if r._config.get() & CONFIG_MOUNT_AHEAD != 0 { arr(&aheadMounts).push(r) }
            i += 1;
        }
        t.scanned.set(Some(nodes.len()));
    }
}
/// The hold `t` waits: an action open in its frame, or a flight it holds.
fn holdsOn(t: &Tx) -> bool {
    t._open.get() != 0
        || some(&t._nodes, |n| n._type.get() == 0 && n._statusFlags.get() & STATUS_PENDING != 0 && n._flags.get() & REACTIVE_DISPOSED == 0)
}
fn shownBy(r: &N) -> bool {
    let mut s = r._subs.get();
    while let Some(l) = s {
        if l._sub._type.get() == EFFECT_RENDER && !hiddenHook.get().is_some_and(|h| h(&l._sub)) { return true }
        s = l._nextSub.get();
    }
    false
}
/// A collected mount still held, uninitialized, on screen and waiting — under `o`, or under one of lane `l`'s nodes.
pub fn heldMountUnder(o: Option<&N>, l: Option<&Tx>) -> bool {
    collectMounts();
    let am = arr(&aheadMounts);
    let mut i = am.len() as isize - 1;
    while i >= 0 {
        let r = am.get(i as usize).unwrap();
        if r._statusFlags.get() & STATUS_UNINITIALIZED == 0 || r._config.get() & CONFIG_HELD == 0 || r._flags.get() & REACTIVE_DISPOSED != 0 {
            am.splice(i as usize, 1, std::iter::empty());
            i -= 1;
            continue;
        }
        let t = resolveTx(&xTx(&r).unwrap());
        let holds = holdsOn(&t);
        // A memo mount is on screen through the render effect that reads it (#4806, #3851). Pending only on `l`'s
        // reveal: it waits on `l`, not `l` on it (S-30).
        if (if r._type.get() != 0 { hiddenHook.get().is_some_and(|h| h(&r)) } else { !shownBy(&r) })
            || !(r._statusFlags.get() & STATUS_PENDING != 0 || holds)
            || (l.is_some()
                && !holds
                && !r._x.get().unwrap()._pendingSources.with(|s| s.as_ref().is_some_and(|s| s.size() != 0))
                && groupOf(l.unwrap()).iter().any(|u| u._reruns.includes(&r)))
        {
            i -= 1;
            continue;
        }
        let mut p = r._parent.get();
        while let Some(pp) = p {
            let hit = match l { Some(l) => xTx(&pp).as_ref() == Some(l), None => o == Some(&pp) };
            if hit { return true }
            p = pp._parent.get();
        }
        i -= 1;
    }
    false
}
/// F-2 (S-57): a pass this flush dirtied ran as a lane's and asked: the flush joins a frame and holds on the flight,
/// revealing with the lane at its landing.
fn laneWait(el: &N, l: &Tx) {
    // A verdict lane's `latest`-only asker re-asked by an outside write is the same sentence: not built.
    if !globalQueue()._running.get() || parentOf(l)._verdict.get().as_ref() == Some(l) { return }
    let t = flushTransaction.get();
    // The hold's own work: it already waits on its lane (`nestedBlocked`).
    if t.as_ref().is_some_and(|t| resolveTx(&parentOf(l)) == *t) { return }
    // A lane already over another live frame cannot take a second (#4536; the limit of this build).
    let o = l.over.get().and_then(|o| liveTx(&o));
    if o.is_some_and(|o| Some(o) != t) { return }
    joinFuture(None);
    l.over.set(flushTransaction.get());
    let waits = match l.waits.get() { Some(w) => w, None => { let w = Array::new(); l.waits.set(Some(w.clone())); w } };
    waits.push(el.clone());
    // Not a staged reader to re-derive on the committed world at this seam.
    let sr = arr(&stagedReaders);
    if let Some(k) = sr.index_of(el) { sr.splice(k, 1, std::iter::empty()); }
}
/// The lanes under `t` (its own; a link group's are each other's).
fn nestedBlocked(t: &Tx) -> bool {
    if arr(&revealing).includes(t) { return true }
    let ls = arr(&lanes);
    let mut i = 0;
    while i < ls.len() {
        let l = ls.get(i).unwrap();
        i += 1;
        if resolveTx(&parentOf(&l)) != *t { continue }
        if blocked(&l) || guessFlights(&l) { return true }
    }
    false
}

/// A write landing on a lane's node: on a guess its truth (the guess layer's); on a derivation the lane's latest.
fn laneWrite(el: &N, v: Value) -> R<Value> {
    // A write on a guess is the guess layer's (guesses.ts `guessWrite`).
    if el._config.get() & CONFIG_GUESS != 0 {
        guessWriteHook.get().unwrap()(el, v.clone())?;
        return Ok(v);
    }
    let l = txOf(el);
    // (`latestOf` NOT_PENDING compares unequal: the comparator is not asked.)
    if let (Some(eq), Some(latest)) = (el._equals.get(), latestOf(el)) { if eq(&latest, &v)? { return Ok(v) } }
    el._pendingValue.set(Some(v.clone()));
    if el.is_computed() { el._time.set(clock.get()) }
    laneDirty(el, &l);
    schedule();
    Ok(v)
}

/// The guess layer's seam (guesses.ts `applyGuessesAt`), before its guesses open their lanes.
pub fn markJudged() { judged.set(arr(&lanes).len()) }
/// A transaction lands: its lanes end, nested first (`endLanes`).
fn landing(u: &Tx) -> R<()> {
    walk(u);
    endLanes(u)
}
/// Read before the lanes end: a lane's runs are its reveal's (F-6). The effects deriving plainly from a landing
/// that re-derives a stale reader wait with its held runs (#4677, F-6, D-25, #4398).
fn walk(u: &Tx) {
    if !some(&u._reruns, |r| r._type.get() == 0 && r._flags.get() & REACTIVE_FRAME_READ != 0)
        || !some(&u._reruns, |r| {
            (r._flags.get() & REACTIVE_FRAME_READ != 0 || r._config.get() & CONFIG_VERDICT != 0)
                && (r._type.get() != 0 || r._config.get() & CONFIG_HELD != 0)
        })
    {
        return;
    }
    if waiting.get().is_none() {
        waiting.set(Some(Set::new()));
        queueAt(&globalQueue()._queues.get(), 1).push(Func::from_rc(Rc::new(|_: u32| { waiting.set(None); Ok(()) })));
    }
    let w = waiting.get().unwrap();
    let mut q: Vec<N> = Vec::new();
    u._nodes.for_each(|n| if n._config.get() & CONFIG_VERDICT == 0 { q.push(n) });
    while let Some(n) = q.pop() {
        let mut s = n._subs.get();
        while let Some(lk) = s {
            let c = lk._sub.clone();
            s = lk._nextSub.get();
            if w.has(&c) || c._config.get() & CONFIG_VERDICT != 0 || xTx(&c).is_some_and(|t| t._lane.get()) { continue }
            w.add(c.clone());
            if c._type.get() == 0 { q.push(c) }
        }
    }
}
/// `r`'s pass read a node a transaction holds (#4439).
fn readsHeld(r: &N) -> bool {
    let mut d = r._deps.get();
    while let Some(l) = d {
        if l._dep._config.get() & CONFIG_HELD != 0 { return true }
        d = l._nextDep.get();
    }
    false
}
/// The lane seam (`laneSeams`): passes that read a write the parked frame holds as the screen re-derive on the
/// committed world next round (a lane's runs wait that round); then every judged lane is seamed.
fn laneSeams(t: Option<&Tx>) -> R<()> {
    if arr(&revealing).len() != 0 { arr(&revealing).set_length(0) }
    // #4661 (F-6): a verdict reader whose pass read a flight of the frame ahead of it is no frame reader of it.
    let a = arr(&ahead);
    let taken: Vec<N> = { let mut v = Vec::new(); a.for_each(|c| v.push(c)); a.set_length(0); v };
    for c in taken {
        if c._flags.get() & REACTIVE_FRAME_READ != 0 {
            c._flags.set(c._flags.get() ^ REACTIVE_FRAME_READ);
            if let Some(t) = t { if let Some(k) = t._reruns.index_of(&c) { t._reruns.splice(k, 1, std::iter::empty()); } }
        }
    }
    let mut leaked: Vec<Tx> = Vec::new();
    if let Some(t) = t {
        let sr = arr(&stagedReaders);
        let mut i = 0;
        while i < sr.len() {
            let r = sr.get(i).unwrap();
            i += 1;
            // A pass no transaction holds that read the frame's staging is judged by the frame's (D-22).
            let l: Option<Tx> = xTx(&r).or_else(|| if r._flags.get() & REACTIVE_STAGED_READ != 0 { Some(t.clone()) } else { None });
            // Verdict-lane work re-derives only if the frame stays parked (#3322, #3540, #4349, F-6, D-23, #4439,
            // D-22); not one born into that frame; nor lane work re-based over this frame's answer (#4536, F-1,
            // D-34 ¶3, #4577, #4643).
            let skip = r._flags.get() & REACTIVE_DISPOSED != 0
                || match &l {
                    Some(l) if l._lane.get() => {
                        (isVerdict(Some(l))
                            && (if r._config.get() & CONFIG_VERDICT != 0 { r._flags.get() & REACTIVE_PROBE_UNANSWERED == 0 } else { !blocked(t) }))
                            || groupOf(l).iter().any(|u| u.over.get().is_some_and(|o| liveTx(&o).as_ref() == Some(t)))
                    }
                    Some(l) => !(r._flags.get() & REACTIVE_PROBE_UNANSWERED != 0
                        || ((r._flags.get() & REACTIVE_STAGED_READ != 0 || readsHeld(&r)) && blocked(l) && !bornInto(&r, l))),
                    None => false,
                };
            if skip { continue }
            let lane = l.as_ref().filter(|l| l._lane.get());
            // A leaked effect re-derives seated in its lane from its first read (#4014).
            if lane.is_some() && r._type.get() != 0 { r._flags.set(r._flags.get() | REACTIVE_LANE_DIRTY) }
            // R5 for an async reader: the landing adopts its frame flight (F-9); its lane pass is still to come
            // (F-6, D-23, #4393).
            else if lane.is_none() && r._flags.get() & REACTIVE_PROBE_UNANSWERED != 0 {
                // (verdict.ts `r5`: only the verdict engine leaves a probe unanswered.)
                if r5Hook.get().unwrap()(Some(&r), Some(t)) { continue }
                if let Some(v) = t._verdict.get() { if !leaked.contains(&v) { leaked.push(v) } }
            }
            enqueueSub(&r);
            if let Some(l) = lane { if !leaked.contains(l) { leaked.push(l.clone()) } }
        }
    }
    // A verdict lane born at this seam is judged with it (#3444); a lane a guess re-asked at this seam is judged
    // with that guess's passes, next round (#4775).
    let ls = arr(&lanes);
    let mut k = ls.len() as isize - 1;
    while k >= 0 {
        let lk = ls.get(k as usize).unwrap();
        if ((k as usize) < judged.get() && lk._reguessed.get() != Some(clock.get())) || isVerdict(Some(&lk)) {
            laneSeam(&lk, leaked.contains(&lk))?;
        }
        k -= 1;
    }
    // A verdict reader that entered a lane this seam held re-derives next round from the frame's seat (#4284).
    let en = arr(&entered);
    while let Some(r) = en.pop() {
        if xTx(&r).is_some_and(|t| t._held.get()) {
            r._flags.set(r._flags.get() & !REACTIVE_LANE_DIRTY);
            enqueueSub(&r);
        }
    }
    // (verdict.ts `r5`: the round's armed readers and re-asked passes ran.)
    if let Some(h) = r5Hook.get() { h(None, None); }
    Ok(())
}
/// `laneServed(c, el, flight?)`: lane work served a flight's committed value (`flight`), read a staging after one
/// (`el` `None`: throws the flight's error, F-1, F-2, S-57), or retired what the read node's pending had propagated
/// onto it (A15, #4397, D-11, F-2, #4576).
fn laneServed(c: &N, el: Option<&N>, flight: bool) -> R<bool> {
    let Some(el) = el else {
        if let Some(s) = served.with(|m| m.get(c)) {
            if s.1 == c._depGen.get() && s.0._statusFlags.get() & STATUS_PENDING != 0 {
                if flight { return Ok(true) }
                return Err(s.0._x.get().and_then(|x| x._error.get()).unwrap_or_else(|| Thrown::new(port::Undefined)));
            }
        }
        return Ok(false);
    };
    // Lane work reading a flight that is not the lane's own (A31): served its committed value, unless the pass read
    // a staging of the flush (F-2; S-57). Served, the pass still derives from the flight (A15, #3494).
    if flight {
        if c._flags.get() & REACTIVE_STAGED_READ != 0 { return Ok(false) }
        if let Some(u) = xTx(el).or_else(|| flushTransaction.get()) { staleReader(c, &resolveTx(&u)) }
        served.with(|m| m.set(c.clone(), Served(el.clone(), c._depGen.get())));
        return Ok(true);
    }
    let from = el._x.get().and_then(|x| x._pendingSources.get());
    if let Some(from) = from {
        if c._x.get().is_some_and(|x| x._pendingSources.with(|s| s.is_some())) {
            let mut err = None;
            from.for_each(|s| {
                if err.is_some() { return }
                if removePendingSource(c, &s) { if let Err(e) = settlePendingSource(c, Some(&s)) { err = Some(e) } }
            });
            if let Some(e) = err { return Err(e) }
        }
    }
    Ok(false)
}

/// lanes.ts's module evaluation: `installLaneHooks(laneRead, laneStage, laneWrite, laneSeams, landing,
/// lanesBlocked, laneServed)` and `GlobalQueue._verdictLane = verdictLane`. Called by core.rs `init()`.
pub fn install() {
    installLaneHooks(
        Func::from_rc(Rc::new(laneRead)),
        Func::from_rc(Rc::new(laneStage)),
        Func::from_rc(Rc::new(laneWrite)),
        Func::from_rc(Rc::new(laneSeams)),
        Func::from_rc(Rc::new(landing)),
        Func::from_rc(Rc::new(lanesBlocked)),
        Func::from_rc(Rc::new(laneServed)),
    );
    // OBSERVE: `GlobalQueue._laneGuesses` (the guesses of `t`'s lanes, for attribution).
    GlobalQueue__verdictLane.set(Some(Func::from_rc(Rc::new(verdictLane))));
}

#[cfg(not(limonite))]
mod trace {
    use super::*;
    impl port::Trace for Served {
        fn trace(&self, t: &mut gcmodule::Tracer) { self.0.trace(t) }
        fn is_type_tracked() -> bool { true }
    }
}
