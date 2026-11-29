//! Port of `src/core/dev.ts`: the development tier — devtools hooks, graph traversal, the diagnostics channel and its
//! console face, and the dev checks other modules call (CAUGHT_REACTIVE_READ, strict reads, graph size). Called only
//! with the `dev` feature.
//!
//! Left out: the attribution engine's side (`attrHooks`, `withInteraction`, `withOrigin`, `currentOrigin`, the
//! records channel, the `AttributionSlot`) and the `OBSERVE` object, each with an `// OBSERVE:` note where it was;
//! `registerRoot`/`unregisterRoot`/`liveRootOwners` (observe-tier, for the engine's `graphSize`); the `__TEST__`
//! throw of `assertInvariant` (`// TEST:`).
#![allow(dead_code)]
use super::constants::*;
use super::core::{callbackDepth, context, disposalDepth, resetDisposalDepth, runWithOwner, setSignal as writeSignal, EVENT_HANDLER_READ};
use super::error::{JsError, NotReadyError};
use super::r#async::Flight;
use super::types::{WriteArg, L, N};
use super::{Global, R};
use port::{console, queue_microtask, Array, Func, Map, Obj, Set, Slot, Thrown, Value, WeakMap, WeakSet};
// (natively: the collector's tracing, implemented below)
#[cfg(not(limonite))]
use port::Trace;
use std::cell::Cell;
use std::rc::Rc;

// ---- DevHooks

/// `DevHooks`: what devtools install. Each is called when set (`hooks.onOwner?.(owner)`).
#[derive(Default)]
pub struct DevHooks {
    pub onOwner: Slot<Option<Func<dyn Fn(&N) -> R<()>>>>,
    /// `(value, owner)`: a signal (a node, as `Value::with_eq(node)`) or a store, and the owner it was created under
    pub onGraph: Slot<Option<Func<dyn Fn(&Value, Option<&N>)>>>,
    pub onUpdate: Slot<Option<Func<dyn Fn() -> R<()>>>>,
    /// `(state, property, value, prev)`
    pub onStoreNodeUpdate: Slot<Option<Func<dyn Fn(&Value, &Value, &Value, &Value) -> R<()>>>>,
    /// @internal Every node read (the frames client's identity-drift check; `setReadWatch`).
    pub onRead: Slot<Option<Func<dyn Fn(&N) -> R<()>>>>,
}

/// `DiagnosticSeverity`: `"info" | "warn" | "error"`. `info` is the advisory tier: a structural fact worth surfacing
/// that is not presumptively a bug; budget/assertion consumers treat only `warn`/`error` as failures.
pub type DiagnosticSeverity = &'static str;
// `DiagnosticCode` and `DiagnosticKind`: string unions in the TypeScript; strings here (`entry.code`, `entry.kind`).

/// First warning when a change reaches (or a pass tracks) this many edges.
pub const GRAPH_SIZE_WARN_AT: u32 = 2000;
/// Re-warn once the count has grown by this much since the last warning.
pub const GRAPH_SIZE_WARN_EVERY: u32 = 500;

/// `DiagnosticEvent`. `ownerPath`: root-first chain of named owners enclosing the subject (`["<App>", "<TodoRow>",
/// "effect"]`), unnamed owners skipped; absent when there is none. `loc`: source location of the innermost located
/// node enclosing the subject. A field left out is `None`.
#[derive(Default)]
pub struct DiagnosticEvent {
    pub sequence: Cell<u32>,
    pub code: String,
    pub kind: String,
    pub severity: String,
    pub message: String,
    pub ownerId: Slot<Option<String>>,
    pub ownerName: Slot<Option<String>>,
    pub nodeName: Slot<Option<String>>,
    pub ownerPath: Slot<Option<Array<String>>>,
    pub loc: Slot<Option<String>>,
    pub data: Slot<Option<Map<String, Value>>>,
    /// (natively) this event's entries in `WeakMap`s keyed by events
    #[cfg(not(limonite))]
    pub _weak: port::Ephemerons,
}
/// natively a `WeakMap`'s entries under this key live in it (an ephemeron), so they die with it, as in JS
impl port::WeakKeyed for DiagnosticEvent {
    #[cfg(not(limonite))]
    fn ephemerons(&self) -> Option<&port::Ephemerons> { Some(&self._weak) }
}

/// an emitted event (the object listeners, captures and `reportDiagnostic` share)
pub type Entry = Obj<DiagnosticEvent>;
impl DiagnosticEvent {
    /// `{ code, kind, severity, message }`
    pub fn new(code: &str, kind: &str, severity: &str, message: &str) -> DiagnosticEvent {
        DiagnosticEvent { code: code.into(), kind: kind.into(), severity: severity.into(), message: message.into(), ..Default::default() }
    }
    /// `...fields`: `ownerId`, `ownerName`, `nodeName` (a field given wins)
    pub fn fields(self, ownerId: Option<String>, ownerName: Option<String>, nodeName: Option<String>) -> DiagnosticEvent {
        if ownerId.is_some() { self.ownerId.set(ownerId) }
        if ownerName.is_some() { self.ownerName.set(ownerName) }
        if nodeName.is_some() { self.nodeName.set(nodeName) }
        self
    }
    /// `data: { k: v, .. }`
    pub fn data(self, data: &[(&str, Value)]) -> DiagnosticEvent {
        let m = Map::new();
        for (k, v) in data { m.set(k.to_string(), v.clone()) }
        self.data.set(Some(m));
        self
    }
}

/// A findings listener: the event, and the live node it is about when the emitter located one (beside the
/// serializable event, for an in-process consumer such as devtools).
pub type DiagnosticListener = Func<dyn Fn(&Entry, Option<&N>)>;

/// `DiagnosticCapture`: `events`, `clear()`, `stop()`
pub struct DiagnosticCapture { pub events: Array<Entry>, pub stopped: Cell<bool> }
pub type Capture = Obj<DiagnosticCapture>;
impl DiagnosticCapture {
    pub fn clear(&self) { self.events.set_length(0) }
}

// OBSERVE: `AttributionSlot`, `RecordTypes`/`HostRecordTypes`, `Records`, `ServerObserve` and `Observe` (the observe
// tier's surface: the records channel and the attribution hook slot) are the engine's, not ported.

// `Dev` (the `DEV` object): `hooks`, `getChildren`, `getSignals`, `getParent`, `getSources`, `getObservers`,
// `setSignal` (setDevSignal), `report` (reportDiagnostic), `guideUrl`, below; the JS object is the bindings'.

