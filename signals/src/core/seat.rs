//! Port of `src/core/seat.ts`: the reader seat, the one answer to "which world does this read see".
//!
//! SHADOW: every function here is reachable only under `__TEST__`. It runs beside the deciders it is built to replace
//! (`frameRead`, `bornInto`, `joinPass`, `route`, `verdictValue`'s arms, ..) and asserts agreement (slot identity,
//! not value equality). Nothing here has a side effect on a node: the seat is module state.
//!
//! World rank: S (screen) < Fl (this flush's staging) < H (the tick's hold); a read only raises (D-1). Posture is the
//! node's own: F > A > V (Vl/Vp inside a `latest`/`isPending` window) > L > D; no pass: U. Slots: C `_value`, P
//! `_pendingValue`, Lv the lane's value, Dv the lane's display, T the truth, NR throws NotReady, E throws an error.
//!
//! `globalThis.__SEAT_SHADOW_STRICT__`, `__SEAT_SHADOW_CASE__` and `__SEAT_SHADOW_TRACE__`, set by a test, are the
//! thread-locals of the same names.
#![allow(non_snake_case, dead_code)]
use super::constants::*;
use super::error::JsError;
use super::lanes::keptGuess;
use super::scheduler::{
    blocked, clock, flushTransaction, globalQueue, liveTx, observeFlightHook, passLane, passTx, resolveTx, sameLane, txOf,
    GlobalQueue__marked, Transaction, Tx,
};
use super::types::N;
use super::{unported, Global, R};
use port::{Array, Map, Obj, Set, Slot, Thrown, WeakMap};
use std::cell::Cell;

/// `Signal<any> | Computed<any>`
pub type AnyNode = N;

/// `a === b` on optional transactions
fn optSame(a: &Option<Tx>, b: &Option<Tx>) -> bool { match (a, b) { (None, None) => true, (Some(a), Some(b)) => a.same(b), _ => false } }
/// `(error as any).source`: a `NotReadyError`'s or a `StatusError`'s node
fn errorSource(e: &Thrown) -> Option<N> {
    if let Some(n) = e.downcast_ref::<super::error::NotReadyError>() { return n.source.clone() }
    e.downcast_ref::<super::error::StatusError>().map(|s| s.source.clone())
}

// ─── Vocabulary

pub const WORLD_S: u32 = 0;
pub const WORLD_FL: u32 = 1;
pub const WORLD_H: u32 = 2;

pub const POSTURE_U: u32 = 0;
pub const POSTURE_D: u32 = 1;
pub const POSTURE_L: u32 = 2;
pub const POSTURE_V: u32 = 3;
pub const POSTURE_VL: u32 = 4;
pub const POSTURE_VP: u32 = 5;
pub const POSTURE_A: u32 = 6;
pub const POSTURE_F: u32 = 7;
const POSTURE_NAMES: [&str; 8] = ["U", "D", "L", "V", "Vl", "Vp", "A", "F"];

pub const SLOT_NONE: u32 = 0;
pub const SLOT_C: u32 = 1;
pub const SLOT_P: u32 = 2;
pub const SLOT_LV: u32 = 3;
pub const SLOT_DV: u32 = 4;
pub const SLOT_T: u32 = 5;
pub const SLOT_NR: u32 = 6;
pub const SLOT_E: u32 = 7;
/// A read served from a hydration snapshot: outside the table.
pub const SLOT_SNAPSHOT: u32 = 8;
const SLOT_NAMES: [&str; 9] = ["none", "C", "P", "Lv", "Dv", "T", "NR", "E", "snapshot"];

/// Side effects a row predicts, as a bit set.
pub const RAISE_FL: u32 = 1;
pub const RAISE_H: u32 = 2;
pub const RAISE_LANE: u32 = 4;
/// Stale reader of a hold: re-derived at its landing (`staleReader`).
pub const MARK_ST: u32 = 8;
/// Watches the seam (`stagedReaders`).
pub const MARK_W: u32 = 16;
/// Display-ahead: the pass is the hold's verdict lane's.
pub const MARK_AH: u32 = 32;
/// The tick joins the hold (`joinPassTx`) without the reader's world moving (D-4, L4).
pub const MARK_TICK: u32 = 64;
/// A leaf's first pass read the hold's staging: born held (B2's leaf clause).
pub const MARK_HOLD: u32 = 128;
/// A leaf read a staging of this flush (L1): under a display-ahead mount its first pass is born held (D-25, #4166).
pub const MARK_SR: u32 = 256;
/// The pass enters the hold's verdict seat unconditionally (`enterLane` on a verdict lane's node).
pub const RAISE_VSEAT: u32 = 512;
/// D-25 (#4275, #4284): a leaf seated as a hold's verdict reader reading another lane, or a flight never shown,
/// leaves the verdict seat first and reads from the frame's.
pub const MARK_LEAVE: u32 = 1024;

/// `Prediction`: a row of the table, the slot it serves and the side effects it predicts
pub struct Prediction {
    pub row: Slot<String>,
    pub slot: Cell<u32>,
    pub raise: Cell<u32>,
    /// The hold the side effects name (ST(t), AH(t)).
    pub tx: Slot<Option<Obj<Transaction>>>,
    /// The lane a RAISE_LANE moves the pass into.
    pub lane: Slot<Option<Obj<Transaction>>>,
}

// ─── The seat

/// `Seat`: the world a running pass reads from, and how it got there
pub struct Seat {
    pub node: Slot<Option<N>>,
    pub create: Cell<bool>,
    /// The world this pass reads from: its own reads' (`ownWorld`), the hold it was born into (`bornTx`), or its
    /// creator's own at birth.
    pub world: Cell<u32>,
    /// The world this pass's OWN reads raised it to (the old JOINED / STAGED_READ flags); a child inherits it at
    /// birth, one level (D-25).
    pub ownWorld: Cell<u32>,
    pub lane: Slot<Option<Obj<Transaction>>>,
    /// The hold whose verdict reader this pass sits as (today: `passLane` is that hold's verdict lane).
    pub vhold: Slot<Option<Obj<Transaction>>>,
    pub ahead: Cell<bool>,
    pub posture: Cell<u32>,
    /// The hold this pass was born into (`bornInto`): its world is that hold's (H) from the start.
    pub bornTx: Slot<Option<Obj<Transaction>>>,
    /// The creator is display-ahead itself, not merely under a display-ahead mount (B2's exclusion, #4203, #4340).
    pub creatorDirect: Cell<bool>,
    pub creatorRunning: Cell<bool>,
    /// The world the running creators read (today `creatorReads`), transitive (#4341).
    pub creatorsWorld: Cell<u32>,
    /// The running creator's own world at birth: B2 inherits it one level.
    pub creatorWorld: Cell<u32>,
    /// A leaf's first pass read the hold's staging (L2/L4): born held without its world moving.
    pub bornLeaf: Cell<bool>,
    /// A leaf read a staging of the flush (L1, MARK_SR).
    pub sawStaging: Cell<bool>,
    /// The rows this pass hit, for the report.
    pub trail: Array<String>,
    /// The nodes this pass read ahead, seeded with the previous pass's (D-25, the same-node clause).
    pub probed: Set<AnyNode>,
    /// The nodes this pass actually read ahead.
    pub probedNow: Set<AnyNode>,
    /// The nodes this pass read plainly (tracked), first read first.
    pub plainReads: Array<AnyNode>,
    /// A known difference (filed) happened in this pass: the pass's end is not compared.
    pub known: Cell<bool>,
}

port::thread_local! {
    pub static seats: Array<Obj<Seat>> = Array::new();
    pub static depth: Cell<i32> = const { Cell::new(-1) };
    /// Per node, the set its last pass read ahead (the carry-over's model).
    pub static lastProbed: WeakMap<N, Set<AnyNode>> = WeakMap::new();
}

/// The seat of the running pass, or null outside every pass.
pub fn currentSeat() -> Option<Obj<Seat>> {
    let d = depth.get();
    if d >= 0 { seats.with(|s| s.get(d as usize)) } else { None }
}

/// The posture of a node from the node alone (INV-seat-2). `window`: 0 none, 1 `isPending`, 2 `latest` (2 wins).
pub fn postureOf(c: Option<&N>, window: u32) -> u32 {
    let Some(c) = c else { return if window != 0 { if window == 2 { POSTURE_VL } else { POSTURE_VP } } else { POSTURE_U } };
    if c._config.get() & CONFIG_CHILDREN_FORBIDDEN != 0 { return POSTURE_F }
    if c._config.get() & CONFIG_AUTHORITATIVE != 0 { return POSTURE_A }
    if window != 0 { return if window == 2 { POSTURE_VL } else { POSTURE_VP } }
    // A pass's posture is its own reads in that pass (D-25): the sticky CONFIG_VERDICT is not a posture (S-50). A
    // plain read of a node this pass also read ahead takes the V rows: `seat.probed`.
    if c._type.get() == EFFECT_RENDER || c._config.get() & CONFIG_FRAME != 0 { return POSTURE_L }
    POSTURE_D
}

