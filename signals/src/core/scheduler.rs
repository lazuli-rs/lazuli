//! Port of `src/core/scheduler.ts`: transactions (holds, merges, landings), the optional-module hooks, the global
//! queue (flush, the seam, the effect phase), staging and commits, halting.
//!
//! Conventions used throughout:
//! * a JS value is a `Value`; `Option<Value>` where `NOT_PENDING` (`None`) can come back, as `_pendingValue` has it;
//! * a class `static` (`GlobalQueue._slotFlight`) is a thread-local named `GlobalQueue_` + the field
//!   (`GlobalQueue__slotFlight`). `_update`, `_dispose` and `_runEffect` are called directly (core.rs
//!   `GlobalQueue_update`, owner.rs `disposeChildren`, effect.rs `runEffect`): Rust has no import cycle to break;
//! * an `unknown`-returning predicate (`hiddenHook`, `reruns`) returns `bool` (its truthiness is all callers use).
#![allow(non_snake_case, dead_code, unused_variables)]
use super::constants::*;
use super::core::{adopter, dispatchingEvent, ext, isSame, markUnflushedStaged, recompute, resyncUnflushedCompanions};
use super::error::{NotReadyError, StatusError};
use super::error_hooks::ClientErrorHook;
use super::graph::{sweepDormant, trimStaleDeps};
use super::heap::{deleteFromHeap, enqueueSub, markNode, runHeap};
use super::owner::{disposeChildren, rethrowCleanupError};
use super::types::{Disposal, Heap, N};
use super::{Global, R};
use port::{Array, Func, Obj, Set, Slot, Thrown, Trace, Value, WeakMap};
use std::cell::Cell;
use std::rc::Rc;
use port::LocalKey;

/// A transaction or a lane (`Transaction` is an object compared by identity)
pub type Tx = Obj<Transaction>;