/// `(node, value)`: the store package's slot write
pub type DevStoreSlotWriter = Func<dyn Fn(&N, Value) -> R<()>>;
port::thread_local! {
    pub static writeDevStoreSlot: Slot<Option<DevStoreSlotWriter>> = const { Slot::new(None) };
}

/// @internal The store package registers the slot-write path so this module does not import the store (avoids a
/// core ↔ store cycle).
pub fn registerDevStoreSlotWriter(f: DevStoreSlotWriter) { writeDevStoreSlot.set(Some(f)) }

/// Devtools write entry for a reactive node (#4679). Prefer the app's own setters in application code; this exists
/// for tools that only have the node. Runs as an unowned write.
pub fn setDevSignal(node: &N, value: Value) -> R<()> {
    if !cfg!(feature = "dev") { return Ok(()) }
    runWithOwner(None, || {
        if node._config.get() & CONFIG_SLOT_NODE != 0 {
            if let Some(w) = writeDevStoreSlot.get() {
                w(node, value)?;
                return Ok(());
            }
        }
        writeSignal(node, WriteArg::Value(value))?;
        Ok(())
    })
}

// (`if (__DEV__ && !__OBSERVE__) throw`: the dev feature is a superset of observe by construction here.)

port::thread_local! {
    static hooks_: Obj<DevHooks> = Obj::new(DevHooks::default());
    static diagnosticListeners: Array<DiagnosticListener> = Array::new();
    static diagnosticCaptures: Array<Capture> = Array::new();
    pub static diagnosticSequence: Cell<u32> = const { Cell::new(0) };
    /// `(event) => string | undefined`
    pub static consoleFooter: Slot<Option<Func<dyn Fn(&Entry) -> Option<String>>>> = const { Slot::new(None) };
    static footeredCodes: Set<String> = Set::new();
}
/// `DEV.hooks`
pub fn hooks() -> Obj<DevHooks> { hooks_.with(|h| h.clone()) }
fn listeners() -> Array<DiagnosticListener> { diagnosticListeners.with(|a| a.clone()) }
fn captures() -> Array<Capture> { diagnosticCaptures.with(|a| a.clone()) }

/// Registers the console footer appended to the first console report of each diagnostic code. Reported events carry
/// it as trailing lines of the same console entry; events that surface as a thrown error get it as a follow-up line.
/// Returning `None` suppresses the footer. `None` unregisters and resets the once-per-code memory.
/// @internal A seam for `solid-js`; not part of `DEV`.
pub fn setConsoleFooter(footer: Option<Func<dyn Fn(&Entry) -> Option<String>>>) {
    if !cfg!(feature = "dev") { return }
    consoleFooter.set(footer);
    footeredCodes.with(|s| s.clear());
}

/// `diagnostics` (the channel `OBSERVE.diagnostics` exposes): `subscribe`, `emit`, `capture`
pub mod diagnostics {
    use super::*;
    /// returns the unsubscribe
    pub fn subscribe(listener: DiagnosticListener) -> Func<dyn Fn()> {
        let l = listeners();
        let mut has = false;
        l.for_each(|x| if x.same(&listener) { has = true });
        if !has { l.push(listener.clone()) }
        Func::from_rc(Rc::new(move || {
            let l = listeners();
            for i in 0..l.len() { if l.get(i).is_some_and(|x| x.same(&listener)) { l.splice(i, 1, []); break } }
        }))
    }
    /// `subject`: `None` is `null` (no location)
    pub fn emit(event: DiagnosticEvent, subject: Option<&N>) -> Entry { emitDiagnosticEvent(event, subject.cloned()) }
    pub fn capture() -> Capture {
        let c = Obj::new(DiagnosticCapture { events: Array::new(), stopped: Cell::new(false) });
        captures().push(c.clone());
        c
    }
    /// `capture.stop()`: the events so far, as a copy; no more are added
    pub fn stop(c: &Capture) -> Array<Entry> {
        c.stopped.set(true);
        let all = captures();
        for i in 0..all.len() { if all.get(i).is_some_and(|x| x.same(c)) { all.splice(i, 1, []); break } }
        let out = Array::new();
        c.events.for_each(|e| out.push(e));
        out
    }
}

// OBSERVE: `flightOrigins` and `attributionSlot` (`installed`, `withInteraction`, `withOrigin`, `currentOrigin`,
// `markFlight`, `flightOrigin`): the attribution engine's slot.
// OBSERVE: `recordsChannel()` (the process-wide records channel under `Symbol.for(..)`) and the `OBSERVE` object
// (`diagnostics`, `records`, `attribution`, `server`, `exclude`, `include`, `isExcluded`, `ownerPath`). Its
// `exclude`/`include` bodies are `exclude`/`include` below, for the channel's own check.

// ---- Excluded owners
//
// An observer that lives inside the observed app marks its root; both channels check the subject's owner chain and
// stay silent under it. One map, `true` excluded / `false` included, and the nearest marker up the chain decides.
port::thread_local! {
    static markedOwners: WeakMap<N, bool> = WeakMap::new();
    static hasExclusions: Cell<bool> = const { Cell::new(false) };
    /// Events built for an excluded subject: never delivered, never reported.
    static suppressedEvents: WeakSet<Entry> = WeakSet::new();
}
/// `OBSERVE.exclude(owner)`
pub fn exclude(owner: &N) {
    markedOwners.with(|m| m.set(owner.clone(), true));
    hasExclusions.set(true);
}
/// `OBSERVE.include(owner)`: no flag flip — with nothing excluded there is nothing to re-admit.
pub fn include(owner: &N) { markedOwners.with(|m| m.set(owner.clone(), false)) }

/// `"_parent" in subject`: an owner (a root or a computation); a signal has no `_parent` and hops to its `_owner`
fn isOwner(n: &N) -> bool { n._root.get() || n.is_computed() }
/// the first owner of the subject's chain: the subject itself when it is an owner, else its registering owner
fn ownerOf(subject: &N) -> Option<N> { if isOwner(subject) { Some(subject.clone()) } else { subject._owner.get() } }

pub fn isExcluded(subject: Option<&N>) -> bool {
    let Some(subject) = subject else { return false };
    if !hasExclusions.get() { return false }
    let mut owner = ownerOf(subject);
    while let Some(o) = owner {
        if let Some(marked) = markedOwners.with(|m| m.get(&o)) { return marked }
        owner = o._parent.get();
    }
    false
}

