//! Port of `src/from.ts`: `from`, a push source (callback subscription, Observable, AsyncIterable) as an
//! AsyncIterable a computation can return or `for await` over:
//!
//! ```text
//! const value = createMemo(() => from(source));
//! ```
//!
//! A subscription keeps the latest value: values that arrive between pulls coalesce. An AsyncIterable streams
//! through unchanged. Either way the source opens when the result is iterated and closes on return(), on supersede
//! (the owning computation re-runs) and on owner disposal, whichever comes first.
//!
//! The JS source shapes are told apart by `typeof` and property tests; here they are the variants of [`FromSource`]
//! (the JS bindings make the test). The result is an `AsyncIterable` (core/async.rs): a computation returns it as
//! `Value::new(Flight::Iterable(from(source)?))`.
use crate::core::constants::CONFIG_CHILDREN_FORBIDDEN;
use crate::core::owner::{cleanup, getOwner};
use crate::core::r#async::{onSupersede, AsyncIterable, AsyncIterator, IterResult, IterStep};
use crate::core::types::{disposable, Disposable};
use crate::core::R;
use port::{queue_microtask, Func, Map, Next, Promise, Resolvers, Slot, Thrown, TypeError, Value};
use std::cell::Cell;
use std::rc::Rc;

/// `next(value: T): void` of an observer
pub type NextFn = Func<dyn Fn(Value)>;
/// `error(err: unknown): void`
pub type ErrorFn = Func<dyn Fn(Thrown)>;
/// `complete(): void`
pub type CompleteFn = Func<dyn Fn()>;

/// `FromObserver<T>`: the observer a `subscribe` call receives
#[derive(Clone)]
pub struct FromObserver {
    pub next: NextFn,
    pub error: ErrorFn,
    pub complete: CompleteFn,
}

/// `Teardown = (() => void) | { unsubscribe(): void } | void`
#[derive(Clone)]
pub enum Teardown {
    /// `void`
    None,
    /// `() => void`
    Fn(Disposable),
    /// `{ unsubscribe(): void }`: its `unsubscribe` method
    Unsubscribe(Disposable),
}

/// `(next, error, complete) => Teardown`
pub type SubscribeFn = Func<dyn Fn(NextFn, ErrorFn, CompleteFn) -> R<Teardown>>;
/// `{ subscribe(observer: FromObserver<T>): Teardown }`: its `subscribe` method
pub type ObservableSubscribe = Func<dyn Fn(FromObserver) -> R<Teardown>>;

/// `FromSource<T>`: anything `from` accepts. (JS tells the shapes apart on the value; the variants are those tests.)
#[derive(Clone)]
pub enum FromSource {
    /// `typeof source === "function"`: a subscribe function, `(next, error, complete) => unsubscribe`
    Subscribe(SubscribeFn),
    /// an object with `subscribe(observer)` (RxJS and TC39 Observables)
    Observable(ObservableSubscribe),
    /// an object with `[Symbol.observable]()` / `["@@observable"]()` (interop): the method, called by `from`; `None`
    /// when what it returns has no `subscribe` method
    Interop(Func<dyn Fn() -> R<Option<ObservableSubscribe>>>),
    /// an `AsyncIterable` (`[Symbol.asyncIterator]`)
    Iterable(AsyncIterable),
    /// anything else: `from()` throws a `TypeError`
    Other(Value),
}

fn toSubscribe(source: &FromSource) -> R<Option<SubscribeFn>> {
    // TC39 / RxJS interop: `Symbol.observable` (or "@@observable") returns the observable. (Read per call, not at
    // module scope, so the module stays side-effect free.)
    let obs = match source {
        FromSource::Subscribe(f) => return Ok(Some(f.clone())),
        FromSource::Interop(interop) => interop()?,
        FromSource::Observable(subscribe) => Some(subscribe.clone()),
        FromSource::Iterable(_) | FromSource::Other(_) => None,
    };
    if let Some(subscribe) = obs {
        return Ok(Some(Func::from_rc(Rc::new(move |next: NextFn, error: ErrorFn, complete: CompleteFn| {
            subscribe(FromObserver { next, error, complete })
        }))));
    }
    Ok(None)
}

/// `DONE = { value: undefined, done: true }`
fn DONE() -> IterResult { IterResult { value: Value::undefined(), done: true } }