/// B1: open the seat of a pass at `recompute`'s head. The creator of a first pass is the RUNNING pass (the top of the
/// seat stack). `ownLane` is the node's own lane, decided by the caller from the node.
pub fn openSeat(el: &N, create: bool, creator: Option<&N>, ownLane: Option<Obj<Transaction>>) -> Obj<Seat> {
    let d = depth.get();
    let parent = if create && d >= 0 { seats.with(|s| s.get(d as usize)) } else { None };
    let creatorRunning = parent.is_some();
    // The owner's computed is a running pass (today's test for inheriting the lane). A `runWithOwner` into an owner
    // that is not running is not lane work by birth: "the swap is structure" (#3540); it enters a lane by reading.
    let seatOf = |n: &N| -> Option<Obj<Seat>> {
        let mut i = d;
        while i >= 0 {
            let s = seats.with(|a| a.get(i as usize)).unwrap();
            if s.node.get().is_some_and(|x| x.same(n)) { return Some(s) }
            i -= 1;
        }
        None
    };
    let ownerRunning = create && creator.is_some_and(|c| seatOf(c).is_some());
    let bornTx = if el._config.get() & CONFIG_HELD != 0
        && (el._statusFlags.get() & STATUS_UNINITIALIZED != 0 || el._config.get() & CONFIG_HELD_FRAME != 0)
    { Some(txOf(el)) } else { None };
    let mut world = WORLD_S;
    let mut lane: Option<Tx> = None;
    let mut vhold: Option<Tx> = None;
    let mut ahead = false;
    let mut creatorDirect = false;
    let mut creatorsWorld = WORLD_S;
    let mut creatorWorld = WORLD_S;
    if bornTx.is_some() { world = WORLD_H }
    if let Some(p) = &parent {
        // First pass: {world, lane, ahead} from the running creator pass. One level (D-25): the creator's own reads.
        creatorWorld = p.ownWorld.get();
        if creatorWorld > world { world = creatorWorld }
        // Display-ahead: the creator is in a lane or seated as a hold's verdict reader, or under a mount that was.
        creatorDirect = p.lane.with(|l| l.is_some()) || p.vhold.with(|v| v.is_some());
        ahead = p.ahead.get() || creatorDirect;
        // The branch this pass exists in (#4341, D-25): its owners' passes while they run.
        let mut o = el._parent.get();
        while let Some(on) = o {
            let cp = if on._root.get() { on._parentComputed.get() } else { Some(on.clone()) };
            let Some(cp) = cp else { break };
            let Some(s) = seatOf(&cp) else { break };
            if s.ownWorld.get() > creatorsWorld { creatorsWorld = s.ownWorld.get() }
            o = cp._parent.get();
        }
        // The creator's lane is inherited (its owner running); a verdict seat is not (D-25, #3851).
        if ownerRunning { lane = p.lane.get() }
    }
    if let Some(ol) = &ownLane {
        // A node whose staging sits in a hold's verdict lane re-passes as that hold's verdict reader (D-25).
        if laneOf(Some(ol)).is_none() {
            vhold = Some(resolveTx(&ol._parent.get().unwrap()));
            lane = None;
        } else {
            lane = Some(ol.clone());
        }
    }
    let probed: Set<AnyNode> = Set::new();
    if let Some(last) = lastProbed.with(|l| l.get(el)) { last.for_each(|n| probed.add(n)) }
    let seat = Obj::new(Seat {
        node: Slot::new(Some(el.clone())),
        create: Cell::new(create),
        world: Cell::new(world),
        ownWorld: Cell::new(WORLD_S),
        lane: Slot::new(lane),
        vhold: Slot::new(vhold),
        ahead: Cell::new(ahead),
        posture: Cell::new(POSTURE_U),
        bornTx: Slot::new(bornTx),
        creatorDirect: Cell::new(creatorDirect),
        creatorRunning: Cell::new(creatorRunning),
        creatorsWorld: Cell::new(creatorsWorld),
        creatorWorld: Cell::new(creatorWorld),
        bornLeaf: Cell::new(false),
        sawStaging: Cell::new(false),
        trail: Array::new(),
        probed,
        probedNow: Set::new(),
        plainReads: Array::new(),
        known: Cell::new(false),
    });
    depth.set(d + 1);
    seats.with(|s| s.set((d + 1) as usize, seat.clone()));
    seat.posture.set(postureOf(Some(el), 0));
    seat
}

/// Today's verdict seat: the hold whose verdict lane `passLane` is.
fn oldVerdictSeat() -> Option<Obj<Transaction>> {
    let pl = passLane.get()?;
    if laneOf(Some(&pl)).is_none() { Some(resolveTx(&pl._parent.get().unwrap())) } else { None }
}

/// Today's `passLane !== null`: the pass is a lane's work or a hold's verdict reader.
fn seated(seat: Option<&Seat>) -> bool { seat.is_some_and(|s| s.lane.with(|l| l.is_some()) || s.vhold.with(|v| v.is_some())) }

/// B2: the born-held decision at a first pass's end (world H, or a display-ahead mount's first pass that read a
/// staging), unless a nested derivation left pending (#4203, #4340).
pub fn bornHeld(seat: &Seat, isEffect: bool, pending: bool) -> bool {
    if !seat.create.get() { return false }
    if flushTransaction.get().is_none() && passTx.get().is_none() { return false }
    if seat.ahead.get() && !seat.creatorDirect.get() && !isEffect && pending { return seat.creatorWorld.get() == WORLD_H }
    seat.world.get() == WORLD_H || seat.bornLeaf.get() || (seat.ahead.get() && (seat.ownWorld.get() >= WORLD_FL || seat.sawStaging.get()))
}

/// Close the seat opened by `openSeat`. (A report throws in strict mode.)
pub fn closeSeat(seat: &Obj<Seat>) -> R<()> {
    let d = depth.get();
    if d < 0 || !seats.with(|s| s.get(d as usize)).is_some_and(|s| s.same(seat)) {
        return report("INV-seat", "B1", seat.node.get().as_ref(), None, "seat stack out of order", 0, 0);
    }
    seats.with(|s| s.clear_at(d as usize));
    depth.set(d - 1);
    Ok(())
}

/// A row's raise applied to the reader's seat (D-1: only up). A lane read moves the pass into the lane.
fn applyRaise(seat: &Seat, p: &Prediction) {
    seat.trail.push(p.row.get());
    let raise = p.raise.get();
    if raise & MARK_HOLD != 0 && seat.create.get() { seat.bornLeaf.set(true) }
    if raise & MARK_SR != 0 { seat.sawStaging.set(true) }
    // D-25: the leaf leaves the verdict seat before the read is served.
    if raise & MARK_LEAVE != 0 { seat.vhold.set(None) }
    if raise & RAISE_H != 0 && seat.ownWorld.get() < WORLD_H { seat.ownWorld.set(WORLD_H) }
    if raise & RAISE_FL != 0 && seat.ownWorld.get() < WORLD_FL { seat.ownWorld.set(WORLD_FL) }
    if seat.ownWorld.get() > seat.world.get() { seat.world.set(seat.ownWorld.get()) }
    // Display-ahead (today `route`): the pass is the hold's verdict reader unless already seated, already the
    // frame's (world > S), or a member of the frame a held pass of that hold built (D-25).
    if let Some(tx) = p.tx.get() {
        if raise & MARK_AH != 0
            && !seated(Some(seat))
            && seat.ownWorld.get() == WORLD_S
            && !(seatBornInto(Some(seat), &tx) && seat.node.get().unwrap()._config.get() & CONFIG_HELD_FRAME != 0)
        {
            seat.vhold.set(Some(resolveTx(&tx)));
        }
        if raise & RAISE_VSEAT != 0 {
            // (A lane the pass sat in links to the verdict lane, `enterLane`.)
            seat.vhold.set(Some(resolveTx(&tx)));
            seat.lane.set(None);
        }
    }
    if raise & RAISE_LANE != 0 && laneOf(p.lane.get().as_ref()).is_some() {
        let l = p.lane.get().unwrap();
        let s = seat.lane.get();
        if s.as_ref().map_or(true, |s| sameLane(s, &l) || !under(s, &l)) { seat.lane.set(Some(l)) }
        // The pass is the lane's now (a verdict seat it held links to the lane, `enterLane`).
        seat.vhold.set(None);
    }
}

/// Is lane `l` (or a lane linked to it) re-based over hold `t`'s answer (store/optimistic `Transaction.over`)?
fn laneOver(l: &Obj<Transaction>, t: &Obj<Transaction>) -> bool {
    let ht = resolveTx(t);
    let group: Vec<Tx> = match l._links.get() {
        Some(links) => { let mut v = vec![]; links.for_each(|u| v.push(u)); v }
        None => vec![l.clone()],
    };
    for u in group {
        if let Some(o) = u.over.get() {
            if resolveTx(&liveTx(&o).unwrap_or_else(|| o.clone())).same(&ht) { return true }
        }
    }
    false
}

/// Is `l` nested under `a`?
fn under(l: &Obj<Transaction>, a: &Obj<Transaction>) -> bool {
    let mut t = l._parent.get();
    while let Some(x) = t.filter(|x| x._lane.get()) {
        if x.same(a) { return true }
        t = x._parent.get();
    }
    false
}

/// The lane a pass is seated in, as the old code spells it: a verdict lane is a seating of posture V, not a lane.
fn laneOf(t: Option<&Obj<Transaction>>) -> Option<Obj<Transaction>> {
    let t = t?;
    if t._parent.get().and_then(|p| p._verdict.get()).is_some_and(|v| v.same(t)) { None } else { Some(t.clone()) }
}

// ─── The slot table

fn pred(row: &str, slot: u32, raise: u32, tx: Option<Obj<Transaction>>, lane: Option<Obj<Transaction>>) -> Obj<Prediction> {
    Obj::new(Prediction { row: Slot::new(row.to_string()), slot: Cell::new(slot), raise: Cell::new(raise), tx: Slot::new(tx), lane: Slot::new(lane) })
}

/// The tick's hold: the flush's transaction, or the pass transaction outside a flush.
fn tickHold() -> Option<Obj<Transaction>> { flushTransaction.get().or_else(|| passTx.get()) }

/// "Born into t" for the reading pass (`bornInto`): its own node is held by `t` and never committed.
fn seatBornInto(seat: Option<&Seat>, t: &Obj<Transaction>) -> bool {
    seat.and_then(|s| s.bornTx.get()).is_some_and(|b| resolveTx(&b).same(&resolveTx(t)))
}

/// A write not yet flushed (F-10): the committed value is what the pass sees, re-run in the flush that carries it.
fn unflushed(el: &AnyNode) -> bool {
    !globalQueue()._running.get() && el._pendingValue.with(|p| p.is_some()) && el._config.get() & CONFIG_PROMOTED == 0
}