/// For engines that cache the verdict per node: is anything excluded at all?
pub fn anyExcluded() -> bool { hasExclusions.get() }

/// Was `entry` built for an excluded subject? Once-per-key reporters must not spend their slot on it.
pub fn isSuppressed(entry: &Entry) -> bool { suppressedEvents.with(|s| s.has(entry)) }

// The repair guide: one page per code on the docs site. The slug is the code lowercased with `_` → `-`.
const GUIDE_URL: &str = "https://docs.solidjs.com/reference/solid-js/diagnostics/";

/// `DEV.guideUrl(code)`: the URL of `code`'s page in the docs
pub fn guideUrl(code: &str) -> String { format!("{GUIDE_URL}{}", code.to_lowercase().replace('_', "-")) }

/// Dev-mode internal consistency check. A failure means the reactive system contradicted itself (not that user code
/// misbehaved). Logs in dev builds so user apps degrade instead of crashing.
pub fn assertInvariant(condition: bool, name: &str, message: &str) {
    if !cfg!(feature = "dev") || condition { return }
    let full = format!("[INVARIANT_VIOLATION] {name}: {message}");
    let entry = emitDiagnostic_(
        DiagnosticEvent::new("INVARIANT_VIOLATION", "error", "error", &full).data(&[("invariant", Value::with_eq(name.to_string()))]),
    );
    // TEST: `if (__TEST__) throw new Error(full)` (the suite treats any violation as a hard failure)
    reportDiagnosticEntry(&entry);
}

// `DiagnosticSubject`: anything a diagnostic can be about — an owner (root, computed, effect) or a signal: a node.

/// Root-first names of the owners enclosing `subject` (inclusive when the subject is itself a named owner). Signals
/// hop to their registering owner (`_owner`, set by registerGraph). Unnamed owners are skipped so the path reads as
/// the component tree plus the scope: `<App> › <TodoRow> › effect`.
pub fn ownerPath(subject: Option<&N>) -> Option<Array<String>> {
    let subject = subject?;
    let mut owner = ownerOf(subject);
    let mut path: Vec<String> = vec![];
    while let Some(o) = owner {
        if let Some(name) = o._name.get().to_option() { if !name.is_empty() { path.push(name) } }
        owner = o._parent.get();
    }
    if path.is_empty() { return None }
    let out = Array::new();
    for name in path.into_iter().rev() { out.push(name) }
    Some(out)
}

/// The innermost source location on the subject's chain: the subject's own `_loc`, else the first `_loc` up the
/// owners — a signal hops to its registering owner, then `_parent` upward.
fn locationOf(subject: Option<&N>) -> Option<String> {
    let mut node = subject.cloned();
    while let Some(n) = node {
        if let Some(loc) = n._loc.get().to_option() { if !loc.is_empty() { return Some(loc) } }
        node = if isOwner(&n) { n._parent.get() } else { n._owner.get() };
    }
    None
}

const OPTIMISTIC_WRITE_BEFORE_LOAD_MESSAGE: &str = concat!(
    "[OPTIMISTIC_WRITE_BEFORE_LOAD] Optimistic write to a source that has not loaded yet. ",
    "Before its first answer the source is loading, not showing a value to be optimistic over. ",
    "Keep the pending items in a separate list (an outbox) until the source loads, ",
    "or disable the action until the source has loaded."
);

/// DEV (#4656): an optimistic write to a derived optimistic store whose first answer has not landed (`source`: the
/// store's derive). Called under dev only.
pub fn devGuardOptimisticBeforeLoad(source: Option<&N>) -> R<()> {
    if let Some(source) = source {
        if source._statusFlags.get() & STATUS_UNINITIALIZED != 0 {
            emitDiagnostic_(
                DiagnosticEvent::new("OPTIMISTIC_WRITE_BEFORE_LOAD", "write", "error", OPTIMISTIC_WRITE_BEFORE_LOAD_MESSAGE)
                    .data(&[("operation", Value::with_eq("optimistic".to_string()))]),
            );
            return Err(Thrown::new(JsError(OPTIMISTIC_WRITE_BEFORE_LOAD_MESSAGE.into())));
        }
    }
    Ok(())
}

const OPTIMISTIC_WRITE_WHILE_LOADING_MESSAGE: &str = concat!(
    "[OPTIMISTIC_WRITE_WHILE_LOADING] Optimistic write to a source that is loading a new question. ",
    "The guess is an edit of the previous answer, and the new answer replaces it (D-34). ",
    "Keep the control unavailable until the source has loaded (inside its `Loading`, or disabled ",
    "while it is pending), or keep the pending change in a separate list until it lands."
);

/// A `refresh()` re-ask is the same question (D-34): its own, or every source the node waits on re-asked.
fn reasked(n: &N) -> bool {
    let own = |s: &N| s._flags.get() & REACTIVE_REASK != 0 || s._x.get().is_some_and(|x| x._reask.get());
    if own(n) { return true }
    let Some(sources) = n._x.get().and_then(|x| x._pendingSources.get()) else { return false };
    if sources.size() == 0 { return false }
    let mut every = true;
    sources.for_each(|s| if !(!s.same(n) && own(&s)) { every = false });
    every
}
port::thread_local! {
    static warnedWhileLoading: WeakSet<N> = WeakSet::new();
}

/// DEV (#4795): an optimistic write to a source that has answered before and is loading a new question: the setter
/// composes on the previous answer, and the new one replaces the guess (D-34). Not before the first answer, not over
/// a `refresh()`, not a node already carrying a guess. Once per source.
pub fn devWarnOptimisticWhileLoading(n: Option<&N>) {
    let Some(n) = n else { return };
    if (n._statusFlags.get() & (STATUS_PENDING | STATUS_UNINITIALIZED)) == STATUS_PENDING
        && n._config.get() & CONFIG_OVERRIDE == 0
        && !reasked(n)
        && !warnedWhileLoading.with(|w| w.has(n))
    {
        warnedWhileLoading.with(|w| w.add(n.clone()));
        reportDiagnosticEntry(&emitDiagnosticEvent(
            DiagnosticEvent::new("OPTIMISTIC_WRITE_WHILE_LOADING", "write", "warn", OPTIMISTIC_WRITE_WHILE_LOADING_MESSAGE)
                .fields(None, None, n._name.get().to_option())
                .data(&[("operation", Value::with_eq("optimistic".to_string()))]),
            Some(n.clone()),
        ));
    }
}

