//! Port of `src/core/action.ts`: `action`, the primitive for mutations whose writes span an async gap.
//!
//! The TS wraps a generator function (`function*` or `async function*`). Rust has no generators the port can use on
//! both targets, so the body is an [`ActionGenerator`]: resumed with a value (`next`) or a throw (`throw`), it returns a
//! step ([`GenStep`]: a `yield` or the `return`), or, for an async generator, a promise of one. A yielded thenable is a
//! `Value` holding `Flight::Promise` (async.rs), as a computation's is.
#![allow(non_snake_case, dead_code)]
use super::constants::CONFIG_CHILDREN_FORBIDDEN;
use super::core::{disposalDepth, enterCallback, exitCallback, inRefCallback};
use super::error::JsError;
use super::owner::getOwner;
use super::r#async::Flight;
use super::scheduler::{
    actionDepth, effectCallbackEvent, effectCallbackOwner, enterAction, exitAction, flush, inEffectCallback, joinFuture,
    newTransaction, nextQuestion, question, resolveTx, schedule, setEffectCallback, setQuestion, ANY_EVENT, Tx,
};
use super::{Global, R};
use port::{Func, Next, Promise, Resolvers, Thrown, Value};
use std::cell::Cell;
use std::rc::Rc;

const ACTION_CALLED_IN_OWNED_SCOPE_MESSAGE: &str = "[ACTION_CALLED_IN_OWNED_SCOPE] Calling an action inside an owned scope (component, computation) is not allowed. Call it from an event handler or another imperative scope.";

/// `IteratorResult<Y, R>` of the action's generator
#[derive(Clone)]
pub enum GenStep {
    /// `{ done: false, value }`: the body yielded
    Yield(Value),
    /// `{ done: true, value }`: the body returned
    Done(Value),
}

/// What resuming the generator gives
#[derive(Clone)]
pub enum GenResult {
    /// a `Generator`'s result
    Sync(GenStep),
    /// an `AsyncGenerator`'s: a promise of the result (rejected: the error escaped the body)
    Async(Promise<GenStep>),
}

/// `Generator<Y, R, any> | AsyncGenerator<Y, R, any>`: the running action body
pub trait ActionGenerator {
    /// `it.next(v)`; a throw is the body's
    fn next(&self, v: Value) -> R<GenResult>;
    /// `it.throw(e)`: the error thrown into the body at its `yield`
    fn throw(&self, e: Thrown) -> R<GenResult>;
}

/// A slice of the body runs in the action's transaction: the flush that carries its writes parks into it
/// (`joinFuture`, merging whatever the tick already joined: O1, an action that opens in a tick owns it; a second action
/// in the tick, or one called from the body, merges into the first). A resumed slice drains at once: the seam parks
/// what it wrote (the action holds the transaction open) or, the body having returned, lands it. A nested action
/// resuming synchronously inside the outer body does not drain: the outer step's own return does.
fn inTransaction<T>(t: &Tx, q: u32, f: impl FnOnce() -> R<T>) -> R<T> {
    // The slice and its flush ask this action's question (F-11): the guesses it writes and the flights it starts are
    // stamped with it.
    let prevQ = question.get();
    setQuestion(q);
    joinFuture(Some(t));
    let result = f()?;
    if actionDepth.get() == 0 { flush()? }
    setQuestion(prevQ);
    Ok(result)
}

/// One invocation of an action: its body, transaction, question and promise
struct Invocation {
    it: Rc<dyn ActionGenerator>,
    t: Tx,
    q: u32,
    res: Resolvers<Value>,
}

/// `done(v, e, failed)`: the transaction's hold on the body ends, and the promise settles
fn done(a: &Rc<Invocation>, v: Value, e: Option<Thrown>, failed: bool) {
    let t = resolveTx(&a.t);
    t._open.set(t._open.get() - 1);
    schedule();
    if failed { a.res.reject(e.unwrap_or_else(|| Thrown::new(Value::undefined()))) } else { a.res.resolve(v) }
}

/// How `step` resumes the body: `it.next(v)` or `it.throw(e)`
enum Resume { Next(Value), Throw(Thrown) }