/// The slot a read of `el` by `c` is served from, with the side effects the row predicts. Pure. `window`: 0 none,
/// 1 `isPending`, 2 `latest`; `spectate`: a bookkeeping read; `snapshot`: served from a hydration snapshot.
pub fn slot(c: Option<&N>, el: &AnyNode, tracked: bool, window: u32, spectate: bool, snapshot: bool) -> Obj<Prediction> {
    let p0 = |row: &str, slot: u32| pred(row, slot, 0, None, None);
    if snapshot { return p0("—", SLOT_SNAPSHOT) }
    let seat = currentSeat();
    let seatR = seat.as_deref();
    let posture = postureOf(c, window);
    let cfg = el._config.get();
    let st = el._statusFlags.get();
    let isFn = el.is_computed();
    let staged = el._pendingValue.with(|p| p.is_some());
    let held = cfg & CONFIG_HELD != 0;
    let uninit = st & STATUS_UNINITIALIZED != 0;
    let pending = st & STATUS_PENDING != 0;
    let errored = isFn && st & STATUS_ERROR != 0;
    let laneNode = cfg & CONFIG_OVERRIDE != 0;
    let guess = cfg & CONFIG_GUESS != 0;
    let stagedError = cfg & CONFIG_STAGED_ERROR != 0;
    // D-8: a plain signal's staging equal to its committed value: writes that netted, no proposal (#4452, #4485).
    let netted = staged && !isFn && !laneNode && { let (p, v) = (el._pendingValue.get().unwrap(), el._value.get()); p.strict_eq(&v) && p.object_is(&v) };
    // The staging as a slot: its value, or the error it stages (D-41).
    let stagedSlot = if stagedError { SLOT_E } else { SLOT_P };
    // The screen as a slot: the committed value, or the error still shown there (D-41 `throwShown`, #4110).
    let screen = if isFn && el._x.get().is_some_and(|x| x._shownError.with(|e| e.is_some())) { SLOT_E } else { SLOT_C };
    // f0: a flight with no value yet.
    let firstFlight = pending && uninit;
    let inLane = seatR.is_some_and(|s| s.lane.with(|l| l.is_some()));
    // `passLane !== null`: lane work, or a hold's verdict reader (a verdict seat is membership, not a rule, D-25).
    let inSeat = seated(seatR);
    let cUninit = c.is_some_and(|c| c._statusFlags.get() & STATUS_UNINITIALIZED != 0);
    let cType = c.map_or(0, |c| c._type.get());
    let running = globalQueue()._running.get();
    let ft = flushTransaction.get();
    // D-41 (#2897): an errored derivation's retry, a tracked re-read on a later cycle than the one that found the
    // error, re-runs it and reads again (compared on its own, a nested frame).
    let retry = errored && tracked && c.is_some() && el._time.get() < clock.get() && el._flags.get() & REACTIVE_ZOMBIE == 0;

    // ── U: no pass
    if posture == POSTURE_U {
        if laneNode && !(errored && !guess) {
            // Live guess / lane value (F-11); none (born in the lane, nothing yet: #4363).
            if !laneNP(el, guess, staged, uninit) { return p0("U3", SLOT_LV) }
            if pending { return p0("U3", SLOT_NR) }
        }
        if firstFlight { return p0("U2", SLOT_NR) } // F-9: no value yet
        // D-41: an errored derivation, or a shown error a write/retry has not yet replaced on the screen.
        if errored || el._x.get().is_some_and(|x| x._shownError.with(|e| e.is_some())) { return p0("U4", SLOT_E) }
        if uninit && staged { return p0("U2", SLOT_NR) } // D-23: born held, no screen
        return p0("U1", SLOT_C); // D-29 D-34 F-10 (s unflushed: C)
    }

    // ── F: children-forbidden (the frame; D-29)
    if posture == POSTURE_F {
        if laneNode && !(errored && !guess) {
            if !dispNP(el, uninit) { return p0("F1", SLOT_DV) }
            if pending { return p0("F1", SLOT_NR) } // nothing shown yet (#4362)
        }
        if retry { return p0("F1", SLOT_SNAPSHOT) }
        if errored { return p0("F1", SLOT_E) }
        if firstFlight || (uninit && staged) { return p0("F1", SLOT_NR) }
        // D-29: the committed value (lane work's frame reader over a flight: the screen, `throwShown`).
        return p0("F1", if pending && inSeat && !cUninit { screen } else { SLOT_C });
    }

    // ── A: authoritative (`until`, `refresh`); "other → as D" falls through under the A row id
    if posture == POSTURE_A && laneNode && !(errored && !guess) {
        // A folded guess (D-34) is the hold's world; `truthRead` otherwise.
        let l = txOf(el);
        if l.folded.with(|f| f.is_some()) && guess && seatR.is_some_and(|s| s.lane.with(|l| l.is_none())) {
            return pred("A1", if staged { SLOT_P } else { SLOT_C }, RAISE_H, Some(resolveTx(&l._parent.get().unwrap_or_else(|| l.clone()))), None);
        }
        return p0("A1", SLOT_T); // D-31
    }

    // ── Vl / Vp: inside a window (`latest` / `isPending`)
    let windowRow = || -> Obj<Prediction> {
        let latest = posture == POSTURE_VL;
        let owned = c.is_some_and(|c| c._config.get() & CONFIG_CHILDREN_FORBIDDEN == 0);
        let tr = owned && tracked;
        // The seam's verdict for a staging or flight not held (`provisionalVerdict`): once the flush has a hold the
        // reader is its verdict reader at once (`route`); before, it watches the seam.
        let seam = if tr && running { if ft.is_some() { MARK_AH } else { MARK_W } } else { 0 };
        // The seam's verdict for a flight (`pendingVerdict`): `latest` opens the flush's transaction for it.
        let seamFlight = if tr && running { if latest || ft.is_some() { MARK_AH } else { MARK_W } } else { 0 };
        let ah = if tr { MARK_AH } else { 0 };
        if laneNode && !(errored && !guess) {
            // Vl5 (D-22 D-34): a guess is the value; a derivation the lane's latest unless in flight, else its
            // display. `isPending` reads the display. The pass is the holder's verdict reader (AH(parent)).
            let l = txOf(el);
            let flying = pending; // (quiet re-asks are the verdict's business, not the slot's)
            let parent = l._parent.get().unwrap_or_else(|| l.clone());
            let row = if latest { "Vl5" } else { "Vp1" };
            if guess {
                let slot = if latest && l.folded.with(|f| f.is_some()) { if staged { SLOT_P } else { SLOT_C } } else { SLOT_LV };
                return pred(row, slot, ah, Some(parent), None);
            }
            // A derivation with nothing in either view (born in the lane, its first flight up, #4362 #4363): read as
            // any uninitialized node, the reader not moved into the verdict seat.
            if if latest && !flying { laneNP(el, guess, staged, uninit) } else { dispNP(el, uninit) } {
                if staged && !(pending && !uninit) { return pred(row, if latest && running { stagedSlot } else { SLOT_C }, seam, ft.clone(), None) }
                if pending { return pred(row, if uninit { SLOT_NR } else { SLOT_C }, if uninit { 0 } else { seamFlight }, ft.clone(), None) }
                return p0(row, if errored { SLOT_E } else { SLOT_C });
            }
            // A first load in flight with nothing produced yet (D-22): loading, unless an error answered it first.
            return pred(row, if latest && !flying { SLOT_LV } else { SLOT_DV }, ah, Some(parent), None);
        }
        // (An error is thrown last, as `verdictValue` does: a held or staged node answers through the rows above.)
        if held {
            let t = txOf(el);
            // The hold's own work reads its staging plainly, whatever it asks (D-25, #3884, #4341).
            if let Some(c) = c {
                if c._config.get() & CONFIG_HELD != 0 && resolveTx(&txOf(c)).same(&resolveTx(&t)) {
                    return pred(if latest { "Vl1''" } else { "Vp1''" },
                        if pending { SLOT_NR } else if staged { stagedSlot } else { SLOT_C },
                        if latest && !seatBornInto(seatR, &t) { RAISE_H } else { 0 }, Some(t), None);
                }
            }
            if !uninit {
                // Vl1' (#3460, as L7): a render effect outside the hold's own flush while its verdict lane is blocked
                // is a stale reader of it: the screen now, re-derived at the reveal.
                if latest && tr && cType == EFFECT_RENDER && !inSeat && t._verdict.get().is_some_and(|v| v._held.get())
                    && !ft.as_ref().is_some_and(|f| f.same(&t))
                {
                    return pred("Vl1'", SLOT_C, MARK_ST, Some(t), None);
                }
                // Vl1 (D-22 F-6): the proposal, a staged error included; Vl1g (D-34, #4689): a shown guess a
                // correction re-homed into the hold keeps the screen's value for `latest` until the commit.
                if latest && staged && keptGuess(el) && blocked(&t) { return pred("Vl1g", SLOT_C, ah, Some(t), None) }
                if latest && staged { return pred("Vl1", stagedSlot, ah, Some(t), None) }
                return pred(if latest { "Vl1" } else { "Vp1" }, SLOT_C, ah, Some(t), None);
            }
            // Born into the future: its staging is its only value (Vl4 b → P; Vp2: owned, the owner joins the hold).
            if staged && !pending {
                return pred(if latest { "Vl4" } else { "Vp2" }, stagedSlot, if owned && !latest { RAISE_H } else { 0 }, Some(t), None);
            }
            return pred(if latest { "Vl4" } else { "Vp2" }, SLOT_NR, 0, Some(t), None); // f0
        }
        if staged && !(pending && !uninit) {
            // Vl2/Vl3 (D-22 F-10): in a flush the staging (the seam's verdict); outside a flush the committed value
            // and a late re-run. `isPending`: the screen.
            if latest {
                if running { return pred("Vl2", stagedSlot, seam, ft.clone(), None) }
                return p0("Vl3", SLOT_C);
            }
            // A node born staged has no screen (D-22, D-23): the probe's read does what a read does.
            let raise = if running { seam } else if tr { MARK_W } else { 0 };
            if uninit { return pred("Vp2", stagedSlot, raise, ft.clone(), None) }
            return pred("Vp1", SLOT_C, raise, ft.clone(), None);
        }
        if pending {
            if uninit { return p0(if latest { "Vl4" } else { "Vp2" }, SLOT_NR) } // f0: loading, not pending
            // Vl4' (#3376, D-22): a staging beneath a newer question in flight. `latest` shows the proposal.
            if latest && staged {
                return if running { pred("Vl4'", stagedSlot, seamFlight, ft.clone(), None) } else { p0("Vl4'", SLOT_C) };
            }
            // f: below the async nothing newer exists: the seam's verdict (`pendingVerdict`).
            return pred(if latest { "Vl4" } else { "Vp1" }, SLOT_C, seamFlight, ft.clone(), None);
        }
        if errored { return p0(if latest { "Vl4" } else { "Vp1" }, SLOT_E) }
        p0(if latest { "Vl4" } else { "Vp1" }, SLOT_C)
    };
    if posture == POSTURE_VL || posture == POSTURE_VP {
        let p = windowRow();
        // A live `affects()` mark on the node or a dependency: not final by declaration; in a flush with a hold the
        // reader is its verdict reader whatever the value's row says.
        if posture == POSTURE_VP
            && tracked
            && c.is_some_and(|c| c._config.get() & CONFIG_CHILDREN_FORBIDDEN == 0)
            && ft.is_some()
            && GlobalQueue__marked.get().is_some_and(|marked| marked(el))
        {
            p.raise.set(p.raise.get() | MARK_AH);
            if p.tx.with(|t| t.is_none()) { p.tx.set(ft.clone()) }
        }
        return p;
    }

    // ── Common arms for L / D / V / A-as-D
    let leaf = posture == POSTURE_L;
    // (A truth reader that is also a verdict reader reads a hold's node as a verdict reader does.)
    let verdictReader = posture == POSTURE_V
        || seatR.is_some_and(|s| c.is_some_and(|c| s.node.get().is_some_and(|n| n.same(c))) && s.probed.has(el))
        || (posture == POSTURE_A && c.unwrap()._config.get() & CONFIG_VERDICT != 0);
    let rowBase = if posture == POSTURE_A { "A1/" } else { "" };
    let isEffect = cType != 0;
    // D-25's leaf treatment of a lane (L6/L7) is a render effect's, the binding that shows (#4283).
    let renderLeaf = cType == EFFECT_RENDER && (leaf || verdictReader);
    // The lane rows' side effects, carried into the plain rows when the lane has nothing to serve.
    let mut laneRaise = 0;
    let mut laneTx: Option<Tx> = None;
    let mut laneInto: Option<Tx> = None;
    let mut laneRow = String::new();

    // Lane node (CONFIG_OVERRIDE): the lane rows (`laneRead`).
    if laneNode && !(errored && !guess) {
        let l = txOf(el);
        let vlane = laneOf(Some(&l)).is_none();
        let flying = pending && !guess;
        let cHeldByFlush = c.is_some_and(|c| c._config.get() & CONFIG_HELD != 0 && ft.as_ref().is_some_and(|f| resolveTx(f).same(&txOf(c))));
        let row = if vlane { "V6" } else { "" };
        let orRow = |r: &str| if row.is_empty() { r.to_string() } else { row.to_string() };
        // Entering the lane: a lane's, the pass is the lane's (D4, D-25); a verdict lane's, the pass is the hold's
        // verdict reader, unless its branch exists only in the future (#4341) or it is a member of the frame a held
        // pass of the lane's hold built (D-25).
        let enter = if vlane {
            let s = seatR.unwrap();
            if inSeat
                || !(s.creatorsWorld.get() > WORLD_S
                    || (!isEffect && s.ownWorld.get() > WORLD_S)
                    || (seatBornInto(seatR, &l._parent.get().unwrap()) && c.unwrap()._config.get() & CONFIG_HELD_FRAME != 0))
            { RAISE_VSEAT } else { 0 }
        } else {
            RAISE_LANE
        };
        let enterTx = if vlane { l._parent.get() } else { None };
        let enterInto = if vlane { None } else { Some(l.clone()) };
        let laneHas = !laneNP(el, guess, staged, uninit) && !flying;
        // A folded lane (D-34): a deriving pass outside the lane reads the hold's world and joins it; lane work and
        // leaves keep the guess.
        if l.folded.with(|f| f.is_some()) && guess && !inLane && !leaf
            && !crate::store::store::hostFamilyNode(el).is_some_and(|n| c.is_some_and(|c| c.same(&n)))
        {
            return pred(&format!("{rowBase}D4'"), if staged { SLOT_P } else { SLOT_C }, RAISE_H,
                Some(resolveTx(&l._parent.get().unwrap_or_else(|| l.clone()))), None);
        }
        if !tracked {
            // An untracked read outside lane work: the screen (D4''); inside, the pass derives from the lane.
            if !inSeat {
                if !dispNP(el, uninit) { return pred(&orRow(&format!("{rowBase}D4''")), SLOT_DV, 0, None, None) }
                laneRow = orRow("D4''");
            } else if laneHas {
                return pred(&orRow(&format!("{rowBase}D4")), SLOT_LV, enter, enterTx, enterInto);
            } else {
                laneRaise = enter;
                laneTx = enterTx;
                laneInto = enterInto;
                laneRow = orRow("D4");
            }
        } else if renderLeaf {
            let s = seatR.unwrap();
            let never = flying && !el._x.get().unwrap()._shown.get();
            // D-25 (#4275, #4284): a leaf seated as a hold's verdict reader leaves the seat on a flight never shown,
            // or for a lane that is not that hold's, and reads from the frame's seat.
            let leave = match s.vhold.get() {
                Some(vh) if never || !vlane || !resolveTx(&vh).same(&resolveTx(&l._parent.get().unwrap())) => MARK_LEAVE,
                _ => 0,
            };
            let laneSeat = if leave != 0 { None } else if vlane { if s.vhold.with(|v| v.is_some()) { Some(l.clone()) } else { None } } else { s.lane.get() };
            let mut stale = false;
            if laneSeat.as_ref().map_or(true, |ls| !sameLane(ls, &l)) {
                // A flight never shown waits (NR); the lane has never shown: the screen is the committed value.
                if never && l._shown.get() { return pred(&orRow("L7"), SLOT_NR, MARK_ST | leave, Some(l), None) }
                // L7' (D-1): a leaf the flush's hold holds reads a shown verdict lane's staging as its frame's
                // (#4275, S-39). A guess lane's staging is the lane's, for its next reveal (#4666).
                if !guess && staged && cHeldByFlush && l._shown.get() && vlane { return pred(&orRow("L7'"), SLOT_P, leave, None, None) }
                if l._held.get() || flying {
                    // D-25: a stale reader of the lane, re-derived at the reveal; nothing on screen yet: NR (#4338).
                    if dispNP(el, uninit) { return pred(&orRow("L7"), SLOT_NR, MARK_ST | leave, Some(l), None) }
                    return pred(&orRow("L7"), SLOT_DV, MARK_ST | leave, Some(l), None);
                }
                stale = true;
            }
            // D-25: the lane's value; a flight of the lane's own is the lane's wait.
            if laneHas { return pred(&orRow("L6"), SLOT_LV, enter | leave, enterTx, enterInto) }
            laneRaise = enter | leave;
            laneTx = enterTx;
            laneInto = enterInto;
            laneRow = orRow(if stale { "L7" } else { "L6" });
        } else {
            // D4 (D-25): the lane's value, the pass enters the lane. A lane derivation in flight: NR (D4''', D-25).
            if laneHas { return pred(&orRow(&format!("{rowBase}D4")), SLOT_LV, enter, enterTx, enterInto) }
            laneRaise = enter;
            laneTx = enterTx;
            laneInto = enterInto;
            laneRow = orRow(&format!("{rowBase}{}", if flying { "D4'''" } else { "D4" }));
        }
        // Nothing to serve from the lane: `read` goes on with the lane entered. A flight: NR; else the plain rows.
        if flying { return pred(&laneRow, SLOT_NR, laneRaise, laneTx, laneInto) }
    }
    let carry = |p: Obj<Prediction>| -> Obj<Prediction> {
        if laneRaise != 0 {
            p.raise.set(p.raise.get() | laneRaise);
            if p.tx.with(|t| t.is_none()) { p.tx.set(laneTx.clone()) }
            if p.lane.with(|l| l.is_none()) { p.lane.set(laneInto.clone()) }
            p.row.set(format!("{laneRow}→{}", p.row.get()));
        }
        p
    };
    // `stagedScreen`: a verdict reader's plain read of a staging is the screen's once the frame has a hold, unless
    // born into it. `latest()` opens no transaction (#4393).
    let stagedScreen = ft.as_ref().is_some_and(|f| !seatBornInto(seatR, f));
    let heldRow = |errRow: &str| -> Obj<Prediction> {
        let t = txOf(el);
        let own = ft.as_ref().is_some_and(|f| f.same(&t)) || seatBornInto(seatR, &t);
        let r = |row: &str, slot: u32, raise: u32| pred(if errRow.is_empty() { row } else { errRow }, slot, raise, Some(t.clone()), None);
        let heldSlot = if pending { SLOT_NR } else if staged { stagedSlot } else { SLOT_C };
        let overSlot = if pending { screen } else if staged { stagedSlot } else { SLOT_C };
        let seatLane = || seatR.unwrap().lane.get().unwrap();
        if leaf {
            // L4 (D-9 D-1 D-25): inputs published, or born: the leaf has no screen to fall back to; it joins the hold
            // (D-4), and its children inherit its world (INV-seat-1). A staged error throws (D-41).
            if uninit { return r("L4", heldSlot, RAISE_H | MARK_TICK) }
            if cfg & CONFIG_INPUTS_PUBLISHED != 0 { return r("L4", heldSlot, RAISE_H) }
            if seatBornInto(seatR, &t) { return r("L2", heldSlot, RAISE_H) } // D-1
            // D6' (F-1, D-34 ¶3, #4536): lane work re-based over this hold's answer reads the hold's staging.
            if inLane && !(cUninit && pending) && laneOver(&seatLane(), &t) { return r("D6'", overSlot, 0) }
            if inLane && !(cUninit && pending) { return r("D6", screen, MARK_ST) } // lane work: the screen (D-25)
            if own { return r("L2", heldSlot, RAISE_H) } // D-3 D-1
            return r("L3", screen, MARK_ST); // D-3 D-9 D-25
        }
        if verdictReader {
            // V1 (D-23 D-25): a verdict reader is a frame reader (the screen, re-derived at the landing) unless born
            // into t or the hold's own work (D-25).
            if c.is_some_and(|c| c._config.get() & CONFIG_HELD != 0 && resolveTx(&txOf(c)).same(&resolveTx(&t))) {
                return r("V1''", heldSlot, if seatBornInto(seatR, &t) { 0 } else { RAISE_H });
            }
            if seatBornInto(seatR, &t) { return r("V1'", heldSlot, RAISE_H) }
            if uninit { return r("V1''", if pending { SLOT_NR } else { stagedSlot }, RAISE_H) } // no screen to serve
            return r("V1", screen, MARK_ST);
        }
        if inLane {
            // D6' (F-1, D-34 ¶3, #4536): re-based lane work reads the hold's staging; the hold's flight is not the
            // lane's own: the screen (D-25).
            if !(cUninit && pending) && laneOver(&seatLane(), &t) { return r(&format!("{rowBase}D6'"), overSlot, 0) }
            // D6 (D-25): lane work reading a hold's node: the screen, re-derived at that landing.
            if !(cUninit && pending) && !uninit && !seatBornInto(seatR, &t) { return r(&format!("{rowBase}D6"), screen, MARK_ST) }
            return r(&format!("{rowBase}D6'"), heldSlot, RAISE_H);
        }
        // D2 (D-1 D-10): the pass derives from the hold.
        if pending { return r(&format!("{rowBase}D2'"), SLOT_NR, RAISE_H) }
        r(&format!("{rowBase}D2"), if staged { stagedSlot } else { SLOT_C }, RAISE_H)
    };

    // Error (D-41): the error; the retry re-reads. The hold arms run first: a derivation of a held errored node joins
    // before it throws (D-1). A staged error replacing the shown one is served as the staging would be.
    if errored {
        let row = if leaf { "L8".to_string() } else { format!("{rowBase}D5") };
        let p = if held { heldRow(&row) } else { p0(&row, SLOT_E) };
        p.slot.set(if retry { SLOT_SNAPSHOT } else { SLOT_E });
        if !retry
            && stagedError
            && !uninit
            && p.raise.get() & MARK_ST == 0
            && !(verdictReader && c.unwrap()._config.get() & CONFIG_VERDICT != 0 && stagedScreen)
        {
            p.raise.set(p.raise.get() | RAISE_FL);
        }
        return carry(p);
    }

    // Held node.
    if held { return carry(heldRow("")) }

    // Staged this flush, not held.
    if staged {
        if unflushed(el) && !uninit {
            // F-10: an unflushed write: the committed value now and a late re-run in the flush that carries it.
            return carry(p0(&if leaf { "L1'".to_string() } else { format!("{rowBase}D1'") }, SLOT_C));
        }
        if uninit && !pending && spectate { return carry(p0("U2", SLOT_NR)) }
        // (F-9, as D1/L1: a staging beneath a flight is not what the reader sees: the flight decides below.)
        if !pending {
            let row = if renderLeaf { "L1".to_string() } else if inLane { format!("{rowBase}D7") } else { format!("{rowBase}D1") };
            // D1'' / L1'' / V3'' (D-8, #4452, #4485): writes that netted made no proposal: the staging for every
            // reader, raising nothing.
            if netted { return carry(p0(&format!("{row}''"), SLOT_P)) }
            if verdictReader && !uninit && c.unwrap()._config.get() & CONFIG_VERDICT != 0 {
                // V2/V3 (D-23 F-10 D-22): the screen once the tick has a hold, the staging before (the seam's verdict).
                if stagedScreen { return carry(pred("V2", screen, MARK_ST, ft.clone(), None)) }
                return carry(pred("V3", stagedSlot, RAISE_FL | MARK_W, tickHold(), None));
            }
            if inLane && seatR.unwrap().lane.get().unwrap().folded.with(|f| f.is_some()) && stagedScreen && !uninit {
                return carry(pred(&format!("{rowBase}D7'"), SLOT_C, MARK_ST, ft.clone(), None)); // folded lane work reads the screen (D-34)
            }
            // A pass reading a node born staged (uninitialized) has no screen to re-derive on: no Fl mark (#3969).
            let raise = if uninit { 0 } else { RAISE_FL | if inSeat || (isEffect && verdictReader) { MARK_W } else { 0 } };
            return carry(pred(&row, stagedSlot, raise, None, if inLane { seatR.unwrap().lane.get() } else { None }));
        }
    }

    // A flight, not held.
    if pending {
        // D-25: not the lane's own, the pass has a value, and so does the node (a first load in flight: NR, F-2).
        if inLane && !cUninit && !uninit { return carry(p0(&format!("{rowBase}D8"), screen)) }
        if verdictReader && !uninit {
            if cfg & CONFIG_INPUTS_PUBLISHED != 0 { return carry(pred("V4'", SLOT_NR, 0, ft.clone(), None)) }
            // D-23 D-9: the screen; in a flush the pass is the hold's verdict reader and a stale reader of the flight.
            if running { return carry(pred("V4", screen, MARK_ST | MARK_AH, ft.clone(), None)) }
            return carry(p0("V4", screen));
        }
        // A first answer staged this flush and re-asked in it (D-22, F-9): a pass with no value of its own, waiting
        // on it or not waiting at all, derives from it once a flush (`read`). Not lane work or a verdict lane's pass.
        if observeFlightHook.get().is_some()
            && cUninit && uninit && staged && !held && !stagedError && !isEffect && !inSeat
            && {
                let c = c.unwrap();
                c._flags.get() & REACTIVE_MISSED_WAKE != 0
                    || (c._pendingValue.with(|p| p.is_none())
                        && c._x.get().and_then(|x| x._served.get()) != Some(clock.get())
                        && (c._statusFlags.get() & STATUS_PENDING == 0 || {
                            let source = el._x.get().and_then(|x| x._error.get()).and_then(|e| errorSource(&e));
                            source.is_some_and(|s| c._x.get().and_then(|x| x._pendingSources.get()).is_some_and(|p| p.has(&s)))
                        }))
            }
        {
            return carry(p0(&format!("{rowBase}D3'"), SLOT_P));
        }
        return carry(p0(&if leaf { "L5".to_string() } else { format!("{rowBase}D3") }, SLOT_NR)); // F-2 D-25 / F-2 D-9
    }

    carry(p0(&if leaf { "L0".to_string() } else { format!("{rowBase}D0") }, SLOT_C)) // committed only
}