/// Records a diagnostic on the structured channel (listeners, captures) and returns the entry. `subject` locates it:
/// the current reactive `context` by default (`emitDiagnostic_`), the node for scheduler-time findings, or `None`
/// (`null`) for events that have no location by nature. An `ownerPath` (or `loc`) already on the event wins over
/// the subject walk. Console output is a separate, dev-tier step — see `reportDiagnostic`.
pub fn emitDiagnosticEvent(event: DiagnosticEvent, subject: Option<N>) -> Entry {
    diagnosticSequence.set(diagnosticSequence.get() + 1);
    event.sequence.set(diagnosticSequence.get());
    let entry = Obj::new(event);
    // The observer's own subtree: build the entry (the caller may throw its message) but tell nobody.
    if isExcluded(subject.as_ref()) {
        suppressedEvents.with(|s| s.add(entry.clone()));
        return entry;
    }
    if entry.ownerPath.with(|p| p.is_none()) {
        if let Some(path) = ownerPath(subject.as_ref()) { entry.ownerPath.set(Some(path)) }
    }
    if entry.loc.with(|l| l.is_none()) {
        if let Some(loc) = locationOf(subject.as_ref()) { entry.loc.set(Some(loc)) }
    }
    let live = subject;
    if let Some(live) = &live { eventSubjects.with(|m| m.set(entry.clone(), live.clone())) }
    // (a snapshot of the listeners, as `for..of` over a Set visits what is there)
    let ls = listeners();
    for i in 0..ls.len() { if let Some(l) = ls.get(i) { l(&entry, live.as_ref()) } }
    captures().for_each(|c| c.events.push(entry.clone()));
    // Footer for events that never reach reportDiagnostic because the call site throws the message instead (every
    // such site is severity "error"): a microtask lands it below the thrown error. Sites that DO report consume the
    // once-per-code slot synchronously first, so this finds it taken and stays silent. Advisory (`info`) events get no
    // footer. Dev-tier: the footer is console guidance.
    if cfg!(feature = "dev") && entry.severity == "error" && consoleFooter.with(|f| f.with(|f| f.is_some()))
        && !footeredCodes.with(|s| s.has(&entry.code))
    {
        let e = entry.clone();
        queue_microtask(move || {
            if let Some(footer) = takeFooter(&e) { console::warn(&footer, &[]) }
        });
    }
    entry
}
/// `emitDiagnostic(event)`: located at the current reactive `context`
pub fn emitDiagnostic_(event: DiagnosticEvent) -> Entry { emitDiagnosticEvent(event, context.get()) }

/// The once-per-code footer text, consuming the slot. `None` if taken or unregistered.
fn takeFooter(entry: &Entry) -> Option<String> {
    let footer = consoleFooter.get()?;
    if footeredCodes.with(|s| s.has(&entry.code)) { return None }
    footeredCodes.with(|s| s.add(entry.code.clone()));
    footer(entry)
}

port::thread_local! {
    /// The subject each emitted event was about, for the console step (a rendering runtime may stamp a binding effect
    /// with the DOM element it writes, `_devElement`). Keyed by the entry.
    static eventSubjects: WeakMap<Entry, N> = WeakMap::new();
}
/// the live node `entry` was about, when the emitter located one
pub fn subjectOf(entry: &Entry) -> Option<N> { eventSubjects.with(|m| m.get(entry)) }

/// The `at` line of a console report: the event's `loc` as the compiler wrote it. (In a browser the TypeScript
/// prefixes `location.origin` so the dev server's file links; port has no `document`/`location`: printed as-is.)
fn locationLine(loc: &str) -> String { loc.to_string() }

/// The locating lines of a console report: `\n  in <App> › <TodoRow> › effect` (the owner path) and
/// `\n  at src/App.tsx:18:3`, each when the entry carries it; `""` when it carries neither.
pub fn locationLines(entry: &Entry) -> String {
    let mut text = String::new();
    if let Some(path) = entry.ownerPath.get() {
        let mut names = vec![];
        path.for_each(|n| names.push(n));
        text += &format!("\n  in {}", names.join(" › "));
    }
    if let Some(loc) = entry.loc.get() { if !loc.is_empty() { text += &format!("\n  at {}", locationLine(&loc)) } }
    text
}

/// `reportDiagnostic(entry)` (`DEV.report`; `reportDiagnostic` here is the call sites' shorthand, below): the
/// console face of a diagnostic — ONE entry per finding: the message, the owner path, the source location, and
/// the once-per-code footer as trailing lines. Severity picks the console method. Call sites report the entry
/// `emitDiagnostic` returned so the structured and console channels never disagree.
pub fn reportDiagnosticEntry(entry: &Entry) {
    if !cfg!(feature = "dev") || isSuppressed(entry) { return }
    let mut text = entry.message.clone() + &locationLines(entry);
    if let Some(footer) = takeFooter(entry) { text += &format!("\n{footer}") }
    // (`_devElement`, the element a rendering runtime tagged a binding effect with, as a second console argument:
    // no runtime here tags one.)
    if entry.severity == "error" { console::error(&text, &[]) } else { console::warn(&text, &[]) }
}

/// Shared strict-read diagnostics for core read() and the store proxy traps. Always throws (`never`): returns the
/// error to throw. Fields: `ownerId`, `ownerName`, `nodeName`.
pub fn throwPendingUntrackedRead(strictReadLabel: &str, ownerId: Option<String>, ownerName: Option<String>, nodeName: Option<String>) -> Thrown {
    let message = format!(
        "[PENDING_ASYNC_UNTRACKED_READ] Reading a pending async value directly in {strictReadLabel}. {}",
        if strictReadLabel == EVENT_HANDLER_READ {
            "Event handlers are not reactive: read the value inside the handler function instead."
        } else {
            "Async values must be read within a tracking scope (JSX, a memo, or an effect's compute function)."
        }
    );
    emitDiagnostic_(
        DiagnosticEvent::new("PENDING_ASYNC_UNTRACKED_READ", "async", "error", &message)
            .fields(ownerId, ownerName, nodeName)
            .data(&[("strictRead", Value::with_eq(strictReadLabel.to_string()))]),
    );
    Thrown::new(JsError(message))
}