/// Ties an iterator's `finish` to the computation iterating it. Solid reaches an iterator's return() only when the
/// compute returns the iterable directly. Inside an async generator the generator's own return() is queued behind
/// its pending `await`, and owner cleanups wait for the replacing pass to commit, so close on supersede, with owner
/// disposal as the backstop. No owner (an async compute iterating it after its first `await`, or plain iteration):
/// no registration and no diagnostic, so only return() closes it. Scopes that forbid cleanups rely on supersede and
/// return().
fn bindToOwner(finish: Disposable) {
    let Some(owner) = getOwner() else { return };
    onSupersede(finish.clone());
    if owner._config.get() & CONFIG_CHILDREN_FORBIDDEN == 0 { cleanup(finish, Some(owner)); }
}

/// An AsyncIterable as a stream bound to the iterating computation: every value passes through (no coalescing).
/// `finish` calls the inner return() once and settles pending pulls as done, so a `for await` over it exits as soon
/// as the computation re-runs — even when the inner iterator is an async generator whose own return() the language
/// queues behind its pending `await`.
fn wrapIterable(source: AsyncIterable) -> AsyncIterable {
    Func::from_rc(Rc::new(move || -> R<AsyncIterator> {
        let it = source()?;
        let closed = Rc::new(Cell::new(false));
        // `new Set<(r) => void>()`: the pending pulls' `resolve`s, keyed by an id (in insertion order, as a Set)
        let pending: Map<u32, Func<dyn Fn(IterResult)>> = Map::new();
        let ids = Rc::new(Cell::new(0u32));
        let finish: Rc<dyn Fn() -> IterResult> = {
            let (it, closed, pending) = (it.clone(), closed.clone(), pending.clone());
            Rc::new(move || {
                if closed.get() { return DONE() }
                closed.set(true);
                pending.for_each(|_, resolve| resolve(DONE()));
                pending.clear();
                // try { .. } catch {}
                if let Some(ret) = &it.r#return {
                    if let Ok(Some(returned)) = ret() {
                        let _ = returned.then(|r: IterResult| -> port::Out<IterResult> { Ok(Next::Value(r)) }, |_| Ok(Next::Value(DONE())));
                    }
                }
                DONE()
            })
        };
        { let finish = finish.clone(); bindToOwner(disposable(move || { finish(); Ok(()) })); }
        let next = {
            let (closed, pending) = (closed.clone(), pending.clone());
            Func::from_rc(Rc::new(move || -> R<IterStep> {
                if closed.get() { return Ok(IterStep::Later(Promise::resolve(DONE()))) }
                let step = (it.next)()?;
                // A bare result (the producer's buffered fast path) passes through.
                let IterStep::Later(step) = step else { return Ok(step) };
                let (promise, rs): (Promise<IterResult>, Resolvers<IterResult>) = Promise::with_resolvers();
                let id = ids.get();
                ids.set(id + 1);
                { let rs = rs.clone(); pending.set(id, Func::from_rc(Rc::new(move |r: IterResult| rs.resolve(r)))); }
                let (p1, p2, rs1, rs2) = (pending.clone(), pending.clone(), rs.clone(), rs);
                let _ = step.then(
                    move |r: IterResult| -> port::Out<()> { if p1.delete(&id) { rs1.resolve(r) } Ok(Next::Value(())) },
                    move |e: Thrown| -> port::Out<()> { if p2.delete(&id) { rs2.reject(e) } Ok(Next::Value(())) },
                );
                Ok(IterStep::Later(promise))
            }) as Rc<dyn Fn() -> R<IterStep>>)
        };
        let ret = Func::from_rc(Rc::new(move || Ok(Some(Promise::resolve(finish())))) as Rc<dyn Fn() -> R<Option<Promise<IterResult>>>>);
        Ok(AsyncIterator { next, r#return: Some(ret) })
    }))
}

fn toCleanup(t: Teardown) -> Disposable {
    match t {
        Teardown::Fn(f) => f,
        Teardown::Unsubscribe(unsubscribe) => disposable(move || unsubscribe()),
        Teardown::None => disposable(|| Ok(())),
    }
}

/// The state of one iteration of a subscription
#[derive(Default)]
struct Subscription {
    latest: Slot<Value>,
    has: Cell<bool>,
    done: Cell<bool>,
    failed: Cell<bool>,
    failure: Slot<Option<Thrown>>,
    /// `{ resolve, reject } | null`
    waiting: Slot<Option<Resolvers<IterResult>>>,
    unsubscribe: Slot<Option<Disposable>>,
    closed: Cell<bool>,
    queued: Cell<bool>,
}
impl Subscription {
    fn failure(&self) -> Thrown { self.failure.get().unwrap_or_else(|| Thrown::new(Value::undefined())) }
    fn close(&self) {
        if self.closed.get() { return }
        self.closed.set(true);
        self.done.set(true);
        let c = self.unsubscribe.take();
        // A throwing unsubscribe must not escape: at supersede this runs inside flush(), ahead of the replacing pass
        // (the returned-iterator path swallows it the same way).
        if let Some(c) = c { let _ = c(); }
    }
    fn settle(&self) {
        let Some(w) = self.waiting.get() else { return };
        if self.has.get() {
            self.waiting.set(None);
            self.has.set(false);
            w.resolve(IterResult { value: self.latest.get(), done: false });
        } else if self.failed.get() {
            self.waiting.set(None);
            self.failed.set(false);
            w.reject(self.failure());
        } else if self.done.get() {
            self.waiting.set(None);
            w.resolve(IterResult { value: Value::undefined(), done: true });
        }
    }
    /// Idempotent: return(), supersede and disposal may all reach it.
    fn finish(&self) -> IterResult {
        self.close();
        self.has.set(false);
        if let Some(w) = self.waiting.get() {
            self.waiting.set(None);
            w.resolve(DONE());
        }
        DONE()
    }
}

/// Converts a callback subscription, an Observable or an AsyncIterable into an AsyncIterable for a Solid
/// computation. A subscription keeps only the latest value, and a value the source emits during `subscribe` is
/// served without a loading frame; an AsyncIterable streams every value through. The source closes on supersede (the
/// owning computation re-running) and on owner disposal. Iterate the result or return it from a computation: its
/// `next()` returns an already-buffered value as a bare result (`IterStep::Ready`), not a promise.
///
/// ```text
/// const position = createMemo(() => from<Position>((next, error) => {
///   const id = navigator.geolocation.watchPosition(next, error);
///   return () => navigator.geolocation.clearWatch(id);
/// }));
/// ```
pub fn from(source: FromSource) -> R<AsyncIterable> {
    let subscribe = toSubscribe(&source)?;
    let Some(subscribe) = subscribe else {
        if let FromSource::Iterable(iterable) = source { return Ok(wrapIterable(iterable)) }
        return Err(Thrown::new(TypeError("from(): expected a subscribe function, an Observable or an AsyncIterable".into())));
    };
    Ok(Func::from_rc(Rc::new(move || -> R<AsyncIterator> {
        let s = Rc::new(Subscription::default());

        let teardown = {
            let (s1, s2, s3) = (s.clone(), s.clone(), s.clone());
            subscribe(
                Func::from_rc(Rc::new(move |value: Value| {
                    let s = &s1;
                    if s.done.get() { return }
                    s.latest.set(value);
                    s.has.set(true);
                    if s.waiting.with(|w| w.is_some()) && !s.queued.get() {
                        s.queued.set(true);
                        let s = s.clone();
                        queue_microtask(move || {
                            s.queued.set(false);
                            s.settle();
                        });
                    }
                })),
                Func::from_rc(Rc::new(move |err: Thrown| {
                    let s = &s2;
                    if s.done.get() { return }
                    s.failed.set(true);
                    s.failure.set(Some(err));
                    s.done.set(true);
                    s.settle();
                    s.close();
                })),
                Func::from_rc(Rc::new(move || {
                    let s = &s3;
                    if s.done.get() { return }
                    s.done.set(true);
                    s.settle();
                    s.close();
                })),
            )?
        };
        s.unsubscribe.set(Some(toCleanup(teardown)));
        // Completed or errored during subscribe: release what it just returned.
        if s.closed.get() {
            let c = s.unsubscribe.take();
            if let Some(c) = c { let _ = c(); }
        }

        { let s = s.clone(); bindToOwner(disposable(move || { s.finish(); Ok(()) })); }

        let next = {
            let s = s.clone();
            Func::from_rc(Rc::new(move || -> R<IterStep> {
                // A buffered value is returned as a bare result, not a promise: the iterator consumer lands it in the
                // same pass, so a source that emits during subscribe (BehaviorSubject-style) shows its value with no
                // loading frame. `for await` accepts either form.
                if s.has.get() {
                    s.has.set(false);
                    return Ok(IterStep::Ready(IterResult { value: s.latest.get(), done: false }));
                }
                if s.failed.get() {
                    s.failed.set(false);
                    return Ok(IterStep::Later(Promise::reject(s.failure())));
                }
                if s.done.get() { return Ok(IterStep::Later(Promise::resolve(IterResult { value: Value::undefined(), done: true }))) }
                let (promise, rs) = Promise::with_resolvers();
                s.waiting.set(Some(rs));
                Ok(IterStep::Later(promise))
            }) as Rc<dyn Fn() -> R<IterStep>>)
        };
        let ret = Func::from_rc(Rc::new(move || Ok(Some(Promise::resolve(s.finish())))) as Rc<dyn Fn() -> R<Option<Promise<IterResult>>>>);
        Ok(AsyncIterator { next, r#return: Some(ret) })
    })))
}