/// `laneValueOf(el) === NOT_PENDING`: a lane node with nothing in either view.
fn laneNP(_el: &AnyNode, guess: bool, staged: bool, uninit: bool) -> bool { !guess && !staged && uninit }

/// `screenOf(el) === NOT_PENDING`: nothing on screen for a lane node.
fn dispNP(_el: &AnyNode, uninit: bool) -> bool { uninit }

// ─── Shadow harness

/// `ShadowMismatch`
pub struct ShadowMismatch {
    pub kind: String,
    pub row: String,
    pub node: String,
    pub reader: String,
    pub expected: String,
    pub actual: String,
    pub count: Cell<u32>,
    pub detail: String,
    /// The generator case first seen in (`__SEAT_SHADOW_CASE__`), for a replay.
    pub case: Option<String>,
}

port::thread_local! {
    pub static mismatches: Map<String, Obj<ShadowMismatch>> = Map::new();
    pub static rowHits: Map<String, u32> = Map::new();
    pub static reads: Cell<u32> = const { Cell::new(0) };
    pub static passes: Cell<u32> = const { Cell::new(0) };
    pub static orphanReads: Cell<u32> = const { Cell::new(0) };
    /// `globalThis.__SEAT_SHADOW_STRICT__`
    pub static __SEAT_SHADOW_STRICT__: Cell<bool> = const { Cell::new(false) };
    /// `globalThis.__SEAT_SHADOW_CASE__`
    pub static __SEAT_SHADOW_CASE__: Slot<Option<String>> = const { Slot::new(None) };
    /// `globalThis.__SEAT_SHADOW_TRACE__`
    pub static __SEAT_SHADOW_TRACE__: Slot<Option<String>> = const { Slot::new(None) };
}