/// Fields: `ownerId`, `ownerName`, `nodeName`.
pub fn warnStrictReadUntracked(strictReadLabel: &str, ownerId: Option<String>, ownerName: Option<String>, nodeName: Option<String>) {
    // Name the value when the name says something — a `name` option or a store key (#3675). The constructors'
    // defaults ("signal", "computed") would only restate what "reactive value" already says.
    let named = nodeName.as_deref().is_some_and(|n| n != "signal" && n != "computed");
    let value = format!(
        "[STRICT_READ_UNTRACKED] Reactive value{} read ",
        if named { format!(" \"{}\"", nodeName.as_deref().unwrap()) } else { String::new() }
    );
    let message = if strictReadLabel == EVENT_HANDLER_READ {
        // #1742: the read is tracked (the element re-mounts when it changes), but a handler is bound once: the
        // repair is to read inside it.
        value + &format!("in {strictReadLabel}. Event handlers are not reactive: read the value inside the handler function instead.")
    } else {
        value + &format!("directly in {strictReadLabel} will not update. Move it into a tracking scope (JSX, a memo, or an effect's compute function).")
    };
    reportDiagnosticEntry(&emitDiagnostic_(
        DiagnosticEvent::new("STRICT_READ_UNTRACKED", "strict-read", "warn", &message)
            .data(&[("strictRead", Value::with_eq(strictReadLabel.to_string()))])
            .fields(ownerId, ownerName, nodeName),
    ));
}

port::thread_local! {
    /// `owner._signals`: the signals (and stores) created under each owner, in order (dev-tier)
    static signalsOf: WeakMap<N, Array<Value>> = WeakMap::new();
}

/// Stamps a signal with its creating owner so `ownerPath` can locate signal subjects (observe tier; the dev feature
/// includes it), and keeps the per-owner `_signals` list and calls the devtools `onGraph` hook (dev tier). `value`:
/// a signal node (`Value::with_eq(node)`) or a store.
pub fn registerGraph(value: &Value, owner: Option<N>) {
    // (a store's `_owner` is the store package's: not ported)
    if value.is::<N>() { value.get::<N>()._owner.set(owner.clone()) }
    if cfg!(feature = "dev") {
        if let Some(o) = &owner {
            let list = match signalsOf.with(|m| m.get(o)) {
                Some(l) => l,
                None => { let l = Array::new(); signalsOf.with(|m| m.set(o.clone(), l.clone())); l }
            };
            list.push(value.clone());
        }
        if let Some(h) = hooks().onGraph.get() { h(value, owner.as_ref()) }
    }
}

/// `(node as any)._signals = undefined`
pub fn clearSignals(node: &N) { signalsOf.with(|m| m.delete(node)); }

// OBSERVE: `liveRoots`, `rootRefs`, `rootReaper`, `registerRoot`, `unregisterRoot`, `liveRootOwners` — the live
// top-level roots, held weakly, for the attribution engine's `graphSize()` walk.

// ---- Graph traversal helpers

pub fn getChildren(owner: &N) -> Array<N> {
    let children = Array::new();
    let mut child = owner._firstChild.get();
    while let Some(c) = child {
        children.push(c.clone());
        child = c._nextSibling.get();
    }
    children
}

/// a copy of the owner's list
pub fn getSignals(owner: &N) -> Array<Value> {
    let out = Array::new();
    if let Some(l) = signalsOf.with(|m| m.get(owner)) { l.for_each(|v| out.push(v)) }
    out
}

pub fn getParent(owner: &N) -> Option<N> { owner._parent.get() }

pub fn getSources(computation: &N) -> Array<N> {
    let sources = Array::new();
    let mut link: Option<L> = computation._deps.get();
    while let Some(l) = link {
        sources.push(l._dep.clone());
        link = l._nextDep.get();
    }
    sources
}

pub fn getObservers(node: &N) -> Array<N> {
    let observers = Array::new();
    let mut link: Option<L> = node._subs.get();
    while let Some(l) = link {
        observers.push(l._sub.clone());
        link = l._nextSub.get();
    }
    observers
}

port::thread_local! {
    /// Graph-size warnings are once per node, re-warning only when the count has grown by GRAPH_SIZE_WARN_EVERY since
    /// the last one — off-node, so no node carries a bookkeeping field for it.
    static graphSizeWarnedAt: WeakMap<N, f64> = WeakMap::new();
}

fn shouldWarnGraphSize(node: &N, count: u32) -> bool {
    let last = graphSizeWarnedAt.with(|m| m.get(node));
    if let Some(last) = last { if (count as f64) < last + GRAPH_SIZE_WARN_EVERY as f64 { return false } }
    graphSizeWarnedAt.with(|m| m.set(node.clone(), count as f64));
    true
}

/// `FanOutWrite`: the root invalidation a HUGE_FAN_OUT finding was priced on, when the attribution engine reports it:
/// `"write"`, `"refresh"` or `"async"`. The core's own check reports none.
pub type FanOutWrite = &'static str;

/// Observe-tier: a committed change on `node` is about to re-run `count` subscribers. Fires from GRAPH_SIZE_WARN_AT
/// up; once per node, re-warning only once the count has grown by GRAPH_SIZE_WARN_EVERY.
pub fn noteFanOut(node: &N, count: u32, write: Option<FanOutWrite>) {
    if !shouldWarnGraphSize(node, count) { return }
    let name = node._name.get().to_option();
    let message = format!(
        "[HUGE_FAN_OUT] {} changed with {count} subscribers — every one re-runs this flush. If many independent computations read the same value (for example every row of a list comparing against one selected id), prefer a per-key store or projection so only the items whose result flipped update.",
        match name.as_deref().filter(|n| !n.is_empty()) { Some(n) => format!("Signal \"{n}\""), None => "A signal".into() }
    );
    let count_v = Value::with_eq(count as f64);
    let data: Vec<(&str, Value)> = match write { None => vec![("count", count_v)], Some(w) => vec![("count", count_v), ("write", Value::with_eq(w.to_string()))] };
    reportDiagnosticEntry(&emitDiagnosticEvent(
        DiagnosticEvent::new("HUGE_FAN_OUT", "graph", "warn", &message)
            .fields(node.id.get().to_option(), name.clone(), name)
            .data(&data),
        Some(node.clone()),
    ));
}

