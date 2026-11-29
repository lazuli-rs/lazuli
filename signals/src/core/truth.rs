//! Port of `src/core/truth.ts`: truth reads (`until`, `refresh`; CONFIG_AUTHORITATIVE) over lane nodes, and the two
//! views of a lane node every reader is served from. Side-effect free and apart from lanes.rs, reached through
//! `laneRead` once something installs lanes.
//! `unknown` results that may be NOT_PENDING are `Option<Value>` (`None`: NOT_PENDING).
#![allow(dead_code)]
use super::constants::*;
use super::error::NotReadyError;
use super::heap::enqueueSub;
use super::scheduler::Transaction;
use super::types::N;
use super::R;
use port::{Obj, Thrown, Value, WeakMap};

port::thread_local! {
    /// A guess its lane has not revealed yet (F-6): moves to `_value` at the reveal (lanes.ts `reveal`).
    pub static covers: WeakMap<N, Value> = WeakMap::new();
}

/// A lane node's latest value: a guess's unrevealed value, else the one on screen; a derivation's staging, else
/// what the screen shows; NOT_PENDING for a node with neither (D-22).
pub fn latestOf(el: &N) -> Option<Value> {
    if (el._config.get() & CONFIG_GUESS) != 0 {
        return Some(covers.with(|c| c.get(el)).unwrap_or_else(|| el._value.get()));
    }
    match el._pendingValue.get() {
        Some(p) => Some(p),
        None if (el._statusFlags.get() & STATUS_UNINITIALIZED) != 0 => None,
        None => Some(el._value.get()),
    }
}
/// What a guess shows over: the screen's value until its reveal, the hold's pending value after (F-11).
pub fn covered(n: &N) -> Option<Value> {
    if n._x.get().is_some_and(|x| x._shown.get()) { n._pendingValue.get() } else { Some(n._value.get()) }
}
/// What the guess's hold will commit: a truth landed beneath it, else the value it reverts to (F-11, D-34).
pub fn underOf(n: &N) -> Option<Value> {
    match n._pendingValue.get() { Some(p) => Some(p), None => covered(n) }
}
/// A truth has landed beneath a guess since it was made (D-34): its pending value is that truth, not the value it
/// reverts to.
pub fn landed(n: &N) -> bool {
    n._pendingValue.with(|p| p.is_some()) && !n._x.get().is_some_and(|x| x._revert.get())
}
/// Truth readers (`until`, `refresh`; CONFIG_AUTHORITATIVE), installed on GlobalQueue by the first one. A truth
/// reader's read of a lane node: the lane's value when it is the truth (#3943), else the truth beneath a guess.
pub fn truthRead(el: &N) -> R<Option<Value>> {
    if truth(el)? { return Ok(latestOf(el)) }
    if (el._config.get() & CONFIG_GUESS) == 0 { return Err(Thrown::traced(NotReadyError::new(None))) }
    Ok(underOf(el))
}
/// A guess confirmed: its lane's truth readers re-read, of the lane's derivations too (#3943).
pub fn truthConfirmed(l: &Obj<Transaction>) {
    let mut i = 0;
    while i < l._nodes.len() {
        if let Some(n) = l._nodes.get(i) {
            let mut s = n._subs.get();
            while let Some(link) = s {
                if (link._sub._config.get() & CONFIG_AUTHORITATIVE) != 0 { enqueueSub(&link._sub) }
                s = link._nextSub.get();
            }
        }
        i += 1;
    }
}
/// A lane node's value is the truth when every guess beneath it is confirmed (its source landed a value equal to
/// the guess beneath it) and nothing beneath it is held in a transaction: same inputs, same value.
fn truth(n: &N) -> R<bool> {
    if (n._config.get() & CONFIG_GUESS) != 0 {
        if !landed(n) { return Ok(false) }
        return match n._equals.get() {
            None => Ok(false),
            Some(eq) => eq(&latestOf(n).unwrap_or_else(Value::undefined), &n._pendingValue.get().unwrap_or_else(Value::undefined)),
        };
    }
    if (n._config.get() & CONFIG_OVERRIDE) != 0 {
        let mut d = n._deps.get();
        while let Some(l) = d {
            if !truth(&l._dep)? { return Ok(false) }
            d = l._nextDep.get();
        }
        return Ok(true);
    }
    Ok(n._pendingValue.with(|p| p.is_none()))
}