/// Set by a test setup to throw on the first disagreement instead of recording it.
fn strict() -> bool { __SEAT_SHADOW_STRICT__.get() }

fn nameOf(n: Option<&AnyNode>) -> String {
    let Some(n) = n else { return "—".into() };
    let name = n._name.get().to_option();
    let kind = if n.is_computed() { if n._type.get() != 0 { "effect" } else { "memo" } } else { "signal" };
    format!("{kind}{}#{}", name.filter(|s| !s.is_empty()).map(|s| format!(":{s}")).unwrap_or_default(), n.id.get().to_option().unwrap_or_else(|| "?".into()))
}

/// The node-state bits of the table, for a mismatch message.
fn stateOf(c: Option<&N>, el: Option<&AnyNode>) -> String {
    let Some(el) = el else { return String::new() };
    let st = el._statusFlags.get();
    let cfg = el._config.get();
    let mut bits: Vec<&str> = vec![];
    if el._pendingValue.with(|p| p.is_some()) { bits.push("s") }
    if cfg & CONFIG_HELD != 0 { bits.push("h") }
    if st & STATUS_UNINITIALIZED != 0 { bits.push("u") }
    if st & STATUS_PENDING != 0 { bits.push("f") }
    if st & STATUS_ERROR != 0 { bits.push("e") }
    if cfg & CONFIG_OVERRIDE != 0 { bits.push(if cfg & CONFIG_GUESS != 0 { "g" } else { "d" }) }
    if cfg & CONFIG_INPUTS_PUBLISHED != 0 { bits.push("ip") }
    if cfg & CONFIG_OVERRIDE != 0 || cfg & CONFIG_HELD != 0 {
        if let Some(t) = el._x.get().and_then(|x| x._transaction.get()) {
            if t._lane.get() {
                bits.push(if laneOf(Some(&t)).is_none() { "vlane" } else { "lane" });
                if t._parent.get().is_some_and(|p| !resolveTx(&p).same(&p)) { bits.push("parentMerged") }
            } else if !resolveTx(&t).same(&t) { bits.push("txMerged") }
            if t._shown.get() { bits.push("shown") }
            if t._held.get() { bits.push("lheld") }
            if t.folded.with(|f| f.is_some()) { bits.push("folded") }
        }
    }
    let seat = currentSeat();
    let mut cbits: Vec<String> = vec![];
    if let Some(c) = c {
        if c._statusFlags.get() & STATUS_UNINITIALIZED != 0 { cbits.push("cU".into()) }
        if c._config.get() & CONFIG_HELD != 0 {
            cbits.push(if c._config.get() & CONFIG_HELD_FRAME != 0 { "cHF" } else { "cH" }.into());
            let ct = c._x.get().and_then(|x| x._transaction.get());
            let et = el._x.get().and_then(|x| x._transaction.get());
            if let (Some(ct), Some(et)) = (ct, et) { cbits.push(if resolveTx(&ct).same(&resolveTx(&et)) { "cSameTx" } else { "cOtherTx" }.into()) }
        }
        if c._type.get() != 0 { cbits.push(format!("t{}", c._type.get())) }
    }
    if let Some(seat) = seat.as_ref().filter(|s| c.is_some_and(|c| s.node.get().is_some_and(|n| n.same(c)))) {
        cbits.push(format!("w{}", seat.world.get()));
        if seat.lane.with(|l| l.is_some()) { cbits.push("inLane".into()) }
        if seat.vhold.with(|v| v.is_some()) { cbits.push("vseat".into()) }
        if seat.ahead.get() { cbits.push("ahead".into()) }
    }
    let pl = passLane.get();
    cbits.push(if laneOf(pl.as_ref()).is_some() { "oldLane" } else if pl.is_some() { "oldVlane" } else { "oldNoLane" }.into());
    if let Some(ft) = flushTransaction.get() {
        cbits.push(if resolveTx(&ft).same(&ft) { "flushTx" } else { "flushTxMerged" }.into());
        if let Some(et) = el._x.get().and_then(|x| x._transaction.get()) {
            cbits.push(if resolveTx(&ft).same(&resolveTx(&et)) { "flushIsElTx" } else { "flushNotElTx" }.into());
        }
    } else if passTx.get().is_some() { cbits.push("passTx".into()) }
    format!("{} · {}", bits.join(" "), cbits.join(" "))
}