/// Observe-tier: a recompute pass of `node` tracked `count` distinct sources. Fires from GRAPH_SIZE_WARN_AT up.
pub fn noteFanIn(node: &N, count: u32) {
    if !shouldWarnGraphSize(node, count) { return }
    let name = node._name.get().to_option();
    let message = format!(
        "[HUGE_FAN_IN] {} tracked {count} sources. It will re-run when any of them change. Narrow the read or split the derivation so each computation tracks only what it needs.",
        match name.as_deref().filter(|n| !n.is_empty()) { Some(n) => format!("Computation \"{n}\""), None => "A computation".into() }
    );
    reportDiagnosticEntry(&emitDiagnosticEvent(
        DiagnosticEvent::new("HUGE_FAN_IN", "graph", "warn", &message)
            .fields(node.id.get().to_option(), name.clone(), name)
            .data(&[("count", Value::with_eq(count as f64))]),
        Some(node.clone()),
    ));
}

// ---- UNTRACKED_READ_AFTER_AWAIT
//
// Dev-only: attribute reads that run after an `await` inside an async compute. JS has no async context, so the
// TypeScript consumes a native-promise flight through a uniquely named async function (`__solidAsyncCompute_<id>`)
// and finds that frame on V8's async stack trace at each read. Engines without async frames are left alone and never
// warn — which is what this port is: port has neither a named async frame to consume a flight through nor V8 call
// sites to read (`attributedFlight` answers 0), so `watchAsyncTail` leaves every flight alone and `asyncTailFlights`
// stays 0. The registry and the check are ported as written, for when port grows both.
port::thread_local! {
    /// async computes whose flight a `__solidAsyncCompute_<id>` frame consumes (`watchAsyncTail`)
    pub static asyncTailFlights: Cell<u32> = const { Cell::new(0) };
    /// (`WeakRef`s in the TypeScript: port has no weak references, so an entry holds both until swept)
    static tailFlights: Map<f64, Obj<TailFlight>> = Map::new();
    static warnedTailReads: WeakMap<N, WeakMap<N, Set<Value>>> = WeakMap::new();
    /// `warnedTailReads` for store holders (a root target)
    static warnedTailStoreReads: WeakMap<N, WeakMap<Obj<crate::store::target::StoreTarget>, Set<Value>>> = WeakMap::new();
    static tailFlightId: Cell<u32> = const { Cell::new(0) };
    // Sweeping only when the registry doubles keeps registration O(1) amortized.
    static nextTailSweep: Cell<usize> = const { Cell::new(64) };
    static windowFlight: Cell<Option<u32>> = const { Cell::new(None) };
    static disposalHealQueued: Cell<bool> = const { Cell::new(false) };
}
pub struct TailFlight { pub el: N, pub flight: Flight }

/// The flight `el`'s compute returned, as `handleAsync` consumes it. Left alone here (see above): a flight the
/// TypeScript would not wrap either (a non-native thenable) is returned as it is.
pub fn watchAsyncTail(_el: &N, flight: &port::Promise<Value>) -> port::Promise<Value> {
    // (`if (!(flight instanceof Promise) || flight.constructor !== Promise) return flight;` — and with no named async
    // frame to consume it through, every flight is such a one.)
    flight.clone()
}

