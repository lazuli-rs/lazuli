//! Port of `src/core/guesses.ts`: the guess layer, written optimistic values (F-11, D-33, D-34). lanes.ts holds what
//! every lane needs; this module holds what only a guess reaches. Installed through `installGuessLayer` and
//! `installGuessHooks` ([`install`]), and only this module sets CONFIG_GUESS.
#![allow(non_snake_case, dead_code)]
use super::constants::*;
use super::core::ext;
use super::lanes::{
    armGuessed, dissolveLane, guessFlights, inFlight, installGuessLayer, landBeneath, lanes, markJudged, marked, newLane,
    readGuesses, setLaneValue,
};
use super::scheduler::{
    armGuessing, clock, holdNode, insertSubs, installGuessHooks, laneDirty, list, merge, newTransaction, nextQuestion,
    ownFlights, question, resolveTx, schedule, staleReader, txOf, GlobalQueue__confirmed, GlobalQueue__echoes,
    GlobalQueue__laneRebase, GlobalQueue__slotMerge, Mixed, Tx,
};
use super::truth::{covers, latestOf, underOf};
use super::types::{WriteArg, N};
use super::verdict::orNotPending;
use super::{Global, R};
use port::{Array, Func, Value};
use std::rc::Rc;

/// One entry of `pendingGuesses`, kept flat as the TS keeps it: `[node, value, question, …]`
#[derive(Clone)]
pub enum GuessItem {
    Node(N),
    Value(Value),
    Question(u32),
}
impl GuessItem {
    fn node(&self) -> N { match self { GuessItem::Node(n) => n.clone(), _ => unreachable!("pendingGuesses: a node at 3k") } }
    fn value(&self) -> Value { match self { GuessItem::Value(v) => v.clone(), _ => unreachable!("pendingGuesses: a value at 3k+1") } }
    fn question(&self) -> u32 { match self { GuessItem::Question(q) => *q, _ => unreachable!("pendingGuesses: a question at 3k+2") } }
}

#[cfg(not(limonite))]
mod trace {
    use super::*;
    use gcmodule::Tracer;
    impl port::Trace for GuessItem {
        fn trace(&self, t: &mut Tracer) { if let GuessItem::Node(n) = self { n.trace(t) } }
        fn is_type_tracked() -> bool { true }
    }
}

port::thread_local! {
    /// Guesses written since the last seam, as `[node, value, question, …]`. Applied at the seam: only then is it
    /// known whether there is a hold to guess over (D-33).
    pub static pendingGuesses: Array<GuessItem> = Array::new();
    /// The lanes this seam's guesses read from (D-33).
    pub static readFrom: Array<Tx> = Array::new();
}

/// `!n._equals || !n._equals(a, b)`
fn differs(n: &N, a: &Value, b: &Value) -> R<bool> {
    match n._equals.get() { None => Ok(true), Some(equals) => Ok(!equals(a, b)?) }
}
/// `readGuesses[i]` as the lane it holds at an even index
fn mixedTx(m: &Mixed) -> Option<Tx> { if let Mixed::Tx(t) = m { Some(t.clone()) } else { None } }

/// What an optimistic updater composes on (F-10: the writer sees its own unflushed writes).
pub fn guessedValueOf(n: &N) -> Value {
    if let Some(g) = pendingGuessOf(n) { return g }
    if n._config.get() & CONFIG_OVERRIDE != 0 { if let Some(g) = latestOf(n) { return g } }
    n._value.get()
}

/// The newest unapplied guess of `n`; `None` is NOT_PENDING.
pub fn pendingGuessOf(n: &N) -> Option<Value> {
    pendingGuesses.with(|p| {
        let mut i = p.len() as isize - 3;
        while i >= 0 {
            if p.get(i as usize).is_some_and(|g| g.node().same(n)) { return Some(p.get(i as usize + 1).unwrap().value()) }
            i -= 3;
        }
        None
    })
}

/// Writes a guess (applied at the seam). Equal is no guess, unless the node carries one: re-asking renews its
/// question (#3347).
pub fn optimisticWrite(n: &N, v: WriteArg) -> R<Value> {
    if cfg!(feature = "dev") { super::dev::devWarnOptimisticWhileLoading(Some(n)) }
    let prev = guessedValueOf(n);
    let v = match v { WriteArg::Value(v) => v, WriteArg::Update(f) => f(prev.clone())? };
    if let Some(equals) = n._equals.get() {
        if equals(&prev, &v)? && n._config.get() & CONFIG_GUESS == 0 { return Ok(v) }
    }
    let q = if question.get() != 0 { question.get() } else { nextQuestion() };
    pendingGuesses.with(|p| {
        p.push(GuessItem::Node(n.clone()));
        p.push(GuessItem::Value(v.clone()));
        p.push(GuessItem::Question(q));
    });
    // OBSERVE: `attrHooks.staged(n)`
    let rg = readGuesses.with(|r| r.clone());
    let mut i = 0;
    while i < rg.len() {
        if matches!(rg.get(i + 1), Some(Mixed::Num(q)) if q == question.get()) {
            if let Some(t) = rg.get(i).as_ref().and_then(mixedTx) { readFrom.with(|r| r.push(t)) }
        }
        i += 2;
    }
    armGuessing();
    armGuessed();
    schedule();
    Ok(v)
}