/// Records a mismatch (and traces it, with `__SEAT_SHADOW_TRACE__`); throws `[INVARIANT_VIOLATION]` when strict.
fn report(kind: &str, row: &str, reader: Option<&AnyNode>, node: Option<&AnyNode>, detail: &str, expected: u32, actual: u32) -> R<()> {
    let slotName = |s: u32| SLOT_NAMES.get(s as usize).map(|n| n.to_string()).unwrap_or_else(|| s.to_string());
    let key = format!("{kind}|{row}|{}|{}|{detail}", slotName(expected), slotName(actual));
    let m = match mismatches.with(|m| m.get(&key)) {
        Some(m) => m,
        None => {
            let m = Obj::new(ShadowMismatch {
                kind: kind.into(), row: row.into(), node: nameOf(node), reader: nameOf(reader),
                expected: slotName(expected), actual: slotName(actual), count: Cell::new(0), detail: detail.into(),
                // The generator case running (campaign / regression spec), for a replay.
                case: __SEAT_SHADOW_CASE__.get(),
            });
            mismatches.with(|ms| ms.set(key.clone(), m.clone()));
            m
        }
    };
    m.count.set(m.count.get() + 1);
    // (`process.stderr.write` in the TS, with `new Error().stack`: stderr here, without a stack.)
    if let Some(trace) = __SEAT_SHADOW_TRACE__.get() {
        if m.count.get() <= 3 && (key.contains(&trace) || row == trace) {
            let seat = currentSeat();
            let trail = |s: &Seat| { let mut v = vec![]; s.trail.for_each(|r| v.push(r)); v.join(",") };
            let d = depth.get();
            let parent = if d > 0 { seats.with(|s| s.get(d as usize - 1)) } else { None };
            let thrown = if actual == SLOT_NR || actual == SLOT_E {
                format!("\n  thrown: {}", format!("{:?}", lastThrown.get()).lines().take(6).collect::<Vec<_>>().join("\n  "))
            } else { String::new() };
            eprintln!("[seat-shadow] {key} reader {} node {} trail {} seat {} parent {} cfg {} elcfg {} elflags {}{thrown}",
                m.reader, m.node,
                seat.as_ref().map(|s| trail(s)).unwrap_or_default(),
                seat.as_ref().map(|s| format!("w{}/{} lane {} vhold {} ahead {}", s.world.get(), s.ownWorld.get(),
                    s.lane.with(|l| l.is_some()), s.vhold.with(|v| v.is_some()), s.ahead.get())).unwrap_or_else(|| "—".into()),
                parent.as_ref().map(|p| format!("{} w{}/{} flags {:b} trail {}", nameOf(p.node.get().as_ref()), p.world.get(),
                    p.ownWorld.get(), p.node.get().unwrap()._flags.get(), trail(p))).unwrap_or_else(|| "-".into()),
                reader.map(|r| format!("{:b}", r._config.get())).unwrap_or_else(|| "-".into()),
                node.map(|n| format!("{:b}", n._config.get())).unwrap_or_else(|| "-".into()),
                node.map(|n| format!("{:b}", n._flags.get())).unwrap_or_else(|| "-".into()));
        }
    }
    if strict() {
        return Err(Thrown::new(JsError(format!(
            "[INVARIANT_VIOLATION] {kind}: row {row} — {detail}; expected {}, got {}; reader {} node {}",
            m.expected, m.actual, m.reader, m.node))));
    }
    Ok(())
}

/// What `shadowReport` returns
pub struct ShadowRecord {
    pub reads: u32,
    pub passes: u32,
    pub orphanReads: u32,
    pub rows: Map<String, u32>,
    pub mismatches: Array<Obj<ShadowMismatch>>,
    /// Known differences hit, by issue number (`shadowKnown`).
    pub known: Map<String, u32>,
}

/// The shadow's record, for a reporter.
pub fn shadowReport() -> ShadowRecord {
    let rows = Map::new();
    rowHits.with(|r| r.for_each(|k, v| rows.set(k, v)));
    let ms = Array::new();
    mismatches.with(|m| m.for_each(|_, v| ms.push(v)));
    let known_ = Map::new();
    knownHits.with(|k| k.for_each(|k, v| known_.set(k, v)));
    ShadowRecord { reads: reads.get(), passes: passes.get(), orphanReads: orphanReads.get(), rows, mismatches: ms, known: known_ }
}
pub fn shadowReset() {
    mismatches.with(|m| m.clear());
    rowHits.with(|m| m.clear());
    knownHits.with(|m| m.clear());
    reads.set(0);
    passes.set(0);
    orphanReads.set(0);
}

/// Per-read frame: the decision point stores the prediction and a snapshot of the reader's flags; the return site
/// stores the slot the old decider chose.
pub struct ReadFrame {
    pub c: Slot<Option<N>>,
    pub el: Slot<Option<AnyNode>>,
    pub prediction: Slot<Option<Obj<Prediction>>>,
    pub flagsBefore: Cell<u32>,
    pub laneBefore: Slot<Option<Obj<Transaction>>>,
    pub posture: Cell<u32>,
    pub actual: Cell<u32>,
}

port::thread_local! {
    pub static frames: Array<Obj<ReadFrame>> = Array::new();
    pub static readDepth: Cell<i32> = const { Cell::new(-1) };
    /// True while the body of `read` runs for the frame on top (consumed by the re-entry).
    pub static shadowBypass: Cell<bool> = const { Cell::new(false) };
}

pub fn shadowEnter() {
    readDepth.set(readDepth.get() + 1);
    let i = readDepth.get() as usize;
    let f = match frames.with(|a| a.get(i)) {
        Some(f) => f,
        None => {
            let f = Obj::new(ReadFrame {
                c: Slot::new(None), el: Slot::new(None), prediction: Slot::new(None), flagsBefore: Cell::new(0),
                laneBefore: Slot::new(None), posture: Cell::new(POSTURE_U), actual: Cell::new(SLOT_NONE),
            });
            frames.with(|a| a.set(i, f.clone()));
            f
        }
    };
    f.c.set(None);
    f.el.set(None);
    f.prediction.set(None);
    f.actual.set(SLOT_NONE);
    shadowBypass.set(true);
}
pub fn shadowConsumeBypass() -> bool {
    if shadowBypass.get() {
        shadowBypass.set(false);
        return true;
    }
    false
}

/// The decision point of `read`/`verdictValue`: where today's deciders begin. Records the prediction for the frame
/// on top.
pub fn shadowExpect(c: Option<&N>, el: &AnyNode, tracked: bool, window: u32, spectate: bool, snapshot: bool) {
    if readDepth.get() < 0 { return }
    let f = frames.with(|a| a.get(readDepth.get() as usize)).unwrap();
    f.c.set(c.cloned());
    f.el.set(Some(el.clone()));
    f.flagsBefore.set(c.map_or(0, |c| c._flags.get()));
    f.laneBefore.set(passLane.get());
    f.posture.set(postureOf(c, window));
    // A read inside a window: the node is read ahead by this pass from here.
    if let Some(seat) = currentSeat() {
        if c.is_some_and(|c| seat.node.get().is_some_and(|n| n.same(c))) {
            if window != 0 {
                seat.probed.add(el.clone());
                seat.probedNow.add(el.clone());
            } else if tracked && !seat.plainReads.includes(el) {
                seat.plainReads.push(el.clone());
            }
        }
    }
    f.prediction.set(Some(slot(c, el, tracked, window, spectate, snapshot)));
}

/// A raise issued outside `read` (the store's read path calls the kept shims directly). Applied to the shadow seat
/// when no read frame of `c` is open.
pub fn shadowExternalRaise(c: &N, raise: u32, lane: Option<Obj<Transaction>>, tx: Option<Obj<Transaction>>) {
    if readDepth.get() >= 0 && frames.with(|a| a.get(readDepth.get() as usize)).unwrap().c.get().is_some_and(|x| x.same(c)) { return }
    let Some(seat) = currentSeat() else { return };
    if !seat.node.get().is_some_and(|n| n.same(c)) { return }
    applyRaise(&seat, &pred("ext", raise, raise, tx, lane));
    seat.trail.pop();
}