/// `step(v, err)`: run the body's next slice
fn step(a: &Rc<Invocation>, resume: Resume) -> R<()> {
    // OBSERVE: `attrHooks.actionStepStart(it, genFn.name)`, outside the try.
    // The body is on the stack between these brackets: flush() is refused inside (FLUSH_IN_ACTION, scheduler.ts).
    enterAction();
    // Dev: the body's reads are imperative, not post-await reads of the continuation that invoked the action; and it
    // is an imperative scope of its own, not the effect callback it may have been called from (a root created in it
    // is deliberate: PRIMITIVE_IN_EFFECT_CALLBACK is off).
    let mut saved = None;
    if cfg!(feature = "dev") {
        enterCallback();
        saved = Some((inEffectCallback.get(), effectCallbackEvent.get(), effectCallbackOwner.get()));
        setEffectCallback(false, Some(ANY_EVENT()), None);
    }
    let restore = |saved: Option<(bool, Option<Value>, Option<super::types::N>)>| {
        if let Some((effectCallback, effectEvent, effectOwner)) = saved {
            exitCallback();
            setEffectCallback(effectCallback, effectEvent, effectOwner);
        }
    };
    let r = match resume { Resume::Throw(e) => a.it.throw(e), Resume::Next(v) => a.it.next(v) };
    let r = match r {
        Err(e) => {
            exitAction();
            restore(saved);
            // OBSERVE: `attrHooks.actionStepEnd(it)`
            done(a, Value::undefined(), Some(e), true);
            return Ok(());
        }
        Ok(r) => r,
    };
    exitAction();
    restore(saved);
    // OBSERVE: `attrHooks.actionStepEnd(it)`
    match r {
        // A rejected iterator result (async generators) means the error already escaped the generator body: it is
        // completed, and throwing back in would just reject again forever. Settle instead.
        GenResult::Async(p) => {
            let (a1, a2) = (a.clone(), a.clone());
            p.then(
                move |r| run(&a1, r).map(Next::Value),
                move |e| { done(&a2, Value::undefined(), Some(e), true); Ok(Next::Value(())) },
            );
            Ok(())
        }
        GenResult::Sync(r) => run(a, r),
    }
}

/// `run(r)`: the body yielded or returned
fn run(a: &Rc<Invocation>, r: GenStep) -> R<()> {
    let value = match r {
        GenStep::Done(v) => { done(a, v, None, false); return Ok(()) }
        GenStep::Yield(v) => v,
    };
    // Thenable assimilation (`await` semantics): the outcome is thrown back into the generator at the yield point.
    // The settled flag implements A+ 2.3.3.3.4.1. (In the TS a `then` getter or method can throw synchronously; a
    // `port::Promise` cannot.)
    let settled = Rc::new(Cell::new(false));
    if value.is::<Flight>() {
        if let Flight::Promise(p) = value.get::<Flight>() {
            let (a1, a2, s1, s2) = (a.clone(), a.clone(), settled.clone(), settled);
            p.then(
                move |v| {
                    if s1.get() { return Ok(Next::Value(())) }
                    s1.set(true);
                    inTransaction(&a1.t, a1.q, || step(&a1, Resume::Next(v))).map(Next::Value)
                },
                move |e| {
                    if s2.get() { return Ok(Next::Value(())) }
                    s2.set(true);
                    inTransaction(&a2.t, a2.q, || step(&a2, Resume::Throw(e))).map(Next::Value)
                },
            );
            return Ok(());
        }
    }
    inTransaction(&a.t, a.q, || step(a, Resume::Next(value)))
}

/// `action(genFn)`: each call of the returned function runs one invocation of the body as a single transaction that
/// holds every write between yields, and returns a promise of the body's return value (rejected if it throws).
/// `yield` is the transaction-safe suspension point: the action waits for a yielded promise and re-enters the
/// transaction before running the code after it; code after a plain `await` runs outside it. Guesses always revert
/// when the action settles. (Calling it inside an owned scope throws, in dev.)
pub fn action<A: 'static>(
    genFn: impl Fn(A) -> R<Rc<dyn ActionGenerator>> + 'static,
) -> Func<dyn Fn(A) -> R<Promise<Value>>> {
    let genFn = Rc::new(genFn);
    Func::from_rc(Rc::new(move |args: A| {
        // Invoking an action opens a transaction: like a write, it is invalid synchronously inside an owned scope.
        // Leaf imperative scopes (tracked effects, onSettled) stay legal, and so do cleanups during teardown (#4165).
        if cfg!(feature = "dev") {
            if let Some(owner) = getOwner() {
                if owner._config.get() & CONFIG_CHILDREN_FORBIDDEN == 0 && disposalDepth.get() == 0 && !inRefCallback() {
                    super::dev::emitDiagnostic("ACTION_CALLED_IN_OWNED_SCOPE", "write", "error", ACTION_CALLED_IN_OWNED_SCOPE_MESSAGE);
                    return Err(Thrown::new(JsError(ACTION_CALLED_IN_OWNED_SCOPE_MESSAGE.into())));
                }
            }
        }
        let genFn = genFn.clone();
        Ok(Promise::new(move |res: Resolvers<Value>| {
            // (A throw in the executor rejects the promise.)
            let it = match genFn(args) { Ok(it) => it, Err(e) => { res.reject(e); return } };
            // The action's transaction, held open until the body returns. The first slice's writes are carried by
            // the tick's scheduled flush.
            let t = newTransaction(false, None);
            t._open.set(1);
            t._acted.set(true);
            let q = nextQuestion();
            let a = Rc::new(Invocation { it, t, q, res });
            // The slice itself asks the action's question (its guesses are stamped at the write).
            joinFuture(Some(&a.t));
            let prevQ = question.get();
            setQuestion(q);
            // (A throw out of the first slice's machinery, not the body's, unwinds the executor: the promise rejects.)
            if let Err(e) = step(&a, Resume::Next(Value::undefined())) { a.res.reject(e); return }
            setQuestion(prevQ);
        }))
    }))
}