/// Each guess becomes its node's lane value. With no hold to guess over and no flight of its own, the guess is
/// dropped (D-33).
fn applyGuesses(parent: Option<Tx>) -> R<()> {
    let mut parent = parent;
    let mut lane: Option<Tx> = None;
    let pg = pendingGuesses.with(|p| p.clone());
    let mut i = 0;
    while i < pg.len() {
        let n = pg.get(i).unwrap().node();
        let v = pg.get(i + 1).unwrap().value();
        let mut changed = true;
        let mut wait = false;
        // A guess over a slot another frame holds entangles the frames (D-8, D-33).
        let mut holder: Option<Tx> = None;
        if n._config.get() & CONFIG_OVERRIDE != 0 {
            changed = differs(&n, &orNotPending(latestOf(&n)), &v)?;
            if n._config.get() & CONFIG_GUESS == 0 {
                n._pendingValue.set(None);
                n._config.set(n._config.get() | CONFIG_GUESS);
            } else if n._x.get().unwrap()._shown.get() {
                wait = true;
            }
            // A shown guess re-asked waits for the lane's next reveal (F-1, S-30).
            if wait { txOf(&n)._reguessed.set(Some(clock.get())) }
            setLaneValue(&n, &txOf(&n), v, wait);
            holder = txOf(&n)._parent.get();
        } else {
            // Over a held node the guess composes on the held value, so it lives until both holds end (F-11).
            let l = if n._config.get() & CONFIG_HELD != 0 {
                let h = txOf(&n);
                holder = Some(h.clone());
                newLane(&h)
            } else {
                if parent.is_none() && inFlight(&n) { parent = Some(newTransaction(false, None)) }
                let Some(p) = parent.clone() else { i += 3; continue };
                lane.get_or_insert_with(|| newLane(&p)).clone()
            };
            // Even a guess equal to the truth beneath it re-derives its readers in the lane: a lane derivation must
            // not show the hold's other writes (F-1).
            n._config.set(n._config.get() | CONFIG_OVERRIDE | CONFIG_GUESS);
            list(&n, &l);
            setLaneValue(&n, &l, v, false);
        }
        if let (Some(p), Some(h)) = (&parent, &holder) { merge(p, h) }
        ext(&n)._q.set(pg.get(i + 2).unwrap().question());
        if changed {
            // As lane work, so a blocked lane's re-guess does not republish the committed view (#3460).
            laneDirty(&n, &txOf(&n));
        }
        i += 3;
    }
    pg.set_length(0);
    Ok(())
}

/// `markJudged` first: a lane born at this seam has no work to judge yet.
fn applyGuessesAt(parent: Option<&Tx>) -> R<()> {
    markJudged();
    if pendingGuesses.with(|p| p.len()) != 0 {
        // A guess written after reading another hold's guess entangles the holds (D-33).
        if let Some(p) = parent {
            readFrom.with(|rf| rf.for_each(|r| if lanes.with(|l| l.includes(&r)) { merge(p, &r._parent.get().unwrap()) }));
        }
        applyGuesses(parent.cloned())?;
    }
    // Keep reads of live lanes: the reading action may guess after a yield.
    let rg = readGuesses.with(|r| r.clone());
    let mut k = 0;
    let mut i = 0;
    while i < rg.len() {
        if rg.get(i).as_ref().and_then(mixedTx).is_some_and(|t| lanes.with(|l| l.includes(&t))) {
            rg.set(k, rg.get(i).unwrap());
            k += 1;
            rg.set(k, rg.get(i + 1).unwrap());
            k += 1;
        }
        i += 2;
    }
    readFrom.with(|r| r.set_length(0));
    rg.set_length(k);
    Ok(())
}