/// The pass entered a verdict window (`markVerdictReader`): a verdict reader from here, unless its running creators
/// read the future or a staging (#4341).
pub fn shadowWindow(c: &N) {
    let Some(seat) = currentSeat() else { return };
    if !seat.node.get().is_some_and(|n| n.same(c)) { return }
    if seat.creatorsWorld.get() > seat.ownWorld.get() {
        seat.ownWorld.set(seat.creatorsWorld.get());
        let d = depth.get();
        let parentNode = if d > 0 { seats.with(|s| s.get(d as usize - 1)).and_then(|s| s.node.get()) } else { None };
        seat.trail.push(format!("win{}:{}", seat.creatorsWorld.get(), nameOf(parentNode.as_ref())));
    }
    if seat.ownWorld.get() > seat.world.get() { seat.world.set(seat.ownWorld.get()) }
}

/// A boundary's display-ahead swap (`fallback`, #3540 #4337): the output's pass is seated where the re-arm's `on`
/// pass was.
pub fn shadowSwapSeat(out: &N, l: &Obj<Transaction>) {
    if laneOf(Some(l)).is_none() { shadowExternalRaise(out, RAISE_VSEAT, None, l._parent.get()) }
    else { shadowExternalRaise(out, RAISE_LANE, Some(l.clone()), None) }
}

/// The swap is structure (#3540, #4337): the output's seat around `fallback`'s `read(b._fb)`, saved before ..
pub fn shadowSeatSave(out: &N) -> Option<(Option<Obj<Transaction>>, Option<Obj<Transaction>>)> {
    let seat = currentSeat()?;
    if !seat.node.get().is_some_and(|n| n.same(out)) { return None }
    Some((seat.lane.get(), seat.vhold.get()))
}
/// .. and restored after.
pub fn shadowSeatRestore(out: &N, saved: Option<(Option<Obj<Transaction>>, Option<Obj<Transaction>>)>) {
    let Some((lane, vhold)) = saved else { return };
    let Some(seat) = currentSeat() else { return };
    if !seat.node.get().is_some_and(|n| n.same(out)) { return }
    seat.lane.set(lane);
    seat.vhold.set(vhold);
}

/// A return site of the old deciders: the slot it serves.
pub fn shadowActual(s: u32) {
    if readDepth.get() >= 0 { frames.with(|a| a.get(readDepth.get() as usize)).unwrap().actual.set(s) }
}

port::thread_local! {
    /// Trace aid: the last error a shadowed read threw.
    pub static lastThrown: Slot<Option<Thrown>> = const { Slot::new(None) };
}
pub fn shadowThrown(e: &Thrown) { lastThrown.set(Some(e.clone())) }

/// `KnownDifference["kind"]`: what differs
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum KnownKind { Slot, World, Born }

/// Known differences: today's deciders wrong by rule, filed, and fixed by the swap by construction; each names the
/// issue and the exact shape, so the differential stays zero elsewhere.
pub struct KnownDifference {
    /// An issue, or the rule and rows a difference the optimism spike removes is ruled under.
    pub label: &'static str,
    pub kind: KnownKind,
    /// The rows (a read's) or "B2" (the close's).
    pub rows: &'static [&'static str],
    /// The table's answers and today's (slots, worlds, or 1/0 for born).
    pub expected: &'static [u32],
    pub actual: &'static [u32],
    pub when: fn(&N, Option<&AnyNode>, &Seat) -> bool,
}

/// The old pass-wide verdict posture: the sticky CONFIG_VERDICT, or a seat in a hold's verdict lane (membership).
fn passWideVerdict(c: &N) -> bool { c._config.get() & CONFIG_VERDICT != 0 || oldVerdictSeat().is_some() }

pub static known: [KnownDifference; 5] = [
    // A verdict reader born into T run by another transaction's flush.
    KnownDifference { label: "#4426", kind: KnownKind::Slot, rows: &["V1'"], expected: &[SLOT_P], actual: &[SLOT_C],
        when: |c, el, seat| c._config.get() & CONFIG_VERDICT != 0
            && flushTransaction.get().is_some_and(|ft| seatBornInto(Some(seat), &txOf(el.unwrap())) && !resolveTx(&ft).same(&resolveTx(&txOf(el.unwrap())))) },
    // The old deciders make a probing pass a verdict reader for every held read in it (S-49, S-50).
    KnownDifference { label: "D-25 pass-wide posture (S-49, S-50)", kind: KnownKind::Slot,
        rows: &["D1", "D2", "D3", "L1", "L2", "L5", "D2'", "L4"], expected: &[SLOT_P, SLOT_NR, SLOT_E], actual: &[SLOT_C, SLOT_E],
        when: |c, _, _| passWideVerdict(c) },
    // The same pass-wide posture on the join (D-1).
    KnownDifference { label: "D-25 pass-wide posture (S-49, S-50)", kind: KnownKind::World,
        rows: &["D1", "D2", "D2'", "L1", "L2", "L0", "D0", "L4"], expected: &[WORLD_H], actual: &[WORLD_S],
        when: |c, _, _| passWideVerdict(c) },
    // The hold's own work seated in the hold's verdict lane by membership reads the screen (#3884, #4341).
    KnownDifference { label: "D-25 verdict-lane membership over the hold's own work", kind: KnownKind::Slot,
        rows: &["V1''", "Vp1''", "Vl1''"], expected: &[SLOT_P, SLOT_NR], actual: &[SLOT_C],
        when: |_, _, _| oldVerdictSeat().is_some() },
    // The same, on the join.
    KnownDifference { label: "D-25 verdict-lane membership over the hold's own work", kind: KnownKind::World,
        rows: &["V1''", "Vl1''"], expected: &[WORLD_H], actual: &[WORLD_S],
        when: |_, _, _| oldVerdictSeat().is_some() },
];

port::thread_local! {
    pub static knownHits: Map<String, u32> = Map::new();
    /// The old born-held test's creator (`creatorPass(oldcontext)`), for the close's known entries.
    pub static shadowOldCreator: Slot<Option<N>> = const { Slot::new(None) };
}
pub fn shadowKnownHits() -> Map<String, u32> { knownHits.with(|k| k.clone()) }

/// Whether a difference is a known one (counted under its label instead of a mismatch).
fn shadowKnown(kind: KnownKind, row: &str, expected: u32, actual: u32, c: Option<&N>, el: Option<&AnyNode>, seat: Option<&Seat>) -> bool {
    let (Some(c), Some(seat)) = (c, seat) else { return false };
    if !seat.node.get().is_some_and(|n| n.same(c)) { return false }
    for k in known.iter() {
        if k.kind == kind && k.rows.contains(&row) && k.expected.contains(&expected) && k.actual.contains(&actual) && (k.when)(c, el, seat) {
            let label = k.label.to_string();
            knownHits.with(|h| h.set(label.clone(), h.get(&label).unwrap_or(0) + 1));
            return true;
        }
    }
    false
}

/// The body returned (or threw: `thrown` is the slot of the throw). Compare, apply the predicted raise to the shadow
/// seat, pop.
pub fn shadowLeave(thrown: u32) -> R<()> {
    if readDepth.get() < 0 { return Ok(()) }
    let f = frames.with(|a| a.get(readDepth.get() as usize)).unwrap();
    readDepth.set(readDepth.get() - 1);
    shadowBypass.set(false);
    let p = f.prediction.get();
    let c = f.c.get();
    let el = f.el.get();
    // (Nothing is retained between reads: gc.test.ts watches the graph.)
    f.c.set(None);
    f.el.set(None);
    f.prediction.set(None);
    let Some(p) = p else { return Ok(()) }; // no decision point reached: outside the table
    reads.set(reads.get() + 1);
    let row = p.row.get();
    rowHits.with(|h| h.set(row.clone(), h.get(&row).unwrap_or(0) + 1));
    // (A truth read's own NotReady is the T slot's: `truthRead` throws when the truth is not available yet.)
    let actual = if thrown != SLOT_NONE { if thrown == SLOT_NR && f.actual.get() == SLOT_T { SLOT_T } else { thrown } } else { f.actual.get() };
    let posture = f.posture.get();
    let seat = currentSeat();
    let seatIsC = seat.as_ref().is_some_and(|s| c.as_ref().is_some_and(|c| s.node.get().is_some_and(|n| n.same(c))));
    let pslot = p.slot.get();
    // A known difference (filed): the read's side effects on the seat are the table's; the old seat is not compared
    // after it this pass, as the two have parted by construction.
    if pslot != SLOT_SNAPSHOT && actual != pslot && shadowKnown(KnownKind::Slot, &row, pslot, actual, c.as_ref(), el.as_ref(), seat.as_deref()) {
        if seatIsC {
            let seat = seat.unwrap();
            if p.raise.get() & (MARK_AH | RAISE_VSEAT) != 0 && p.tx.with(|t| t.is_none()) { p.tx.set(flushTransaction.get()) }
            applyRaise(&seat, &p);
            seat.known.set(true);
        }
        return Ok(());
    }
    // A read inside an `isPending` window is reads-only (D-23): its slot is not compared, its side effects are.
    if pslot != SLOT_SNAPSHOT && actual != pslot && posture != POSTURE_VP {
        report("INV-seat-3", &row, c.as_ref(), el.as_ref(),
            &format!("slot ({} posture; {})", POSTURE_NAMES[posture as usize], stateOf(c.as_ref(), el.as_ref())), pslot, actual)?;
    }
    if seatIsC {
        let seat = seat.unwrap();
        let c = c.unwrap();
        // A verdict read of a flight opens the flush's transaction if none has (`observeFlight`): the hold the seat
        // names is the one the read left behind.
        if p.raise.get() & (MARK_AH | RAISE_VSEAT) != 0 && p.tx.with(|t| t.is_none()) { p.tx.set(flushTransaction.get()) }
        applyRaise(&seat, &p);
        // World agreement: the pass's own world against its flags (wiped at the pass's head): JOINED is H. A leaf's
        // too (INV-seat-1, D-25).
        if (actual == pslot || posture == POSTURE_VP) && !seat.known.get() {
            // The join is a rule (D-1): compared. The Fl rank and the verdict seat are mechanism: not compared.
            let flagWorld = if c._flags.get() & REACTIVE_JOINED != 0 { WORLD_H } else { WORLD_S };
            let seatJoined = if seat.ownWorld.get() == WORLD_H { WORLD_H } else { WORLD_S };
            // (A render effect's membership is the tick's, D-4: not a join.)
            if flagWorld != seatJoined && c._type.get() == 0 {
                if shadowKnown(KnownKind::World, &row, seat.ownWorld.get(), flagWorld, Some(&c), el.as_ref(), Some(&seat)) {
                    seat.known.set(true);
                    return Ok(());
                }
                report("INV-seat-3", &row, Some(&c), el.as_ref(), &format!(
                    "join after the read (old {}, new {}; {} posture; raise {}, {})",
                    if flagWorld == WORLD_H { "joined" } else { "not" }, if seatJoined == WORLD_H { "joined" } else { "not" },
                    POSTURE_NAMES[posture as usize], p.raise.get(), stateOf(Some(&c), el.as_ref())), pslot, actual)?;
            }
        }
    } else if c.is_some() {
        orphanReads.set(orphanReads.get() + 1);
    }
    Ok(())
}