/// `holder` of `checkPostAwaitRead`: the node read, or a store's root target (one report per store per computation)
#[derive(Clone, Copy)]
pub enum PostAwaitHolder<'a> { Node(&'a N), Store(&'a Obj<crate::store::target::StoreTarget>) }

/// `dep` is the node a tracked read would have linked (`None` when a store key was never tracked); `holder`/`key`
/// identify the read for once-only reporting.
pub fn checkPostAwaitRead(dep: Option<&N>, holder: PostAwaitHolder<'_>, key: Option<Value>, nodeName: Option<String>, throwsPending: bool) {
    // Continuations resume with no owner; mount, flush, and effect reads always have one.
    if context.get().is_some() { return }
    // Code Solid itself runs synchronously on the continuation's stack also has no owner: effect callbacks, cleanups,
    // and an action's body. Their reads are imperative by design.
    if callbackDepth.get() != 0 { return }
    if disposalDepth.get() != 0 {
        // Teardown is synchronous, so a depth still raised on the next microtask was left behind by a throw that
        // escaped it. Clear it then, or every later check would stay silent.
        if !disposalHealQueued.get() {
            disposalHealQueued.set(true);
            queue_microtask(healDisposalDepth);
        }
        return;
    }
    // One capture per microtask window answers "no flight on the stack" for every read until the queue turns; a
    // positive answer is never reused (one drain resumes every sibling continuation whose promise settled).
    let mut id = windowFlight.get();
    match id {
        None => {
            let f = attributedFlight();
            windowFlight.set(Some(f));
            id = Some(f);
            queue_microtask(resetWindowFlight);
        }
        Some(0) => {}
        Some(_) => id = Some(attributedFlight()),
    }
    let id = id.unwrap();
    if id == 0 { return }
    let entry = tailFlights.with(|m| m.get(&(id as f64)));
    let el = entry.as_ref().map(|e| e.el.clone());
    // A never-resolved pending read throws, and async.ts reports it on rejection. A refetching source serves its old
    // value instead, so that read still warns.
    let Some(el) = el else { return };
    if throwsPending || dep.is_some_and(|d| d.same(&el)) { return }
    let flight = &entry.as_ref().unwrap().flight;
    if !el._x.get().and_then(|x| x._inFlight.get()).is_some_and(|f| f.same(flight)) { return }
    if let Some(dep) = dep {
        let mut d = el._deps.get();
        while let Some(l) = d {
            if l._dep.same(dep) { return }
            d = l._nextDep.get();
        }
    }
    let keys = match holder {
        PostAwaitHolder::Node(holder) => {
            let byHolder = match warnedTailReads.with(|m| m.get(&el)) {
                Some(b) => b,
                None => { let b = WeakMap::new(); warnedTailReads.with(|m| m.set(el.clone(), b.clone())); b }
            };
            match byHolder.get(holder) {
                Some(k) => k,
                None => { let k = Set::new(); byHolder.set(holder.clone(), k.clone()); k }
            }
        }
        PostAwaitHolder::Store(holder) => {
            let byHolder = match warnedTailStoreReads.with(|m| m.get(&el)) {
                Some(b) => b,
                None => { let b = WeakMap::new(); warnedTailStoreReads.with(|m| m.set(el.clone(), b.clone())); b }
            };
            match byHolder.get(holder) {
                Some(k) => k,
                None => { let k = Set::new(); byHolder.set(holder.clone(), k.clone()); k }
            }
        }
    };
    let key = key.unwrap_or_else(Value::undefined);
    if keys.has(&key) { return }
    keys.add(key);
    let message = format!(
        "[UNTRACKED_READ_AFTER_AWAIT] {} was first read after an `await` in an async computation, so it is not a dependency: the computation will not re-run when it changes. Read it before the first `await`, or wrap the read in untrack() if a one-time value is intended.",
        match nodeName.as_deref().filter(|n| !n.is_empty()) { Some(n) => format!("\"{n}\""), None => "A reactive value".into() }
    );
    reportDiagnosticEntry(&emitDiagnosticEvent(
        DiagnosticEvent::new("UNTRACKED_READ_AFTER_AWAIT", "async", "warn", &message).fields(el.id.get().to_option(), el._name.get().to_option(), nodeName),
        Some(el.clone()),
    ));
}

// ---- CAUGHT_REACTIVE_READ (D-42 / S-47)
//
// A reactive read's throw — `NotReadyError` or a source's error — is addressed to the graph, not to the code around
// the read. The detectable half: a pass whose `_fn` RETURNED after a read threw into it — the catch ran and
// swallowed. `read()`'s throw sites record the throw against the running pass (`noteThrownRead`); `recompute` clears
// the slot at the pass's head (`clearThrownRead`) and inspects it when `_fn` returns (`checkCaughtRead`). A body that
// returned a FLIGHT is judged when the flight settles instead (`caughtReadFlightSettled`). The runtime's own
// sanctioned catches forget the slot (`forgetThrownRead`) before completing. Module-level: no node field.

pub struct ThrownRead {
    pub error: Option<Thrown>,
    pub source: N,
    /// The flight whose settle judges this record, else `None`.
    pub flight: Slot<Option<Flight>>,
}
port::thread_local! {
    static thrownReads: WeakMap<N, Obj<ThrownRead>> = WeakMap::new();
    static caughtReadReported: WeakSet<N> = WeakSet::new();
}

/// The pass a read's throw lands in: `context`, through a root to the computed that created it (as `read()` resolves
/// `c`). `untrack` does not null it: an untracked read inside a pass still throws into that pass.
fn runningPass() -> Option<N> {
    let c = context.get();
    match &c { Some(r) if r._root.get() => r._parentComputed.get(), _ => c }
}

/// A reactive read threw `error` (NotReady or `source`'s error) into the running pass. Called at `read()`'s throw
/// sites, dev only.
pub fn noteThrownRead(source: &N, error: Option<Thrown>) {
    if let Some(c) = runningPass() {
        thrownReads.with(|m| m.set(c, Obj::new(ThrownRead { error, source: source.clone(), flight: Slot::new(None) })));
    }
}

/// The runtime's own catch swallowed (or re-routed) the last throw into the running pass: it is the mechanism, not a
/// user catch. Dev only. @internal Also solid-js's (its hydration trace).
pub fn forgetThrownRead() {
    if !cfg!(feature = "dev") { return }
    if let Some(c) = runningPass() { thrownReads.with(|m| m.delete(&c)); }
}

/// The head of `el`'s pass: whatever an earlier pass left is not this one's.
pub fn clearThrownRead(el: &N) { thrownReads.with(|m| m.delete(el)); }

/// Flight shape, as `handleAsync` probes it (a thenable or an async iterable: `Flight` here).
fn isFlight(result: &Value) -> bool { result.is::<Flight>() }

/// `el`'s `_fn` returned `result`. A throw still recorded against the pass was caught inside the body — unless
/// `result` is the flight the body became: then the flight's settle judges it. Called before `handleAsync` sees the
/// result.
pub fn checkCaughtRead(el: &N, result: &Value) {
    let Some(thrown) = thrownReads.with(|m| m.get(el)) else { return };
    if thrown.flight.with(|f| f.is_none()) && isFlight(result) {
        thrown.flight.set(Some(result.get::<Flight>()));
        return;
    }
    if thrown.flight.with(|f| f.is_some()) { return }
    thrownReads.with(|m| m.delete(el));
    reportCaughtRead(el, &thrown);
}

/// The flight `el`'s body became settled (the caller has checked it is still `el`'s registered flight). `landed`: a
/// value — the body swallowed the read's throw and answered. A rejection is the throw continuing: forgotten. A record
/// never pinned is this flight's too.
pub fn caughtReadFlightSettled(el: &N, flight: &Flight, landed: bool) {
    let Some(thrown) = thrownReads.with(|m| m.get(el)) else { return };
    if thrown.flight.with(|f| f.as_ref().is_some_and(|f| !f.same(flight))) { return }
    thrownReads.with(|m| m.delete(el));
    if landed { reportCaughtRead(el, &thrown) }
}

fn reportCaughtRead(el: &N, thrown: &ThrownRead) {
    if caughtReadReported.with(|s| s.has(el)) { return }
    caughtReadReported.with(|s| s.add(el.clone()));
    let ownerName = el._name.get().to_option();
    let nodeName = thrown.source._name.get().to_option();
    let owner = match ownerName.as_deref().filter(|n| !n.is_empty()) { Some(n) => format!("\"{n}\""), None => "A computation".into() };
    let source = match nodeName.as_deref().filter(|n| !n.is_empty()) { Some(n) => format!("\"{n}\""), None => "a reactive value".into() };
    let message = if thrown.error.as_ref().is_some_and(|e| e.is::<NotReadyError>()) {
        format!(concat!(
            "[CAUGHT_REACTIVE_READ] {} caught the not-ready throw of {} and completed with a value. ",
            "A reactive read is not an await: the throw is how the read suspends to a <Loading> boundary or holds the change, ",
            "and when the source changes later this computation is marked pending and not re-run, so the catch will not fire again. ",
            "Branch on readiness with isPending(), show ahead with latest(), or let the read suspend."), owner, source)
    } else {
        format!(concat!(
            "[CAUGHT_REACTIVE_READ] {} caught the error of {} and completed with a value. ",
            "An error is the source's status, not a throw this computation owns: the computation is errored with it regardless, ",
            "and today's runtime may complete with the caught value until the source is retried, ",
            "when the error reaches <Errored> (or halts) and the catch does not fire again. ",
            "Handle errors with <Errored> or createEffect's error option."), owner, source)
    };
    reportDiagnosticEntry(&emitDiagnosticEvent(
        DiagnosticEvent::new("CAUGHT_REACTIVE_READ", "async", "warn", &message).fields(el.id.get().to_option(), ownerName, nodeName),
        Some(el.clone()),
    ));
}

fn sweepTailFlights() {
    let dead: Array<f64> = Array::new();
    tailFlights.with(|m| m.for_each(|id, t| {
        if !t.el._x.get().and_then(|x| x._inFlight.get()).is_some_and(|f| f.same(&t.flight)) { dead.push(id) }
    }));
    dead.for_each(|id| {
        tailFlights.with(|m| m.delete(&id));
        asyncTailFlights.set(asyncTailFlights.get() - 1);
    });
    nextTailSweep.set(64.max(tailFlights.with(|m| m.size()) * 2));
}

fn resetWindowFlight() { windowFlight.set(None) }

fn healDisposalDepth() {
    disposalHealQueued.set(false);
    if disposalDepth.get() != 0 { resetDisposalDepth() }
}

/// The innermost tail flight on the async stack, or 0. The TypeScript reads V8 call sites (`Error.captureStackTrace`
/// with a `prepareStackTrace` that returns them) for a `__solidAsyncCompute_<id>` frame; with no call sites to read
/// (`!V8Error.captureStackTrace`) it answers 0, as here.
fn attributedFlight() -> u32 { 0 }

// ---- the call sites' shorthands (one per shape of `emitDiagnostic`/`reportDiagnostic` call)

/// `emitDiagnostic({ code, kind, severity, message })`, at the current `context`
pub fn emitDiagnostic(code: &str, kind: &str, severity: &str, message: &str) {
    emitDiagnostic_(DiagnosticEvent::new(code, kind, severity, message));
}
/// `reportDiagnostic(emitDiagnostic({ code, kind, severity, message }))`, at the current `context`
pub fn reportDiagnostic(code: &str, kind: &str, severity: &str, message: &str) {
    reportDiagnosticEntry(&emitDiagnostic_(DiagnosticEvent::new(code, kind, severity, message)));
}
/// `DEV.hooks.onOwner?.(owner)`
pub fn onOwner(owner: &N) -> R<()> {
    match hooks().onOwner.get() { Some(h) => h(owner), None => Ok(()) }
}
/// `DEV.hooks.onRead?.(node)`
pub fn onRead(node: &N) -> R<()> {
    match hooks().onRead.get() { Some(h) => h(node), None => Ok(()) }
}
/// `DEV.hooks.onRead = watch || undefined`
pub fn setOnRead(watch: Option<Func<dyn Fn(&N)>>) {
    hooks().onRead.set(watch.map(|w| Func::from_rc(Rc::new(move |n: &N| { w(n); Ok(()) }) as Rc<dyn Fn(&N) -> R<()>>)))
}
/// `DEV.hooks.onUpdate?.()`
pub fn onUpdate() -> R<()> {
    match hooks().onUpdate.get() { Some(h) => h(), None => Ok(()) }
}
/// `DEV.hooks.onStoreNodeUpdate?.(state, property, value, prev)`
pub fn onStoreNodeUpdate(state: &Value, property: &Value, value: &Value, prev: &Value) -> R<()> {
    match hooks().onStoreNodeUpdate.get() { Some(h) => h(state, property, value, prev), None => Ok(()) }
}
/// `locationLines(emitDiagnostic({ code, kind, severity, message }, subject))`: emits and returns the location lines
/// (`subject`: `None` is `undefined`, the default `context`)
pub fn emitDiagnosticLines(code: &str, kind: &str, severity: &str, message: &str, subject: Option<&N>) -> String {
    let subject = match subject { Some(s) => Some(s.clone()), None => context.get() };
    locationLines(&emitDiagnosticEvent(DiagnosticEvent::new(code, kind, severity, message), subject))
}
/// `reportDiagnostic(emitDiagnostic({ code, kind, severity, message, ownerId, ownerName }, subject))`
pub fn reportDiagnosticAt(code: &str, kind: &str, severity: &str, message: &str, subject: &N) {
    reportDiagnosticEntry(&emitDiagnosticEvent(
        DiagnosticEvent::new(code, kind, severity, message).fields(subject.id.get().to_option(), subject._name.get().to_option(), None),
        Some(subject.clone()),
    ));
}
/// `emitDiagnostic({ code, kind, severity, message, ownerId: owner.id, ownerName: owner._name })`, at the current
/// `context`
pub fn emitDiagnosticAt(code: &str, kind: &str, severity: &str, message: &str, owner: &N) {
    emitDiagnostic_(DiagnosticEvent::new(code, kind, severity, message).fields(owner.id.get().to_option(), owner._name.get().to_option(), None));
}
/// `reportDiagnostic(emitDiagnostic({ code, kind, severity, message, nodeName, data }, subject))` (boundaries.ts;
/// `subject`: `None` is `undefined`, the default `context`)
pub fn reportDiagnosticData(code: &str, kind: &str, severity: &str, message: &str, nodeName: Option<String>, data: &[(&str, Option<String>)], subject: Option<&N>) {
    let data: Vec<(&str, Value)> = data.iter().map(|(k, v)| (*k, v.clone().map_or_else(Value::undefined, Value::with_eq))).collect();
    let subject = match subject { Some(s) => Some(s.clone()), None => context.get() };
    reportDiagnosticEntry(&emitDiagnosticEvent(DiagnosticEvent::new(code, kind, severity, message).fields(None, None, nodeName).data(&data), subject));
}

// ---- what the cycle collector follows (natively)
#[cfg(not(limonite))]
mod trace {
    use super::*;
    use gcmodule::Tracer;
    impl Trace for DevHooks { fn is_type_tracked() -> bool { false } }
    impl Trace for DiagnosticEvent { fn is_type_tracked() -> bool { false } }
    impl Trace for DiagnosticCapture {
        fn trace(&self, t: &mut Tracer) { self.events.trace(t) }
        fn is_type_tracked() -> bool { true }
    }
    impl Trace for ThrownRead {
        fn trace(&self, t: &mut Tracer) { self.source.trace(t) }
        fn is_type_tracked() -> bool { true }
    }
    impl Trace for TailFlight {
        fn trace(&self, t: &mut Tracer) { self.el.trace(t) }
        fn is_type_tracked() -> bool { true }
    }
}