/// `QueueCallback = (type: number) => void`; a run can throw (an effect's escalation rethrows)
pub type QueueCallback = Func<dyn Fn(u32) -> R<()>>;
/// `[QueueCallback[], QueueCallback[]]`: render and user runs. An array object of its own: the pair is swapped
/// whole (`this._queues = lanes = [[], []]`) while other bindings still hold the old one.
pub type QueuePair = Array<Array<QueueCallback>>;
/// `[[], []]`
pub fn newQueues() -> QueuePair {
    let q = Array::new();
    q.push(Array::new());
    q.push(Array::new());
    q
}
/// `pair[i]`
pub fn queueAt(p: &QueuePair, i: usize) -> Array<QueueCallback> { p.get(i).unwrap() }
/// A module-level `const` array (a thread-local handle)
pub fn arr<T: Clone + Trace>(k: &'static LocalKey<Array<T>>) -> Array<T> { k.with(|a| a.clone()) }
/// `n._x?._transaction`
pub fn xTx(n: &N) -> Option<Tx> { n._x.get().and_then(|x| x._transaction.get()) }
/// `(e as any).source`: the node a `StatusError` or `NotReadyError` names
pub fn errorSource(e: &Thrown) -> Option<N> {
    if let Some(s) = e.downcast_ref::<StatusError>() { return Some(s.source.clone()) }
    e.downcast_ref::<NotReadyError>().and_then(|n| n.source.clone())
}
/// `a.splice(0)`: removes and returns every element
fn takeAll<T: Clone + Trace>(a: &Array<T>) -> Vec<T> {
    let mut out = Vec::new();
    for i in 0..a.len() { if let Some(x) = a.get(i) { out.push(x) } }
    a.set_length(0);
    out
}
/// `console.error(message, cause?)`
pub fn consoleError(message: &str, cause: Option<&Thrown>) {
    match cause { Some(c) => port::console::error(message, &[Value::new(c.clone())]), None => port::console::error(message, &[]) }
}
/// A throw out of a microtask has no caller: JS reports it as uncaught (Node exits). Same here.
fn reportUncaught(e: Thrown) -> ! { panic!("uncaught (in microtask): {e:?}") }

/// An element of the arrays that mix kinds by position (`adopted`: `[t, f._acted, ..]`; lanes.ts `readGuesses`:
/// `[l, question, ..]`)
#[derive(Clone)]
pub enum Mixed { Tx(Tx), Bool(bool), Num(u32) }

/// `errored: boolean | Computed<any>` (`laneStageHook`): no answer, or the node gone pending that propagated it
#[derive(Clone)]
pub enum LaneErrored { False, True, Node(N) }
impl LaneErrored {
    /// truthy
    pub fn is(&self) -> bool { !matches!(self, LaneErrored::False) }
}

// ---- hook function types (scheduler.ts declares them inline)
pub type LaneReadFn = Func<dyn Fn(Option<&N>, &N) -> R<Option<Value>>>;
pub type LaneStageFn = Func<dyn Fn(&N, &Tx, bool, &LaneErrored) -> bool>;
pub type LaneOutcomeFn = Func<dyn Fn(&N, &Value, bool) -> R<bool>>;
pub type LaneWriteFn = Func<dyn Fn(&N, Value) -> R<Value>>;
pub type ApplyGuessesFn = Func<dyn Fn(Option<&Tx>) -> R<()>>;
pub type LaneSeamsFn = Func<dyn Fn(Option<&Tx>) -> R<()>>;
pub type LaneCorrectionsFn = Func<dyn Fn() -> R<bool>>;
pub type EndLanesFn = Func<dyn Fn(&Tx) -> R<()>>;
pub type LanesBlockedFn = Func<dyn Fn(&Tx) -> bool>;
pub type LaneAdoptFn = Func<dyn Fn(&N, Option<u32>) -> bool>;
pub type R5Fn = Func<dyn Fn(Option<&N>, Option<&Tx>) -> bool>;
pub type LaneServedFn = Func<dyn Fn(&N, Option<&N>, bool) -> R<bool>>;
pub type CatchFn = Func<dyn Fn(&N, u32, Option<&Thrown>) -> R<bool>>;
/// `(node, held?: unknown) => unknown`: boundaries.ts answers `false`/`undefined` (0), `true` (1) or
/// `CAUGHT_REARMED` (2), so the answer is a `u32` (truthy: non-zero)
pub type FreshFn = Func<dyn Fn(&N, Option<&Value>) -> u32>;
/// `(node) => boolean | unknown`: `hiddenHook`, `heldRunHook`, `attachHook`, `GlobalQueue._slotFlight`, `_marked`
pub type NodePredicate = Func<dyn Fn(&N) -> bool>;
/// `(node) => void`
pub type NodeFn = Func<dyn Fn(&N)>;
/// `(a, b) => boolean | unknown`: `observeFlightHook`, `holdWorkHook`
pub type NodePairPredicate = Func<dyn Fn(&N, &N) -> bool>;
/// `(a, b) => void`: `stageMarkHook`
pub type NodePairFn = Func<dyn Fn(&N, &N)>;
/// `() => void` on the flush path (`boundarySeamHook`, `swapHook`, `storeCommitHook`, `revertHook`): may run
/// passes or user code, so it can throw
pub type SeamFn = Func<dyn Fn() -> R<()>>;
pub type StoreParkFn = Func<dyn Fn(&Tx) -> R<()>>;
pub type ReleaseMarksFn = Func<dyn Fn(&Array<N>)>;
pub type ReleaseAmbientMarksFn = Func<dyn Fn(Option<&Tx>)>;
pub type HoldStagingFn = Func<dyn Fn(&N, Option<&N>) -> bool>;
/// `(el, tail?: 1) => unknown`
pub type PassFn = Func<dyn Fn(&N, bool) -> bool>;
/// `(self: Computed) => void`: runs the external factory (user code)
pub type WireFn = Func<dyn Fn(&N) -> R<()>>;
/// `<T>(fn: () => T) => T`, the value erased to `Value`
pub type UntrackFn = Func<dyn Fn(&dyn Fn() -> R<Value>) -> R<Value>>;

// ---- GlobalQueue's static function types
pub type NodeTxFn = Func<dyn Fn(&N, &Tx)>;
pub type EchoesFn = Func<dyn Fn(&Value, &Value) -> R<bool>>;
pub type TruthFn = Func<dyn Fn(&N) -> R<Option<Value>>>;
pub type TxVoidFn = Func<dyn Fn(&Tx)>;
/// `(t: any, key: PropertyKey) => Signal`
pub type StoreNodeFn = Func<dyn Fn(&Value, &Value) -> R<N>>;
pub type ValuePredicate = Func<dyn Fn(&Value) -> bool>;
pub type VoidFn = Func<dyn Fn()>;
pub type LaneRebaseFn = Func<dyn Fn(&N, &Value, bool) -> R<bool>>;
pub type VerdictLaneFn = Func<dyn Fn(&Tx) -> Tx>;
pub type LaggingFn = Func<dyn Fn(&N) -> Option<N>>;

/// Dev-only `ANY_EVENT = {}`'s type: matches no event
#[derive(Clone, Copy, Debug)]
struct AnyEvent;
#[cfg(not(limonite))]
impl port::Trace for AnyEvent { fn is_type_tracked() -> bool { false } }

port::thread_local! {
    // Optional-module hooks: module bindings, not `GlobalQueue` statics, so a bundle that never imports the
    // installing module never assigns them. Each module installs its own set at evaluation (pay-for-use).
    //
    // Lanes (lanes.ts; installed when `createOptimistic` — or verdict.ts — is imported).
    pub static laneReadHook: Slot<Option<LaneReadFn>> = const { Slot::new(None) };
    pub static laneStageHook: Slot<Option<LaneStageFn>> = const { Slot::new(None) };
    pub static laneOutcomeHook: Slot<Option<LaneOutcomeFn>> = const { Slot::new(None) };
    pub static laneWriteHook: Slot<Option<LaneWriteFn>> = const { Slot::new(None) };
    pub static applyGuessesHook: Slot<Option<ApplyGuessesFn>> = const { Slot::new(None) };
    pub static laneSeamsHook: Slot<Option<LaneSeamsFn>> = const { Slot::new(None) };
    pub static laneCorrectionsHook: Slot<Option<LaneCorrectionsFn>> = const { Slot::new(None) };
    pub static endLanesHook: Slot<Option<EndLanesFn>> = const { Slot::new(None) };
    pub static lanesBlockedHook: Slot<Option<LanesBlockedFn>> = const { Slot::new(None) };
    /// R5 (verdict.ts): the landing's re-derive of the reader adopts the parked flight (`adoptParked`; true:
    /// adopted, nothing to queue).
    pub static laneAdoptHook: Slot<Option<LaneAdoptFn>> = const { Slot::new(None) };
    /// R5 at the seam (verdict.ts `r5`): an unanswered probe's reader, a hold's parked flight (`r` null), the
    /// seam's end (both null).
    pub static r5Hook: Slot<Option<R5Fn>> = const { Slot::new(None) };
    /// core.ts `frameRead` served lane work or a verdict reader a held node's committed value (`laneServed`).
    pub static laneServedHook: Slot<Option<LaneServedFn>> = const { Slot::new(None) };
    /// A guess was written (guesses.ts `optimisticWrite`): the arms only a guess reaches.
    pub static guessing: Cell<bool> = const { Cell::new(false) };
    // Boundaries (boundaries.ts): `catch`, `fresh`, `hidden`, `boundarySeam`, `heldRun`.
    pub static catchHook: Slot<Option<CatchFn>> = const { Slot::new(None) };
    pub static freshHook: Slot<Option<FreshFn>> = const { Slot::new(None) };
    pub static hiddenHook: Slot<Option<NodePredicate>> = const { Slot::new(None) };
    pub static boundarySeamHook: Slot<Option<SeamFn>> = const { Slot::new(None) };
    pub static heldRunHook: Slot<Option<NodePredicate>> = const { Slot::new(None) };
    /// `@solidjs/web`'s head registry: told when a boundary swaps between fallback and content (#4873).
    pub static swapHook: Slot<Option<SeamFn>> = const { Slot::new(None) };
    /// Store (store/store.ts): `park` — the flush parked into `t`; `commit` — fold the pending backings.
    pub static storeParkHook: Slot<Option<StoreParkFn>> = const { Slot::new(None) };
    pub static storeCommitHook: Slot<Option<SeamFn>> = const { Slot::new(None) };
    /// `affects()` marks (affects.ts): the releases at a landing and at the seam (ambient marks).
    pub static releaseMarksHook: Slot<Option<ReleaseMarksFn>> = const { Slot::new(None) };
    pub static releaseAmbientMarksHook: Slot<Option<ReleaseAmbientMarksFn>> = const { Slot::new(None) };
    /// Verdicts (verdict.ts).
    pub static observeFlightHook: Slot<Option<NodePairPredicate>> = const { Slot::new(None) };
    /// D-25's hold work (verdict.ts `holdWork`).
    pub static holdWorkHook: Slot<Option<NodePairPredicate>> = const { Slot::new(None) };
    /// D-41's staged-error mark (verdict.ts `stageMark`).
    pub static stageMarkHook: Slot<Option<NodePairFn>> = const { Slot::new(None) };
    /// #4417 (verdict.ts `keepReaders`); a landing's held re-derivation run (verdict.ts `attachWaits`).
    pub static keepReadersHook: Slot<Option<NodeFn>> = const { Slot::new(None) };
    pub static attachHook: Slot<Option<NodePredicate>> = const { Slot::new(None) };
    /// #4544 (verdict.ts). Null without the verdict engine.
    pub static holdStagingHook: Slot<Option<HoldStagingFn>> = const { Slot::new(None) };
    /// D-8 (verdict engine), at the flush: the readers a tick netting to its starting value woke are let go.
    pub static revertHook: Slot<Option<SeamFn>> = const { Slot::new(None) };
    /// Verdict engine, a pass's head and, with `tail`, its end.
    pub static passHook: Slot<Option<PassFn>> = const { Slot::new(None) };
    /// External-source bridge (wired by enableExternalSource(); undefined while no config is active).
    pub static wireExternalSourceHook: Slot<Option<WireFn>> = const { Slot::new(None) };
    pub static externalUntrackHook: Slot<Option<UntrackFn>> = const { Slot::new(None) };
}

port::thread_local! {
    // GlobalQueue's statics (`declare static`), installed by the modules that define them. (`_update`, `_dispose`,
    // `_runEffect`: called directly, see the module comment.)
    /// A slot node's truth is in flight (its family's derive — store/store.ts).
    pub static GlobalQueue__slotFlight: Slot<Option<NodePredicate>> = const { Slot::new(None) };
    /// A store guess written by a derive re-asking in another hold's lane: the two holds merge (D-33).
    pub static GlobalQueue__slotMerge: Slot<Option<NodeFn>> = const { Slot::new(None) };
    /// A lane dirtied a store's guess carrier (optimistic.ts).
    pub static GlobalQueue__slotDirty: Slot<Option<NodeTxFn>> = const { Slot::new(None) };
    /// A lane re-derives a store's guess carrier's readers at `t`'s landing.
    pub static GlobalQueue__slotRerun: Slot<Option<NodeTxFn>> = const { Slot::new(None) };
    /// The store's row judgment for a guessed slot (optimistic.ts).
    pub static GlobalQueue__echoes: Slot<Option<EchoesFn>> = const { Slot::new(None) };
    /// Truth readers (lanes.ts `truthRead`/`truthConfirmed`), installed by the first `until`/`refresh`.
    pub static GlobalQueue__truth: Slot<Option<TruthFn>> = const { Slot::new(None) };
    pub static GlobalQueue__confirmed: Slot<Option<TxVoidFn>> = const { Slot::new(None) };
    /// `affects()` on a store (store/affects.ts).
    pub static GlobalQueue__storeNode: Slot<Option<StoreNodeFn>> = const { Slot::new(None) };
    pub static GlobalQueue__storeWrappable: Slot<Option<ValuePredicate>> = const { Slot::new(None) };
    pub static GlobalQueue__mark: Slot<Option<NodeFn>> = const { Slot::new(None) };
    pub static GlobalQueue__witnessMark: Slot<Option<VoidFn>> = const { Slot::new(None) };
    /// A truth landing on a guess (lanes.ts `laneWrite`), `older` when it answers an older question.
    pub static GlobalQueue__laneRebase: Slot<Option<LaneRebaseFn>> = const { Slot::new(None) };
    // Lanes (lanes.ts).
    pub static GlobalQueue__verdictLane: Slot<Option<VerdictLaneFn>> = const { Slot::new(None) };
    // OBSERVE: `GlobalQueue._laneGuesses` (attribution.ts: the guesses of `t`'s lanes).
    /// `createDeferred` (deferred.ts): a deferred node with a flight up that `c` derives from, if any.
    pub static GlobalQueue__lagging: Slot<Option<LaggingFn>> = const { Slot::new(None) };
    // `affects()` marks (affects.ts): the probe's coverage test.
    pub static GlobalQueue__marked: Slot<Option<NodePredicate>> = const { Slot::new(None) };
}

port::thread_local! {
    /// Live transactions — opened, unmerged, not landed. Scanned at every seam while non-empty.
    pub static transactions: Array<Tx> = Array::new();
    // OBSERVE: `holding` (this flush parked its transaction: `holdStart` fired).
    /// The lane the running pass is work of; set at `recompute`'s head, saved and restored around the pass.
    pub static passLane: Slot<Option<Tx>> = const { Slot::new(None) };
    /// The transaction this flush parks into: set by the first join, merged with every further one.
    pub static flushTransaction: Slot<Option<Tx>> = const { Slot::new(None) };
    /// The transaction the passes running OUTSIDE a flush this tick derive from (A29, #3540).
    pub static passTx: Slot<Option<Tx>> = const { Slot::new(None) };
    /// #4777: the merges made since a pass adopted the flush's hold, as [t, f._acted before].
    pub static adopted: Array<Mixed> = Array::new();
    /// The transaction being judged — the outermost `blocked` of a nest (set around the lanes' hook).
    static judge: Slot<Option<Tx>> = const { Slot::new(None) };
    /// Unchanged passes this flush whose stale dependency tail awaits the flush's verdict (A30, #3469).
    static heldTrims: Array<N> = Array::new();
    /// Zombies popped from the dirty heap this flush (`deferZombie`); the seam decides their fate (#3546).
    static deferredZombies: Array<N> = Array::new();

    static DIRTY: Obj<Heap> = Obj::new(Heap { _heap: { let a = Array::new(); a.set_length(2000); a }, _marked: Cell::new(false), _min: Cell::new(0), _max: Cell::new(0) });
}

port::thread_local! {
    pub static clock: Cell<u32> = const { Cell::new(0) };
    static scheduled: Cell<bool> = const { Cell::new(false) };
    static halted: Cell<bool> = const { Cell::new(false) };
    static haltNotified: Cell<bool> = const { Cell::new(false) };
    /// Dev: where the halt happened, repeated on the "Update ignored" notice (#4178).
    static haltedAt: Slot<String> = const { Slot::new(String::new()) };
    /// Dev: the computation the halt in progress is located at (haltReactivityAt).
    static haltSubject: Slot<Option<N>> = const { Slot::new(None) };
    static syncDepth: Cell<u32> = const { Cell::new(0) };
    static inTrackedQueueCallback: Cell<bool> = const { Cell::new(false) };

    static _enforceLoadingBoundary: Cell<bool> = const { Cell::new(false) };
    pub static _hitUnhandledAsync: Cell<bool> = const { Cell::new(false) };
    /// Once per enforcement window: the ASYNC_OUTSIDE_LOADING_BOUNDARY finding is a fact about the mount.
    static _reportedUnhandledAsync: Cell<bool> = const { Cell::new(false) };

    /// @internal Action bodies on the stack (action.ts): `flush()` is refused inside one (#4913).
    pub static actionDepth: Cell<u32> = const { Cell::new(0) };

    /// Provenance (A18, #3331): the question being asked — an action's sequence, 0 otherwise.
    pub static question: Cell<u32> = const { Cell::new(0) };
    static questions: Cell<u32> = const { Cell::new(0) };

    pub static inEffectCallback: Cell<bool> = const { Cell::new(false) };
    static ANY_EVENT_: Value = Value::new(AnyEvent);
    /// Dev-only: the DOM event current when the effect phase was entered (#4235). `None` is `null`.
    pub static effectCallbackEvent: Slot<Option<Value>> = Slot::new(Some(ANY_EVENT()));
    /// Dev-only: the context a callback scope runs in — null for an effect callback, the creating pass's for a ref
    /// callback (#4761).
    pub static effectCallbackOwner: Slot<Option<N>> = const { Slot::new(None) };
    /// `ROOT_ERROR_HOOK`: a root owner's client error hook (`render`'s `onError`), the symbol property as a map.
    pub static ROOT_ERROR_HOOK: WeakMap<N, ClientErrorHook> = WeakMap::new();

    static GLOBAL: Obj<GlobalQueue> = Obj::new(GlobalQueue { _queues: Slot::new(newQueues()), _running: Cell::new(false) });

    /// Nodes staged this flush (`_pendingValue` set), committed at its end.
    pub static pendingNodes: Array<N> = Array::new();
    /// Held slots rewritten since the last flush, with the verdict engine (D-8: `revertHook`).
    pub static heldRewrites: Array<N> = Array::new();
    /// Passes that read a staging of this flush as the screen: re-derived next round if the frame parks.
    pub static stagedReaders: Array<N> = Array::new();
    /// Dev-only attribution for the flush loop guard (#3140).
    static lastStagedNodeName: Slot<Option<String>> = const { Slot::new(None) };
    /// §12d: bumped by every recompute and every new subscriber edge.
    pub static notifyEpoch: Cell<u32> = const { Cell::new(0) };
    /// Dev-only: the DOM event current when the running effect queue started, or `ANY_EVENT` outside one (#4235).
    pub static queueEvent: Slot<Option<Value>> = Slot::new(Some(ANY_EVENT()));
}

/// `MAINLINE_QUESTION`
pub const MAINLINE_QUESTION: u32 = 0x7fffffff;
/// Dev-only `ANY_EVENT`: matches no event, so a window or phase holding it applies whatever event is current. One
/// object, compared by identity (`Value::same`).
pub fn ANY_EVENT() -> Value { ANY_EVENT_.with(|v| v.clone()) }
const HALTED: &str = "[REACTIVITY_HALTED]";

/// `dirtyQueue`
pub fn dirtyQueue() -> Obj<Heap> { DIRTY.with(|d| d.clone()) }
/// `globalQueue`
pub fn globalQueue() -> Obj<GlobalQueue> { GLOBAL.with(|g| g.clone()) }

pub fn armGuessing() { guessing.set(true) }
/// Lanes install their hooks; `blocked` is wrapped so the outermost judged transaction is `judge`.
pub fn installLaneHooks(read: LaneReadFn, stage: LaneStageFn, write: LaneWriteFn, seams: LaneSeamsFn, end: EndLanesFn,
    blocked: LanesBlockedFn, served: LaneServedFn) {
    laneReadHook.set(Some(read));
    laneStageHook.set(Some(stage));
    laneWriteHook.set(Some(write));
    laneSeamsHook.set(Some(seams));
    endLanesHook.set(Some(end));
    // The transaction being judged (`judge`): a lane consulted on its behalf judges for it. Only this hook nests
    // one `blocked` in another, so the bookkeeping lives here.
    let wrapped: LanesBlockedFn = Func::from_rc(Rc::new(move |t: &Tx| {
        let prev = judge.get();
        if judge.get().is_none() { judge.set(Some(t.clone())) }
        let r = blocked(t);
        judge.set(prev);
        r
    }));
    lanesBlockedHook.set(Some(wrapped));
    laneServedHook.set(Some(served));
}
/// The guess layer (guesses.ts): a written guess's own pass judged, the seam's guesses, the body-end corrections.
pub fn installGuessHooks(outcome: LaneOutcomeFn, applyGuesses: ApplyGuessesFn, corrections: LaneCorrectionsFn) {
    laneOutcomeHook.set(Some(outcome));
    applyGuessesHook.set(Some(applyGuesses));
    laneCorrectionsHook.set(Some(corrections));
}
/// Boundaries (boundaries.ts): the display consumers between an observer and the root.
pub fn installBoundaryHooks(caught: CatchFn, fresh: FreshFn, hidden: NodePredicate, seam: SeamFn, heldRun: NodePredicate) {
    catchHook.set(Some(caught));
    freshHook.set(Some(fresh));
    hiddenHook.set(Some(hidden));
    boundarySeamHook.set(Some(seam));
    heldRunHook.set(Some(heldRun));
}
pub fn setSwapHook(f: SeamFn) { swapHook.set(Some(f)) }
/// Behind a fallback: not on screen (F-3, #4873).
pub fn isHidden(node: &N) -> bool { hiddenHook.get().is_some_and(|h| h(node)) }
pub fn installStoreHooks(park: StoreParkFn, commit: SeamFn) {
    storeParkHook.set(Some(park));
    storeCommitHook.set(Some(commit));
}
pub fn installMarkHooks(release: ReleaseMarksFn, releaseAmbient: ReleaseAmbientMarksFn) {
    releaseMarksHook.set(Some(release));
    releaseAmbientMarksHook.set(Some(releaseAmbient));
}
pub fn installVerdictHooks(observeFlight: NodePairPredicate, holdWork: NodePairPredicate, stageMark: NodePairFn,
    keepReaders: NodeFn, attach: NodePredicate, holdStaging: HoldStagingFn, adopt: LaneAdoptFn, r5: R5Fn,
    revert: SeamFn, pass: PassFn) {
    revertHook.set(Some(revert));
    passHook.set(Some(pass));
    observeFlightHook.set(Some(observeFlight));
    holdWorkHook.set(Some(holdWork));
    stageMarkHook.set(Some(stageMark));
    keepReadersHook.set(Some(keepReaders));
    attachHook.set(Some(attach));
    holdStagingHook.set(Some(holdStaging));
    laneAdoptHook.set(Some(adopt));
    r5Hook.set(Some(r5));
}
pub fn setExternalHooks(wire: Option<WireFn>, untrack: Option<UntrackFn>) {
    wireExternalSourceHook.set(wire);
    externalUntrackHook.set(untrack);
}

// L2: at the end of a flush's pure phase the flush either COMMITS its staged nodes or PARKS them (a pass joined a
// transaction). Transactions are independent (A15); one that touches two merges them; each lands at the first
// seam where no frame derives from a flight it holds (`blocked`).

/// `Transaction`: a hold (held staged nodes, stashed effect queues, stale readers) or a lane (a sub-frame of one).
/// Optional fields (`?:`) are `Option`s (`None`: unset).
pub struct Transaction {
    /// Held staged nodes: committed at the landing. For a lane: its guesses and its work, revealed at the seam.
    pub _nodes: Array<N>,
    /// Stashed effect queues (render, user): run ahead of the landing flush's.
    pub _queues: Slot<QueuePair>,
    /// Render effects that read a held node as committed (A15's stale readers): re-derived after the landing.
    pub _reruns: Array<N>,
    /// Merged into another (overlap): resolve through it (`txOf`).
    pub _into: Slot<Option<Tx>>,
    /// Lane: the transition it is a sub-frame of.
    pub _parent: Slot<Option<Tx>>,
    /// A lane. Cleared when a blocked lane outlives its parent and continues as a transaction.
    pub _lane: Cell<bool>,
    /// A lane: the clock of the seam a guess re-asked in it (#4775).
    pub _reguessed: Cell<Option<u32>>,
    /// The lane the readers of this transaction's verdicts (`isPending`, `latest`) break out into.
    pub _verdict: Slot<Option<Tx>>,
    /// Actions (action.ts) still running in it: held open until every one has returned. Summed on merge.
    pub _open: Cell<i32>,
    /// An action ran in it (action.ts) (A18 body-end corollary, #3427).
    pub _acted: Cell<bool>,
    /// Lane: the lanes a frame derives from together with this one (#3335): one reveal unit; a shared array (an
    /// `Obj` for its identity: `a._links === b._links`).
    pub _links: Slot<Option<Obj<Array<Tx>>>>,
    /// Lane: it has revealed — its values are the screen.
    pub _shown: Cell<bool>,
    /// Lane: the last seam found it blocked (#3460).
    pub _held: Cell<bool>,
    /// Lane: a current truth folded beneath one of its keyed guesses (D-34): the store's reader of it; returns
    /// NOT_PENDING (`None`) when it has nothing to serve (store/optimistic.ts `foldedRead`).
    pub folded: Slot<Option<LaneReadFn>>,
    /// Opened by a `latest()` read of an unheld flight (verdict.ts `pendingVerdict`; F-6, D-23).
    pub latest: Cell<bool>,
    /// Lane: the transaction whose question's answer a keyed guess of it was re-based over (#4525, #4536).
    pub over: Slot<Option<Tx>>,
    /// `affects()` marks declared in it (affects.ts): released at the landing.
    pub _marks: Slot<Option<Array<N>>>,
    /// On a lane: the flights of it a frame's own passes asked (F-2, S-57).
    pub waits: Slot<Option<Array<N>>>,
    /// How many of `_nodes` lanes.ts `collectMounts` has looked at (S-58).
    pub scanned: Cell<Option<usize>>,
    /// #4806: a verdict lane whose pass opened content over the hold's staging.
    pub _opened: Cell<Option<u32>>,
}

/// A transaction (listed here) or a lane (lanes.ts lists its own).
pub fn newTransaction(lane: bool, parent: Option<Tx>) -> Tx {
    let t = Obj::new(Transaction {
        _nodes: Array::new(),
        _queues: Slot::new(newQueues()),
        _reruns: Array::new(),
        _into: Slot::new(None),
        _parent: Slot::new(parent),
        _lane: Cell::new(lane),
        _reguessed: Cell::new(None),
        _verdict: Slot::new(None),
        _open: Cell::new(0),
        _acted: Cell::new(false),
        _links: Slot::new(None),
        _shown: Cell::new(false),
        _held: Cell::new(false),
        folded: Slot::new(None),
        latest: Cell::new(false),
        over: Slot::new(None),
        _marks: Slot::new(None),
        waits: Slot::new(None),
        scanned: Cell::new(None),
        _opened: Cell::new(None),
    });
    if !lane { arr(&transactions).push(t.clone()) }
    t
}

pub fn setPassLane(l: Option<Tx>) { passLane.set(l) }
/// A pass outside a flush joins the tick's transaction (`passTx`); inside one, or with `own`, the flush's.
pub fn joinPassTx(t: &Tx, own: bool) {
    if (globalQueue()._running.get() && !own) || flushTransaction.get().is_some() { return joinFuture(Some(t)) }
    match passTx.get() {
        None => passTx.set(Some(resolveTx(t))),
        Some(p) => merge(&resolveTx(t), &p),
    }
    schedule();
}
/// The transaction holding a node (CONFIG_HELD set), resolved through merges; the path is compressed.
pub fn txOf(n: &N) -> Tx {
    let x = n._x.get().unwrap();
    let t = resolveTx(&x._transaction.get().unwrap());
    x._transaction.set(Some(t.clone()));
    t
}
/// `t` resolved through merges while it is still parked or open; null once it has landed.
pub fn liveTx(t: &Tx) -> Option<Tx> {
    let t = resolveTx(t);
    if arr(&transactions).includes(&t) { Some(t) } else { None }
}
pub fn resolveTx(t: &Tx) -> Tx {
    let mut t = t.clone();
    while let Some(i) = t._into.get() { t = i }
    t
}
/// #4777: the flush gives back the hold a pass's plain read adopted, and every hold merged into it since.
pub fn dropFlushTx() {
    let a = arr(&adopted);
    let mut i = a.len() as isize - 2;
    while i >= 0 {
        let Some(Mixed::Tx(t)) = a.get(i as usize) else { unreachable!("adopted: [t, acted, ..]") };
        let f = t._into.get().unwrap();
        t._into.set(None);
        f._open.set(f._open.get() - t._open.get());
        f._acted.set(matches!(a.get(i as usize + 1), Some(Mixed::Bool(true))));
        unappend(Some(&f._nodes), Some(&t._nodes), |a, b| a == b);
        unappend(Some(&queueAt(&f._queues.get(), 0)), Some(&queueAt(&t._queues.get(), 0)), |a, b| a.same(b));
        unappend(Some(&queueAt(&f._queues.get(), 1)), Some(&queueAt(&t._queues.get(), 1)), |a, b| a.same(b));
        unappend(Some(&f._reruns), Some(&t._reruns), |a, b| a == b);
        unappend(f._marks.get().as_ref(), t._marks.get().as_ref(), |a, b| a == b);
        arr(&transactions).push(t);
        i -= 2;
    }
    a.set_length(0);
    flushTransaction.set(None);
}
/// Removes `own`'s entries from `into`, last first (`into.splice(into.lastIndexOf(x) >>> 0, 1)`: a missing one,
/// index 2^32 - 1, removes nothing). `same` is `===`.
fn unappend<T: Clone + Trace>(into: Option<&Array<T>>, own: Option<&Array<T>>, same: fn(&T, &T) -> bool) {
    let Some(own) = own else { return };
    let into = into.unwrap();
    let mut j = own.len();
    while j > 0 {
        j -= 1;
        let Some(x) = own.get(j) else { continue };
        if let Some(k) = (0..into.len()).rev().find(|&i| into.get(i).is_some_and(|y| same(&y, &x))) {
            into.splice(k, 1, std::iter::empty());
        }
    }
}
/// `a.splice(a.indexOf(x), 1)`: a missing `x` (-1) removes the last element, as JS does
fn spliceIndexOf<T: Clone + Trace + PartialEq>(a: &Array<T>, x: &T) {
    match a.index_of(x) {
        Some(k) => { a.splice(k, 1, std::iter::empty()); }
        None => if a.len() != 0 { a.splice(a.len() - 1, 1, std::iter::empty()); },
    }
}
/// The flush joins transaction `t` — or needs one of its own (`None`: a pass went pending with nothing held).
pub fn joinFuture(t: Option<&Tx>) {
    // A lane is never the flush's transaction (D-37, #4440).
    if laneStageHook.get().is_some() && t.is_some_and(|t| t._lane.get()) { return }
    // A landed transaction holds nothing (#4089, #5159). `liveTx` resolves the merges.
    let l = t.and_then(liveTx);
    let f = flushTransaction.get();
    match f {
        None => if t.is_none() || l.is_some() { flushTransaction.set(Some(l.unwrap_or_else(|| newTransaction(false, None)))) },
        Some(f) => if let Some(l) = &l { merge(l, &f) },
    }
    if !globalQueue()._running.get() { schedule() }
}
/// `t` merges into `f`: the work that touched both entangles them (A15). A lane never merges.
pub fn merge(t: &Tx, f: &Tx) {
    // Both ends resolved: a stale pointer would close a cycle `resolveTx` never leaves.
    let t = resolveTx(t);
    let f = resolveTx(f);
    if t == f || t._lane.get() || f._lane.get() { return }
    // OBSERVE: attrHooks.transitionMerged(f, t)
    if observeFlightHook.get().is_some() && adopter.get().is_some() {
        let a = arr(&adopted);
        a.push(Mixed::Tx(t.clone()));
        a.push(Mixed::Bool(f._acted.get()));
    }
    t._into.set(Some(f.clone()));
    f._open.set(f._open.get() + t._open.get());
    f._acted.set(f._acted.get() || t._acted.get());
    append(&f._nodes, &t._nodes);
    append(&queueAt(&f._queues.get(), 0), &queueAt(&t._queues.get(), 0));
    append(&queueAt(&f._queues.get(), 1), &queueAt(&t._queues.get(), 1));
    append(&f._reruns, &t._reruns);
    if let Some(tm) = t._marks.get() {
        let fm = match f._marks.get() { Some(m) => m, None => { let m = Array::new(); f._marks.set(Some(m.clone())); m } };
        append(&fm, &tm);
    }
    spliceIndexOf(&arr(&transactions), &t);
}
/// A15: a transaction is blocked while a node it holds, in flight, has a frame reader (or an action is open).
pub fn blocked(t: &Tx) -> bool {
    // An action still running in it holds it open (action.ts). Its lanes: a lane under `t` blocks it while blocked.
    t._open.get() != 0 || blockedBy(&t._nodes, t, None) || lanesBlockedHook.get().is_some_and(|h| h(t))
}
/// Observe tier: the flights `t` waits on.
pub fn blockersOf(t: &Tx) -> Array<N> {
    let out = Array::new();
    let mut i = 0;
    while i < t._nodes.len() {
        let n = t._nodes.get(i).unwrap();
        i += 1;
        if n._type.get() == 0
            && n._statusFlags.get() & STATUS_PENDING != 0
            && n._flags.get() & REACTIVE_DISPOSED == 0
            && (xTx(&n).is_none() || txOf(&n) == *t)
            && blockedBy(&{ let a = Array::new(); a.push(n.clone()); a }, t, None)
        {
            out.push(n);
        }
    }
    out
}
/// `t`'s own flights only — not its lanes'.
pub fn ownFlights(t: &Tx) -> bool { blockedBy(&t._nodes, t, Some(&ownSource)) }
/// A source the pending node waits on that is `t`'s (held by it, or by no one).
fn ownSource(n: &N, t: &Tx) -> bool {
    let Some(sources) = n._x.get().and_then(|x| x._pendingSources.get()) else { return true };
    let mut found = false;
    sources.for_each(|s| {
        if found { return }
        match xTx(&s) { None => found = true, Some(u) => if resolveTx(&u) == *t { found = true } }
    });
    found
}
/// `own`: the pending node's filter (`ownFlights` passes `ownSource`).
fn blockedBy(nodes: &Array<N>, owner: &Tx, own: Option<&dyn Fn(&N, &Tx) -> bool>) -> bool {
    let observe = observeFlightHook.get().is_some();
    let mut i = 0;
    while i < nodes.len() {
        let n = nodes.get(i).unwrap();
        i += 1;
        if n._statusFlags.get() & STATUS_PENDING == 0
            || n._flags.get() & REACTIVE_DISPOSED != 0
            || n._config.get() & CONFIG_GUESS != 0
            || (xTx(&n).is_some() && txOf(&n) != *owner)
            || own.is_some_and(|o| !o(&n, owner))
            // A guess lane's member waiting on re-asks only keeps what it shows (D-34 ¶3, #4834).
            || (guessing.get() && owner._lane.get() && n._x.get().unwrap()._pendingSources.with(|s| s.is_some()) && reasks(&n, None))
        {
            continue;
        }
        let judged = judge.get().unwrap_or_else(|| owner.clone());
        // The frame's own pending observer.
        if n._type.get() == EFFECT_RENDER {
            // #4544 (F-6): a frame pending on a settled verdict reader's display-ahead ask does not hold it.
            if !(observe && n._config.get() & CONFIG_AHEAD != 0 && !owner._lane.get()) && onScreen(&n, &judged) { return true }
            continue;
        }
        let mut s = n._subs.get();
        while let Some(l) = s {
            let r = &l._sub;
            // A frame reader: a render effect, a stale reader of the flight (REACTIVE_FRAME_READ), or a boundary
            // showing content that forwards the pending (CONFIG_REDERIVE, A33). Reads of its last pass only.
            if ((r._type.get() == EFFECT_RENDER
                && r._statusFlags.get() & STATUS_PENDING != 0
                && !(observe && r._config.get() & CONFIG_AHEAD != 0 && !owner._lane.get()))
                || r._flags.get() & REACTIVE_FRAME_READ != 0
                || (r._config.get() & CONFIG_REDERIVE != 0 && r._statusFlags.get() == STATUS_PENDING))
                && (l._gen.get() == r._depGen.get() || r._x.get().is_some_and(|x| x._error.with(|e| e.is_some())))
                && r._flags.get() & REACTIVE_DISPOSED == 0
                && onScreen(r, &judged)
            {
                return true;
            }
            s = l._nextSub.get();
        }
    }
    false
}
/// A frame reader whose say counts for `t`'s hold: not a zombie `t` stages the removal of, not behind a fallback.
fn onScreen(r: &N, t: &Tx) -> bool {
    !hiddenHook.get().is_some_and(|h| h(r)) && !(r._flags.get() & REACTIVE_ZOMBIE != 0 && removalStagedBy(r, t))
}
/// A15 (#3463): a zombie reader's say is moot for the transaction staging its removal (the nearest non-zombie
/// ancestor's).
fn removalStagedBy(o: &N, t: &Tx) -> bool {
    let mut o = Some(o.clone());
    while o.as_ref().is_some_and(|x| x._flags.get() & REACTIVE_ZOMBIE != 0) { o = o.unwrap()._parent.get() }
    o.is_some_and(|o| o._config.get() & CONFIG_HELD != 0 && xTx(&o).is_some() && txOf(&o) == resolveTx(t))
}
pub fn heldTrim(el: &N) { arr(&heldTrims).push(el.clone()) }
pub fn deferZombie(el: &N) {
    deleteFromHeap(el, &dirtyQueue());
    el._flags.set(el._flags.get() & !(REACTIVE_DIRTY | REACTIVE_CHECK));
    arr(&deferredZombies).push(el.clone());
}
/// Put a staged node in a transaction: flagged, stamped, on its landing list.
pub fn holdNode(n: &N, t: &Tx) {
    n._config.set(n._config.get() | CONFIG_HELD);
    list(n, t);
}
/// Put a node on a transaction's list, once.
pub fn list(n: &N, t: &Tx) {
    let x = ext(n);
    if x._transaction.get().as_ref() == Some(t) { return }
    x._transaction.set(Some(t.clone()));
    t._nodes.push(n.clone());
    // OBSERVE: attrHooks.staged(n)
}
/// Hold the (uncommitted) frame under a held pass: every computed in the live child chain, recursively. A lane's
/// node in the frame is the lane's (A15, #3698).
fn holdFrame(owner: &N, t: &Tx) {
    let mut c = owner._firstChild.get();
    while let Some(ch) = c {
        if !xTx(&ch).is_some_and(|l| l._lane.get()) {
            if ch.is_computed() {
                if ch._config.get() & CONFIG_HELD == 0 { holdNode(&ch, t) }
                ch._config.set(ch._config.get() | CONFIG_HELD_FRAME);
            }
            holdFrame(&ch, t);
        }
        c = ch._nextSibling.get();
    }
}
/// The nodes under `owner` a transaction other than `t` holds (boundaries.ts).
pub fn heldUnder(owner: &N, t: Option<&Tx>, f: &dyn Fn(&N)) {
    let mut c = owner._firstChild.get();
    while let Some(ch) = c {
        if ch._config.get() & (CONFIG_HELD | CONFIG_OVERRIDE) == CONFIG_HELD && Some(&txOf(&ch)) != t { f(&ch) }
        heldUnder(&ch, t, f);
        c = ch._nextSibling.get();
    }
}
/// `n` leaves the hold it was staged in: its next pass publishes mainline.
pub fn unhold(n: &N) {
    n._x.get().unwrap()._transaction.set(None);
    n._config.set(n._config.get() & !CONFIG_HELD);
}

/// Consume the unhandled-async hit. Returns whether this is the first report of the current enforcement window.
pub fn resetUnhandledAsync() -> bool {
    _hitUnhandledAsync.set(false);
    if _reportedUnhandledAsync.get() { return false }
    _reportedUnhandledAsync.set(true);
    true
}
/// Toggles the dev-mode "must be inside a `<Loading>` boundary" enforcement window. @internal
pub fn enforceLoadingBoundary(enabled: bool) {
    _enforceLoadingBoundary.set(enabled);
    if enabled { _reportedUnhandledAsync.set(false) }
}
pub fn setTrackedQueueCallback(value: bool) { if cfg!(feature = "dev") { inTrackedQueueCallback.set(value) } }
pub fn enterAction() { actionDepth.set(actionDepth.get() + 1) }
pub fn exitAction() { actionDepth.set(actionDepth.get() - 1) }
pub fn setQuestion(q: u32) { question.set(q) }
pub fn nextQuestion() -> u32 { questions.set(questions.get() + 1); questions.get() }
/// Dev: enter/leave an effect callback scope (`event` defaults to `ANY_EVENT()`, `owner` to null; `None` event is
/// `null`).
pub fn setEffectCallback(value: bool, event: Option<Value>, owner: Option<N>) {
    if cfg!(feature = "dev") {
        inEffectCallback.set(value);
        effectCallbackEvent.set(event);
        effectCallbackOwner.set(owner);
    }
}

pub fn schedule() {
    if halted.get() {
        notifyHalted();
        return;
    }
    if scheduled.get() { return }
    scheduled.set(true);
    if syncDepth.get() == 0 && !globalQueue()._running.get() {
        port::queue_microtask(|| if let Err(e) = flush() { reportUncaught(e) });
    }
}

/// Permanently halts the reactive system: a user error escaped every boundary. `cause`: `undefined` is `None`.
pub fn haltReactivity(cause: Option<Thrown>) {
    if halted.get() { return }
    halted.set(true);
    // A cleanup error collected before the halt is dropped (owner.ts).
    let _ = rethrowCleanupError(true);
    let mut message = String::from(HALTED);
    if cfg!(feature = "dev") {
        message += " An uncaught error halted the reactive system. No further updates will be processed. Handle errors with <Errored> or treat this as a crash.";
        // Located at the computation the error escaped from when the call site named it (#4178).
        let at = super::dev::emitDiagnosticLines("REACTIVITY_HALTED", "error", "error", &message, haltSubject.get().as_ref());
        haltedAt.set(at.clone());
        message += &at;
    }
    // Surface the cause here too (#2884, #3338). (No `reportError` channel natively: the console gets it.)
    consoleError(&message, cause.as_ref());
}
/// Dev: `haltReactivity`, located at `subject` — the computation the uncaught error escaped from.
pub fn haltReactivityAt(cause: Option<Thrown>, subject: Option<N>) {
    haltSubject.set(subject);
    haltReactivity(cause);
    haltSubject.set(None);
}
/// Logs on the first write after a halt so a frozen interaction is traceable.
fn notifyHalted() {
    if haltNotified.get() { return }
    haltNotified.set(true);
    if cfg!(feature = "dev") {
        consoleError(&format!("[REACTIVITY_HALTED] Update ignored: the reactive system was halted by an earlier uncaught error.{}", haltedAt.get()), None);
    } else {
        consoleError(HALTED, None);
    }
}
/// @internal Test/dev-reload hook. Revives scheduling after a halt.
pub fn resetErrorHalt() {
    halted.set(false);
    haltNotified.set(false);
    if cfg!(feature = "dev") { haltedAt.set(String::new()) }
    // A throw out of the pure phase skips the `scheduled` recompute; re-arm it.
    if scheduled.get() {
        scheduled.set(false);
        schedule();
    }
}

/// `IQueue`: the (public) queue type. One queue remains (CARVE 4): `globalQueue`.
pub trait IQueue {
    fn enqueue(&self, r#type: u32, f: QueueCallback);
    fn run(&self, r#type: u32) -> R<()>;
    fn notify(&self, node: &N, mask: u32, flags: u32, error: Option<Thrown>) -> R<bool>;
}

/// `GlobalQueue`: its statics are the `GlobalQueue__*` thread-locals above.
pub struct GlobalQueue {
    pub _queues: Slot<QueuePair>,
    pub _running: Cell<bool>,
}

impl GlobalQueue {
    /// One round: sweep, pure phase (`runHeap`), the seam (`settle`), the effect phase.
    pub fn flush(&self) -> R<()> {
        if self._running.get() { return Ok(()) }
        self._running.set(true);
        // A28: companions of nodes written since the last flush mirror the flushed world.
        resyncUnflushedCompanions();
        passLane.set(None);
        passTx.set(None);
        let r = (|| -> R<()> {
            // Sweep before the heap: a dormant memo dirtied in the same tick is reclaimed instead of recomputed.
            sweepDormant();
            if let Some(h) = revertHook.get() { h()? }
            runHeap(&dirtyQueue(), &super::core::GlobalQueue_update)?;
            self.settle()?;
            clock.set(clock.get() + 1);
            // A write the commit sweep staged with no subscriber to dirty is work too — the next round commits it.
            let dq = dirtyQueue();
            scheduled.set(dq._max.get() >= dq._min.get() || arr(&pendingNodes).len() != 0);
            self.run(EFFECT_RENDER)?;
            self.run(EFFECT_USER)?;
            // OBSERVE: `holding` → attrHooks.holdEnd()
            // TEST: devCheckQuiescent (no staged value survives a full drain unqueued or unheld)
            if cfg!(feature = "dev") { super::dev::onUpdate()? }
            Ok(())
        })();
        self._running.set(false);
        passTx.set(None);
        r
    }
    /// L2 — the seam: commit this flush's staged nodes or park them; then land every transaction no frame waits on.
    pub fn settle(&self) -> R<()> {
        // Lanes: an ended action body judges its guesses; a correction's re-derivations run one more pure round.
        if let Some(h) = laneCorrectionsHook.get() { if h()? { runHeap(&dirtyQueue(), &super::core::GlobalQueue_update)? } }
        let joined = flushTransaction.get();
        flushTransaction.set(None);
        // The guesses written since the last seam open their lane under the frame's transaction, or are dropped.
        if let Some(h) = applyGuessesHook.get() { h(joined.as_ref())? }
        // A lane's own flush parks nothing. (Resolved: a guess over another transaction's guess merged them.)
        let t = match &joined { Some(j) if !j._lane.get() => Some(resolveTx(j)), _ => None };
        if let Some(t) = &t {
            // `t._nodes` grows under the walk (holdFrame pushes); the bound is this flush's list.
            let pn = arr(&pendingNodes);
            let count = pn.len();
            for i in 0..count {
                let n = pn.get(i).unwrap();
                // Already held: the pass that re-staged it joined `t`. Lane work is the lane's.
                if n._config.get() & (CONFIG_HELD | CONFIG_OVERRIDE) == 0 && !xTx(&n).is_some_and(|l| l._lane.get()) {
                    // A loading source that is not an observer is nobody's frame: not held (A16, A19, #2937).
                    if n._pendingValue.with(|p| p.is_none())
                        && n._statusFlags.get() & STATUS_UNINITIALIZED != 0
                        && n._type.get() != EFFECT_RENDER
                    {
                        continue;
                    }
                    // A34 (2): a tick whose writes net to the committed value made no proposal. A recovery to the
                    // last good value is a change of answer (D-41). The comparator last (#4111).
                    if let Some(pv) = n._pendingValue.get() {
                        let x = n._x.get();
                        if n._statusFlags.get() & (STATUS_PENDING | STATUS_UNINITIALIZED) == 0
                            && !x.as_ref().is_some_and(|x| x._pendingFirstChild.with(|c| c.is_some()))
                            && !x.as_ref().is_some_and(|x| x._pendingDisposal.with(|d| !matches!(d, Disposal::None)))
                            && !x.as_ref().is_some_and(|x| x._shownError.with(|e| e.is_some()))
                            && isSame(&n, &n._value.get(), &pv)?
                        {
                            n._pendingValue.set(None);
                            n._config.set(n._config.get() & !CONFIG_STAGED);
                            continue;
                        }
                    }
                    holdNode(&n, t);
                }
                // A held pass's frame is held with it (ruling A, O2).
                if n._config.get() & CONFIG_STAGED != 0 { holdFrame(&n, t) }
            }
            pn.set_length(0);
            if let Some(h) = storeParkHook.get() { h(t)? }
            // (This flush's runs are stashed with `t` below — after the landings.) The batch joins: a zombie never
            // displays that world. A verdict reader among them re-runs now, as the holder's verdict lane's work
            // (#3444).
            let mut zombies = takeAll(&arr(&deferredZombies));
            if observeFlightHook.get().is_some() {
                port::sort_by_key(&mut zombies, |z| z._height.get());
                for z in &zombies {
                    if z._flags.get() & (REACTIVE_DISPOSED | REACTIVE_ZOMBIE) == REACTIVE_ZOMBIE && z._config.get() & CONFIG_VERDICT != 0 {
                        recompute(z, false)?;
                    }
                }
            }
            // The unchanged passes' tails stay linked (A30, #3469): no trim.
        } else {
            commitPendingNodes()?;
            // The flush committed: an unchanged pass's stale tail goes now, unless a later pass threw or an effect
            // owes a run.
            let ht = arr(&heldTrims);
            let mut i = 0;
            while i < ht.len() {
                let t = ht.get(i).unwrap();
                i += 1;
                if !t._x.get().is_some_and(|x| x._error.with(|e| e.is_some())) && !t._modified.get() { trimStaleDeps(&t) }
            }
        }
        // The list is the flush's either way.
        if arr(&heldTrims).len() != 0 { arr(&heldTrims).set_length(0) }
        // Lanes: a blocked one parks its frame; an unblocked one reveals this round's work. Then land every
        // transaction no frame is waiting on — its lanes end with it. Backwards: a landing removes its entry.
        let own = self._queues.get();
        let mut lanes: Option<QueuePair> = None;
        // The passes that read this frame's stagings as the screen re-derive on the committed world.
        if let Some(h) = laneSeamsHook.get() {
            let l = newQueues();
            self._queues.set(l.clone());
            lanes = Some(l);
            h(t.as_ref())?;
            if arr(&stagedReaders).len() != 0 { arr(&stagedReaders).set_length(0) }
        }
        self._queues.set(newQueues());
        let ts = arr(&transactions);
        let mut k = ts.len() as isize - 1;
        while k >= 0 {
            let u = ts.get(k as usize).unwrap();
            if blocked(&u) { k -= 1; continue }
            ts.splice(k as usize, 1, std::iter::empty());
            if let Some(h) = endLanesHook.get() { h(&u)? }
            land(&u)?;
            // A landing's commits can dispose a zombie a transaction judged above was blocked on (#3463).
            k = ts.len() as isize - 1;
        }
        // The store folds the pending backings whose container nodes committed.
        if let Some(h) = storeCommitHook.get() { h()? }
        // Marks declared outside a transaction (affects.ts).
        let live = t.as_ref().and_then(liveTx);
        if let Some(h) = releaseAmbientMarksHook.get() { h(live.as_ref()) }
        // The effect phase: lane work first, then this flush's runs, then the runs the landings held (#3540, #3528).
        // A parked frame's runs wait with its transaction instead.
        let parked = live.is_some();
        // OBSERVE: attrHooks.holdStart(live) when parked
        for i in 0..2 {
            let ownI = queueAt(&own, i);
            if let Some(live) = &live { append(&queueAt(&live._queues.get(), i), &ownI) }
            let cur = queueAt(&self._queues.get(), i);
            let lanesI = lanes.as_ref().map(|l| queueAt(l, i));
            // The plain flush has nothing to order around its own runs: they are the queue as they stand.
            let q = if parked || lanesI.as_ref().is_some_and(|l| l.len() != 0) || cur.len() != 0 {
                let out = Array::new();
                if let Some(l) = &lanesI { append(&out, l) }
                if !parked { append(&out, &ownI) }
                append(&out, &cur);
                out
            } else {
                ownI
            };
            self._queues.get().set(i, q);
        }
        if arr(&deferredZombies).len() != 0 {
            // Survivors are the displayed frame of a held pass: they rerun for the live write, parents first.
            let mut zombies = takeAll(&arr(&deferredZombies));
            port::sort_by_key(&mut zombies, |z| z._height.get());
            for z in &zombies {
                if z._flags.get() & REACTIVE_DISPOSED == 0 { recompute(z, false)? }
            }
        }
        // Boundaries: readers that settled, landed or died this flush are dropped.
        if let Some(h) = boundarySeamHook.get() { h()? }
        Ok(())
    }
    pub fn run(&self, r#type: u32) -> R<()> {
        let q = self._queues.get();
        let effects = queueAt(&q, (r#type - 1) as usize);
        if effects.len() != 0 {
            q.set((r#type - 1) as usize, Array::new());
            runQueue(&effects, r#type)?;
        }
        Ok(())
    }
    /// `enqueue(type, fn, lane = passLane)`: `lane` `None` is the default (an explicit `undefined` included),
    /// `Some(None)` an explicit null. Lane work's runs are the lane's.
    pub fn enqueue(&self, r#type: u32, f: QueueCallback, lane: Option<Option<Tx>>) {
        let lane = match lane { None => passLane.get(), Some(l) => l };
        // Lane work's runs run at its reveal; a run given a transaction that is not a lane is the frame's.
        if r#type != 0 {
            let q = match &lane { Some(l) if l._lane.get() => l._queues.get(), _ => self._queues.get() };
            queueAt(&q, (r#type - 1) as usize).push(f);
        }
        schedule();
    }
    /// Status reaching the root: pending is absorbed (and joins the flush's transaction); an error is unhandled
    /// (`false` → the caller halts). A boundary is asked first (`catchHook`).
    pub fn notify(&self, node: &N, mask: u32, flags: u32, error: Option<Thrown>) -> R<bool> {
        if let Some(h) = catchHook.get() { if h(node, flags & mask, error.as_ref())? { return Ok(true) } }
        if mask & STATUS_PENDING != 0 {
            if flags & STATUS_PENDING != 0 {
                if cfg!(feature = "dev") && _enforceLoadingBoundary.get() { _hitUnhandledAsync.set(true) }
                // A pass that went pending holds its frame (A15; #3407, #3461). Lane work holds the lane instead.
                if passLane.get().is_none() { joinFuture(None) }
            }
            return Ok(true);
        }
        Ok(false)
    }
}
impl IQueue for GlobalQueue {
    fn enqueue(&self, r#type: u32, f: QueueCallback) { GlobalQueue::enqueue(self, r#type, f, None) }
    fn run(&self, r#type: u32) -> R<()> { GlobalQueue::run(self, r#type) }
    fn notify(&self, node: &N, mask: u32, flags: u32, error: Option<Thrown>) -> R<bool> {
        GlobalQueue::notify(self, node, mask, flags, error)
    }
}

/// A15's stale readers re-derive on the landed world, next round. Truthy when an effect re-derives (`land`).
pub fn reruns(u: &Tx) -> bool {
    let mut frame = false;
    let rr = &u._reruns;
    let mut i = 0;
    while i < rr.len() {
        let r = rr.get(i).unwrap();
        i += 1;
        // An errored reader's display is its error (D-39, #3945), unless its source is errored no longer; a
        // reader's own error over the committed value re-derives (A10, A15); a boundary's structure re-derives
        // (D-3, #4405).
        let s = r._x.get().and_then(|x| x._error.get()).and_then(|e| errorSource(&e));
        if r._flags.get() & REACTIVE_DISPOSED != 0
            || (r._statusFlags.get() & STATUS_ERROR != 0
                && (r._type.get() != 0 || r._config.get() & CONFIG_FRAME == 0)
                && s.as_ref() != Some(&r)
                && s.as_ref().map_or(STATUS_ERROR, |s| s._statusFlags.get()) & STATUS_ERROR != 0)
        {
            continue;
        }
        if r._flags.get() & REACTIVE_FRAME_READ != 0 || (observeFlightHook.get().is_some() && r._config.get() & CONFIG_VERDICT != 0) {
            // The held runs wait for the re-derivation (#4407, #4648, F-6, S-51).
            frame = true;
            // A lane's reveal leaves the mark to the transaction (#4397).
            if !u._lane.get() { r._flags.set(r._flags.get() & !REACTIVE_FRAME_READ) }
            r._modified.set(false);
            // A run one of its children queued this flush is for the frame being replaced — void too (#3404).
            let mut c = r._firstChild.get();
            while let Some(ch) = c {
                if ch._type.get() != 0 { ch._modified.set(false) }
                c = ch._nextSibling.get();
            }
            // A frame flight the seam parked asked the question this landing would: adopted (F-9).
            if let Some(h) = laneAdoptHook.get() { h(&r, None); }
            enqueueSub(&r);
        }
    }
    u._reruns.set_length(0);
    frame
}
/// The landing: the held frame becomes the frame.
fn land(u: &Tx) -> R<()> {
    // OBSERVE: attrHooks.transitionSettled(u)
    let frame = reruns(u);
    if let (Some(h), Some(m)) = (releaseMarksHook.get(), u._marks.get()) { h(&m) }
    // Old children die in the commits, then the stashed effects run. A node a lane took over since is the lane's.
    let mut i = 0;
    while i < u._nodes.len() {
        let n = u._nodes.get(i).unwrap();
        i += 1;
        if xTx(&n).is_none() || txOf(&n) != *u { continue }
        n._x.get().unwrap()._transaction.set(None);
        commitPendingNode(&n)?;
    }
    // An effect re-derives next round: the held runs wait for it (D-9, #4071), queued last in this effect phase.
    if frame {
        let u2 = u.clone();
        queueAt(&globalQueue()._queues.get(), 1).push(Func::from_rc(Rc::new(move |_: u32| { releaseQueues(&u2); Ok(()) })));
    } else {
        releaseQueues(u);
    }
    Ok(())
}
/// The held runs join this flush's effect phase after its own runs (#3540's log order).
pub fn releaseQueues(u: &Tx) {
    for i in 0..2 {
        append(&queueAt(&globalQueue()._queues.get(), i), &queueAt(&u._queues.get(), i));
        u._queues.get().set(i, Array::new());
    }
}
/// `a.push(...b)` without the argument-count limit.
fn append<T: Clone + Trace>(a: &Array<T>, b: &Array<T>) {
    let mut i = 0;
    while i < b.len() {
        if let Some(x) = b.get(i) { a.push(x) }
        i += 1;
    }
}
/// A15's stale reader: `c` was served the committed value of a node `t` holds; re-derived after `t`'s landing
/// (#4932).
pub fn staleReader(c: &N, t: &Tx) {
    t._reruns.push(c.clone());
    c._flags.set(c._flags.get() | REACTIVE_FRAME_READ);
}
pub fn queuePendingNode(node: &N) {
    if cfg!(feature = "dev") { lastStagedNodeName.set(node._name.get().to_option()) }
    arr(&pendingNodes).push(node.clone());
    if !globalQueue()._running.get() { markUnflushedStaged() } // A28
    // OBSERVE: attrHooks.staged(node)
}
pub fn bumpNotifyEpoch() { notifyEpoch.set(notifyEpoch.get() + 1) }
/// Notify a node's subscribers: each is enqueued (missed-wake latch #3037, snapshot staleness, owner reads).
pub fn insertSubs(node: &N) {
    // §12d: stamp before walking.
    node._notifiedAt.set(notifyEpoch.get() as i32);
    let cfg = node._config.get();
    let hasSnapshot = cfg & CONFIG_HAS_SNAPSHOT != 0 && node._x.get().is_some_and(|x| x._snapshotValue.with(|v| v.is_some()));
    // OBSERVE: fan-out count
    let mut s = node._subs.get();
    while let Some(l) = s {
        let sub = l._sub.clone();
        // Missed-wake latch (#3037): this write lands while the subscriber is mid-recompute and the pass already
        // validated this dep. Not the tail link: the read in flight. A signal's owned write is a missed wake (F-10).
        if sub._flags.get() & REACTIVE_RECOMPUTING_DEPS != 0
            && l._gen.get() == sub._depGen.get()
            && (sub._depsTail.get().as_ref() != Some(&l) || !node.is_computed())
        {
            sub._flags.set(sub._flags.get() | REACTIVE_MISSED_WAKE);
        }
        if hasSnapshot && sub._config.get() & CONFIG_IN_SNAPSHOT_SCOPE != 0 {
            sub._flags.set(sub._flags.get() | REACTIVE_SNAPSHOT_STALE);
            s = l._nextSub.get();
            continue;
        }
        enqueueSub(&sub);
        if sub._flags.get() & REACTIVE_OWNER_READS != 0 { markNode(&sub._parent.get().unwrap(), REACTIVE_CHECK) }
        s = l._nextSub.get();
    }
    // OBSERVE: noteFanOut(node, fanOut) from GRAPH_SIZE_WARN_AT
}
/// Every flight `c` waits on is a `refresh()` re-ask (#4824, #4969). `seen` defaults to a new set.
pub fn reasks(c: &N, seen: Option<&Set<N>>) -> bool {
    let seen = seen.cloned().unwrap_or_else(Set::new);
    let x = c._x.get().unwrap();
    let mut sources = Vec::new();
    match x._pendingSources.get() { Some(s) => s.for_each(|p| sources.push(p)), None => sources.push(c.clone()) }
    sources.iter().all(|p| {
        if p == c { p._x.get().unwrap()._reask.get() }
        else { seen.has(p) || { seen.add(p.clone()); reasks(p, Some(&seen)) } }
    })
}
/// Lane work re-staged: the subscribers are notified and the lane's members re-derive as its work (#3460).
pub fn laneDirty(node: &N, l: &Tx) {
    insertSubs(node);
    // A store's guess carrier: the readers of the keys it changed are dirtied as the lane's work too.
    if node._config.get() & CONFIG_SLOT_NODE != 0 { if let Some(h) = GlobalQueue__slotDirty.get() { h(node, l) } }
    let mut s = node._subs.get();
    while let Some(lk) = s {
        let c = lk._sub.clone();
        let mut t = xTx(&c);
        let render = c._type.get() == EFFECT_RENDER;
        // A reader waiting only on re-asks follows the guess (D-34, F-11, F-1); one waiting on a new question stays
        // with the hold that asked it (D-33). A memo the guess's own hold holds is that hold's question either way.
        if c._statusFlags.get() & (STATUS_PENDING | STATUS_UNINITIALIZED) == STATUS_PENDING
            && c._config.get() & CONFIG_OVERRIDE == 0
            && (reasks(&c, None)
                || (c._type.get() == 0
                    && t.as_ref().is_some_and(|t| !t._lane.get() && resolveTx(t) == resolveTx(&l._parent.get().unwrap()))))
        {
            t = Some(l.clone());
            list(&c, l);
        }
        if render && node._config.get() & CONFIG_VERDICT != 0 {
            c._config.set(c._config.get() | CONFIG_VERDICT);
            c._flags.set(c._flags.get() & !REACTIVE_LANE_DIRTY);
        }
        // A reader in another lane whose removal is staged is still on screen (D-9).
        let dirty = match &t {
            Some(t) if t._lane.get() => sameLane(t, l) || c._flags.get() & REACTIVE_ZOMBIE != 0,
            _ => c._type.get() != 0,
        };
        if dirty { c._flags.set(c._flags.get() | REACTIVE_LANE_DIRTY) }
        s = lk._nextSub.get();
    }
}
/// An effect owes a run: marked, and its bound runner queued in its phase.
pub fn queueEffectRun(node: &N) {
    node._modified.set(true);
    let f = match node._boundRunEffect.get() {
        Some(f) => f,
        None => {
            // (traced: it holds the effect)
            let f: QueueCallback = Func::traced(node.clone(), super::effect::runEffect);
            node._boundRunEffect.set(Some(f.clone()));
            f
        }
    };
    globalQueue().enqueue(node._type.get(), f, None);
}
/// One lane, or two of one link group (#3335): one reveal unit.
pub fn sameLane(a: &Tx, b: &Tx) -> bool {
    a == b || a._links.get().is_some_and(|g| b._links.get().is_some_and(|h| g == h))
}
/// A staged value becomes the node's value: truthy when one was staged.
pub fn applyStaged(n: &N) -> bool {
    match n._pendingValue.take() {
        Some(v) => { n._value.set(v); true }
        None => false,
    }
}
fn superseded(n: &N) -> bool {
    n._statusFlags.get() & STATUS_UNINITIALIZED == 0
        && n._x.get().is_some_and(|x| x._inFlight.with(|f| f.is_some()) && !x._reask.get())
        && { n._pendingValue.set(None); true }
}
/// L2: the commit, where a pass stops being uncommitted (a staged error publishes through `notifyStatus`, D-41).
pub fn commitPendingNode(n: &N) -> R<()> {
    // A pass still in flight (pending, nothing staged) stays uncommitted.
    if !n.is_computed() {
        n._config.set(n._config.get() & !(CONFIG_STAGED | CONFIG_HELD));
        applyStaged(n);
        return Ok(());
    }
    // A commit beneath a flight publishes its inputs (#3305). A staged answer to a question a later pass replaced
    // is not the frame's (F-2): the node stays in flight on the committed value.
    let inFlight = n._statusFlags.get() & STATUS_PENDING != 0 && (n._pendingValue.with(|p| p.is_none()) || superseded(n));
    let err = n._config.get() & CONFIG_STAGED_ERROR;
    // An answer commits: the error it replaces leaves the display (D-41).
    if !inFlight { if let Some(x) = n._x.get() { x._shownError.set(None) } }
    let c = n._config.get();
    n._config.set(if inFlight {
        (c & !(CONFIG_HELD | CONFIG_HELD_FRAME)) | CONFIG_INPUTS_PUBLISHED
    } else {
        c & !(CONFIG_HELD | CONFIG_HELD_FRAME | CONFIG_STAGED | CONFIG_INPUTS_PUBLISHED | CONFIG_STAGED_ERROR)
    });
    // D-41: the staged answer is an error — published now, through the ordinary error path (`stageError`).
    if err != 0 {
        let e = n._pendingValue.take();
        n._time.set(clock.get() + 1);
        super::r#async::notifyStatus(n, STATUS_ERROR, e.map(|v| v.get::<Thrown>()))?;
    } else if applyStaged(n) {
        // A node born staged initializes at this commit.
        n._statusFlags.set(n._statusFlags.get() & !STATUS_UNINITIALIZED);
        // A quiet re-ask's classification dies with the landed value's commit (A19 exc. 2, #3178); the A28 stash too.
        if let Some(x) = n._x.get() { x._reask.set(false); x._flushed.set(None) }
        // An effect born held (L2): its first run is this commit's (A29).
        if n._type.get() != 0 && n._type.get() != EFFECT_TRACKED { queueEffectRun(n) }
    }
    // The committed value closes a loading window here (#2990).
    n._loading.set(false);
    n._flags.set(n._flags.get() & !REACTIVE_MANUAL_WRITE);
    // The previous frame's tail goes (A30, #3410) — only after a clean pass.
    if !n._x.get().is_some_and(|x| x._error.with(|e| e.is_some())) { trimStaleDeps(n) }
    if n._statusFlags.get() & STATUS_PENDING == 0 { n._statusFlags.set(n._statusFlags.get() & !STATUS_UNINITIALIZED) }
    // L2: the frame this commit replaces, parked by the pass, goes.
    if !inFlight {
        if let Some(x) = n._x.get() {
            if x._pendingFirstChild.with(|c| c.is_some()) || x._pendingDisposal.with(|d| !matches!(d, Disposal::None)) {
                disposeChildren(n, false, true);
            }
        }
    }
    Ok(())
}
fn commitPendingNodes() -> R<()> {
    let pn = arr(&pendingNodes);
    let mut i = 0;
    while i < pn.len() {
        let n = pn.get(i).unwrap();
        i += 1;
        // A lane's re-staging is the lane's to reveal; a held one its transaction's to commit.
        if n._config.get() & (CONFIG_OVERRIDE | CONFIG_HELD) == 0 { commitPendingNode(&n)? }
    }
    pn.set_length(0);
    Ok(())
}

const FLUSH_IN_ACTION: &str = concat!(
    "[FLUSH_IN_ACTION] flush() inside an action body is not allowed. An action's writes are held in its ",
    "transaction and commit when the action settles: flush() cannot reveal them, and draining here would ",
    "detach the writes that follow from the transaction. Remove the flush(); to observe the result, read ",
    "after the action resolves."
);
fn jsError(msg: &str) -> Thrown { Thrown::new(super::error::JsError(msg.into())) }

/// `flush()`: synchronously processes the pending reactive queue.
pub fn flush() -> R<()> {
    super::core::init();
    if actionDepth.get() > 0 {
        if cfg!(feature = "dev") { return Err(jsError(FLUSH_IN_ACTION)) }
        return Ok(());
    }
    if globalQueue()._running.get() {
        if cfg!(feature = "dev") && inTrackedQueueCallback.get() {
            return Err(jsError(concat!(
                "Cannot call flush() from inside onSettled or createTrackedEffect. flush() is not reentrant there. ",
                "Writes made here are processed in the same flush's continuation; to force a drain afterwards, defer it: queueMicrotask(() => flush())."
            )));
        }
        if cfg!(feature = "dev") && inEffectCallback.get() {
            super::dev::reportDiagnostic("FLUSH_IN_EFFECT_CALLBACK", "lifecycle", "warn", concat!(
                "[FLUSH_IN_EFFECT_CALLBACK] flush() called from inside an effect callback is a no-op: the flush that runs effects is already in progress. ",
                "Writes made here are processed in the same flush's continuation; to force a drain afterwards, defer it: queueMicrotask(() => flush())."
            ));
        }
        return Ok(());
    }
    if halted.get() { return Ok(()) }
    let mut count = 0u32;
    // OBSERVE: attrHooks.flushStart() when scheduled
    while scheduled.get() {
        if cfg!(feature = "dev") {
            count += 1;
            if count == 100_000 {
                rethrowCleanupError(true)?;
                // Attribution beats a bare guard (#3140).
                let last = lastStagedNodeName.get().map(|n| format!("; last staged node: {n}")).unwrap_or_default();
                return Err(jsError(&format!("Potential Infinite Loop Detected. Kept alive by scheduled work{last}")));
            }
        }
        globalQueue().flush()?;
    }
    // OBSERVE: attrHooks.flushEnd() when drained
    // A cleanup that threw during the drain, now that the drain is complete (owner.ts).
    rethrowCleanupError(false)
}
/// `flush(fn)`: runs `fn` in a synchronous flush scope, then drains the queue.
pub fn flushFn<T>(f: impl FnOnce() -> R<T>) -> R<T> {
    super::core::init();
    if actionDepth.get() > 0 {
        if cfg!(feature = "dev") { return Err(jsError(FLUSH_IN_ACTION)) }
        return f();
    }
    syncDepth.set(syncDepth.get() + 1);
    let r = f();
    // Decrement even if the drain throws: a leaked syncDepth would stop `schedule()` from ever queuing again. The
    // drain's throw replaces the body's result (`finally`).
    let d = flush();
    syncDepth.set(syncDepth.get() - 1);
    d?;
    r
}

fn runQueue(queue: &Array<QueueCallback>, r#type: u32) -> R<()> {
    if cfg!(feature = "dev") {
        let prev = queueEvent.get();
        queueEvent.set(dispatchingEvent());
        let r = (|| -> R<()> {
            let mut i = 0;
            while i < queue.len() { queue.get(i).unwrap()(r#type)?; i += 1 }
            Ok(())
        })();
        queueEvent.set(prev);
        return r;
    }
    let mut i = 0;
    while i < queue.len() { queue.get(i).unwrap()(r#type)?; i += 1 }
    Ok(())
}

// ---- what the cycle collector follows (natively)
#[cfg(not(limonite))]
mod trace {
    use super::*;
    use gcmodule::Tracer;
    impl Trace for Mixed {
        fn trace(&self, t: &mut Tracer) { if let Mixed::Tx(x) = self { x.trace(t) } }
        fn is_type_tracked() -> bool { true }
    }
    impl Trace for Transaction {
        fn trace(&self, t: &mut Tracer) {
            self._nodes.trace(t); self._reruns.trace(t); self._into.trace(t); self._parent.trace(t);
            self._verdict.trace(t); self._links.trace(t); self.over.trace(t); self._marks.trace(t); self.waits.trace(t);
        }
        fn is_type_tracked() -> bool { true }
    }
    // `_queues` holds closures only: not traced (obj.rs: references captured by closures are not followed).
    impl Trace for GlobalQueue {
        fn is_type_tracked() -> bool { false }
    }
}