/// A guess's truth arrived: a different one corrects, an equal one confirms (F-11, D-34). The truth is held by the
/// guess's hold, not by the tick that carried it, so one landing answering two actions' guesses does not entangle
/// them (D-33).
pub fn supersede(n: &N, value: Value, changed: bool) -> R<()> {
    let l = txOf(n);
    // The parent may have merged since the lane opened (D-33).
    let parent = resolveTx(&l._parent.get().unwrap_or_else(|| l.clone()));
    let mut changed = changed;
    // A new server object that reconciles to the guessed row unchanged confirms (#3898).
    if changed && n._config.get() & CONFIG_SLOT_NODE != 0 {
        if let Some(echoes) = GlobalQueue__echoes.get() {
            if echoes(&orNotPending(latestOf(n)), &value)? { changed = false }
        }
    }
    if changed {
        dissolveLane(&l, Some(&parent), Some(n))?;
        // A shown guess stays on screen until the commit (D-34), so the published-inputs mark no longer applies
        // (#4795).
        if l._shown.get() {
            marked.with(|m| m.add(n.clone()));
            n._config.set(n._config.get() & !CONFIG_INPUTS_PUBLISHED);
        }
        n._config.set(n._config.get() & !(CONFIG_OVERRIDE | CONFIG_GUESS));
        let x = n._x.get().unwrap();
        x._shown.set(false);
        x._revert.set(false);
        covers.with(|c| c.delete(n));
        holdNode(n, &parent);
        n._pendingValue.set(Some(value));
        // A zombie reading the slot is still on screen (D-9). If this flush parks, its queued pass is cancelled: the
        // correction's landing re-runs it, or it keeps showing the guess (#5077).
        let mut s = n._subs.get();
        while let Some(sl) = s {
            if sl._sub._flags.get() & REACTIVE_ZOMBIE != 0 { staleReader(&sl._sub, &parent) }
            s = sl._nextSub.get();
        }
        if n._subs.with(|s| s.is_some()) { insertSubs(n) }
    } else {
        landBeneath(n, Some(value));
        if let Some(confirmed) = GlobalQueue__confirmed.get() { confirmed(&l) }
    }
    Ok(())
}

/// Body-end correction (D-34): once the action body has returned and no truth is in flight, the truth at hand judges
/// each guess. Runs before the park decision so the correction's flights are the parent's (#3409). True when a lane
/// was judged.
fn laneCorrections() -> R<bool> {
    let mut judged = false;
    // `lanes.slice()`
    let live: Array<Tx> = Array::new();
    lanes.with(|l| l.for_each(|t| live.push(t)));
    let mut k = 0;
    while k < live.len() {
        let l = live.get(k).unwrap();
        k += 1;
        if !lanes.with(|a| a.includes(&l)) { continue }
        let p = resolveTx(&l._parent.get().unwrap());
        if !p._acted.get() || p._open.get() != 0 || p._lane.get() || ownFlights(&p) || guessFlights(&l) { continue }
        judged = true;
        // A correction dissolves the lane, so re-check membership each step.
        let mut i = 0;
        while i < l._nodes.len() && lanes.with(|a| a.includes(&l)) {
            if let Some(n) = l._nodes.get(i) {
                if n._config.get() & CONFIG_GUESS != 0 && n._x.get().unwrap()._transaction.get().is_some_and(|t| t.same(&l)) {
                    let truth = orNotPending(underOf(&n));
                    let changed = differs(&n, &orNotPending(latestOf(&n)), &truth)?;
                    supersede(&n, truth, changed)?;
                }
            }
            i += 1;
        }
    }
    Ok(judged)
}

/// A write landing on a guess: its truth, judged or held beneath (D-34).
fn guessWrite(el: &N, v: Value) -> R<()> {
    if let Some(slotMerge) = GlobalQueue__slotMerge.get() { slotMerge(el) }
    // Provenance (D-34): an older question's answer is held beneath, not judged.
    let older = stale(el, question.get());
    let rebased = match GlobalQueue__laneRebase.get() { Some(rebase) => rebase(el, &v, older)?, None => false };
    if rebased || older {
        landBeneath(el, Some(v));
    } else {
        let changed = differs(el, &orNotPending(latestOf(el)), &v)?;
        supersede(el, v, changed)?;
    }
    schedule();
    Ok(())
}

/// A guess's own pass finished: whatever recomputes the node is its source (D-34). An errored pass stages nothing; a
/// stale answer is held beneath (provenance, D-34).
fn laneOutcome(el: &N, value: &Value, errored: bool) -> R<bool> {
    if errored { return Ok(true) }
    if stale(el, answered(el)) {
        landBeneath(el, Some(value.clone()));
        return Ok(true);
    }
    let changed = differs(el, &orNotPending(latestOf(el)), value)?;
    supersede(el, value.clone(), changed)?;
    Ok(true)
}

/// Provenance (D-34): unstamped (0) answers are current.
fn stale(el: &N, q: u32) -> bool { q != 0 && q < el._x.get().unwrap()._q.get() }

/// The newest question among the sources that changed this round; 0 when none is stamped.
fn answered(el: &N) -> u32 {
    let mut q = 0;
    let mut l = el._deps.get();
    while let Some(link) = l {
        let d = &link._dep;
        if let Some(x) = d._x.get() { if x._q.get() > q && d._time.get() == clock.get() { q = x._q.get() } }
        l = link._nextDep.get();
    }
    q
}

/// The module's load: `installGuessLayer(guessWrite)` and `installGuessHooks(laneOutcome, applyGuessesAt,
/// () => lanes.length !== 0 && laneCorrections())`.
pub fn install() {
    installGuessLayer(Func::from_rc(Rc::new(guessWrite)));
    installGuessHooks(
        Func::from_rc(Rc::new(laneOutcome)),
        Func::from_rc(Rc::new(applyGuessesAt)),
        Func::from_rc(Rc::new(|| Ok(lanes.with(|l| l.len()) != 0 && laneCorrections()?))),
    );
}