/// `recompute`'s head, after the old seating: the new seat beside it. (`mount`: truthy, the old ahead-ness.)
pub fn shadowSeatOpen(el: &N, create: bool, creator: Option<&N>, ownLane: Option<Obj<Transaction>>, mount: bool, creatorJoined: bool) -> R<Obj<Seat>> {
    let seat = openSeat(el, create, creator, ownLane);
    passes.set(passes.get() + 1);
    let old = laneOf(passLane.get().as_ref());
    if !optSame(&seat.lane.get(), &old) {
        report("INV-seat-3", "B1", Some(el), None, &format!(
            "seatLane (old {}, new {}; create {create}, creator running {})",
            if old.is_some() { "lane" } else { "null" }, if seat.lane.with(|l| l.is_some()) { "lane" } else { "null" },
            seat.creatorRunning.get()), 0, 0)?;
    }
    // The verdict seat is membership, not a rule (D-25): not compared. INV-seat-2: posture is the node's own.
    if seat.posture.get() != postureOf(Some(el), 0) { report("INV-seat-2", "B1", Some(el), None, "posture inherited", 0, 0)? }
    // Old "ahead" for a first pass: the mount (creator's lane or its mount's). Old inherited world: the owner's
    // computed's JOINED (F-mount reading B; the seat reads the running pass, A).
    if create {
        let oldAhead = mount;
        if oldAhead != seat.ahead.get() {
            report("INV-seat-3", "B1", Some(el), None, &format!(
                "ahead (old {oldAhead}, new {}; creator running {}, creator {})",
                seat.ahead.get(), seat.creatorRunning.get(), nameOf(creator)), 0, 0)?;
        }
        // (F-mount, reading A: the creator is the running pass, the seat stack's top; a `runWithOwner` into another
        // owner is the retired path, and the born-held decision at the close still compares.)
        let d = depth.get();
        let prev = if d > 0 { seats.with(|s| s.get(d as usize - 1)) } else { None };
        let ownerIsRunningPass = creator.is_none() || prev.as_ref().is_some_and(|p| creator.is_some_and(|c| p.node.get().is_some_and(|n| n.same(c))));
        // (A creator in a known deviation: its world and the code's parted by construction, and so does what it
        // hands down.)
        let creatorKnown = prev.as_ref().is_some_and(|p| p.known.get());
        if creatorKnown { seat.known.set(true) }
        if ownerIsRunningPass && !creatorKnown && creatorJoined != (seat.creatorWorld.get() == WORLD_H) {
            report("INV-seat-3", "B1", Some(el), None, &format!(
                "inherited world (old creator {}, new {}; creator running {})",
                if creatorJoined { "JOINED" } else { "not joined" }, seat.creatorWorld.get(), seat.creatorRunning.get()), 0, 0)?;
        }
    }
    Ok(seat)
}

/// `recompute`'s finally: the born-held decision beside the old one.
pub fn shadowSeatClose(el: &N, isEffect: bool, oldJoined: bool, oldCreator: Option<&N>, oldMount: bool) -> R<()> {
    let seat = currentSeat();
    let Some(seat) = seat.filter(|s| s.node.get().is_some_and(|n| n.same(el))) else {
        return report("INV-seat", "B2", Some(el), None, "no seat open for the pass", 0, 0);
    };
    let oldCreatorJoined = oldCreator.is_some_and(|c| c._flags.get() & REACTIVE_JOINED != 0);
    // (A known difference in this pass: the two seats parted by construction.)
    if seat.known.get() {
        let d = depth.get();
        seats.with(|s| s.clear_at(d as usize));
        depth.set(d - 1);
        return Ok(());
    }
    let trailTail = |s: &Seat| { let mut v = vec![]; s.trail.for_each(|r| v.push(r)); let n = v.len(); v[n.saturating_sub(4)..].join(",") };
    // The lane the pass ends in (before `laneStage` judges whether it left).
    let old = laneOf(passLane.get().as_ref());
    if !optSame(&seat.lane.get(), &old) {
        report("INV-seat-3", "B2", Some(el), None, &format!(
            "seatLane at the pass's end (old {}, new {}; rows {})",
            if old.is_some() { "lane" } else { "null" }, if seat.lane.with(|l| l.is_some()) { "lane" } else { "null" },
            trailTail(&seat)), 0, 0)?;
    }
    // (A pass a lane seats publishes as lane work today: the born-held arm is not reached; the shadow compares only
    // where it is.)
    if seat.create.get() && !seated(Some(&seat)) && passLane.get().is_none() {
        let pending = el._statusFlags.get() & STATUS_PENDING != 0;
        let tick = flushTransaction.get().is_some() || passTx.get().is_some();
        let oldBorn = tick && (oldJoined || oldCreatorJoined);
        let newBorn = bornHeld(&seat, isEffect, pending);
        shadowOldCreator.set(oldCreator.cloned());
        let knownBorn = oldBorn != newBorn && shadowKnown(KnownKind::Born, "B2", newBorn as u32, oldBorn as u32, Some(el), None, Some(&seat));
        shadowOldCreator.set(None);
        if oldBorn != newBorn && !knownBorn {
            let d = depth.get();
            let prevNode = if d > 0 { seats.with(|s| s.get(d as usize - 1)).and_then(|s| s.node.get()) } else { None };
            let creatorDesc = match oldCreator {
                None => "none".to_string(),
                Some(oc) => format!("{} {} {}",
                    if oc._flags.get() & REACTIVE_RECOMPUTING_DEPS != 0 { "running" } else { "idle" },
                    if oldCreatorJoined { "JOINED" } else { "not joined" },
                    if prevNode.is_some_and(|n| n.same(oc)) { "= running pass" } else { "≠ running pass" }),
            };
            report("INV-seat-3", "B2", Some(el), None, &format!(
                "born held (old {oldBorn}, new {newBorn}; world {}/{}/{}, ahead {}, mount {oldMount}, pending {pending}, old creator {creatorDesc}, rows {})",
                seat.world.get(), seat.ownWorld.get(), seat.creatorWorld.get(), seat.ahead.get(), trailTail(&seat)), 0, 0)?;
        }
    }
    // D-25 against the old sticky verdict bit: a node probed on the previous pass, read plainly on this one and not
    // probed again (the carry-over, S-50). Pass-level, reported once per pass.
    let mut carried = false;
    seat.probed.for_each(|n| if !carried && !seat.probedNow.has(&n) && seat.plainReads.includes(&n) { carried = true });
    if carried {
        let label = "D-25 carry-over (S-50)".to_string();
        knownHits.with(|h| h.set(label.clone(), h.get(&label).unwrap_or(0) + 1));
    }
    lastProbed.with(|l| l.set(el.clone(), seat.probedNow.clone()));
    // (A boundary's output sets its own CONFIG_FRAME at the head of its body, and a probe sets CONFIG_VERDICT: the
    // node's own transitions.)
    let posture = postureOf(Some(el), 0);
    if seat.posture.get() != posture && el._config.get() & CONFIG_VERDICT == 0 && seat.posture.get() != POSTURE_V && posture != POSTURE_L {
        report("INV-seat-2", "B2", Some(el), None, &format!(
            "posture changed during the pass ({} → {})", POSTURE_NAMES[seat.posture.get() as usize], POSTURE_NAMES[posture as usize]), 0, 0)?;
    }
    closeSeat(&seat)
}

/// The module's `if (__TEST__)` load: `globalThis.__SEAT_SHADOW__ = { report, reset }`, and with
/// `SEAT_SHADOW_REPORT=<file>` in the environment a JSON line of `shadowReport()` appended at process exit.
pub fn installReportSink() { unported("seat.ts __SEAT_SHADOW__ report sink") }

#[cfg(not(limonite))]
mod trace {
    use super::*;
    use gcmodule::Tracer;
    impl port::Trace for Prediction {
        fn trace(&self, t: &mut Tracer) { self.tx.trace(t); self.lane.trace(t) }
        fn is_type_tracked() -> bool { true }
    }
    impl port::Trace for Seat {
        fn trace(&self, t: &mut Tracer) {
            self.node.trace(t); self.lane.trace(t); self.vhold.trace(t); self.bornTx.trace(t);
            self.probed.trace(t); self.probedNow.trace(t); self.plainReads.trace(t);
        }
        fn is_type_tracked() -> bool { true }
    }
    impl port::Trace for ShadowMismatch {}
    impl port::Trace for ReadFrame {
        fn trace(&self, t: &mut Tracer) { self.c.trace(t); self.el.trace(t); self.prediction.trace(t); self.laneBefore.trace(t) }
        fn is_type_tracked() -> bool { true }
    }
}
