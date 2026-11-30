//! `@solid-primitives/presence` 1.1.0 (`packages/presence/src/index.ts`): an element kept mounted through its exit
//! transition. Ported but for one option: `animations` (waiting on the element's own running CSS animations,
//! `getAnimations`) fails clearly, not yet ported; durations (`transitionDuration`, `enterDuration`, `exitDuration`)
//! work, as does ending a transition early with `done` (from the element's `transitionend`/`animationend`).
use crate::utils::INTERNAL_OPTIONS;
use lazuli::{dom, Value};
use lazuli_signals::core::core::untrack;
use lazuli_signals::core::types::WriteArg;
use lazuli_signals::core::R;
use lazuli_signals::signals::{createEffect, createMemo, createSignal, onFlush, Accessor, SignalOptions, SourceAccessor};
use port::Func;
use std::cell::RefCell;
use std::rc::Rc;

/// A duration in milliseconds, or a function giving one (`undefined`: 0)
pub type Duration = Option<Func<dyn Fn() -> R<f64>>>;
/// What `createPresence` takes
#[derive(Clone, Default)]
pub struct Options {
    /// both transitions' duration, unless `enterDuration` / `exitDuration` say otherwise
    pub transitionDuration: Duration,
    /// `Some` is `"enterDuration" in options` (its value may be `None`: undefined)
    pub enterDuration: Option<Duration>,
    pub exitDuration: Option<Duration>,
    /// start in the entering state even if the item is there from the start
    pub initialEnter: bool,
    /// wait on the element's running CSS animations (not ported yet: an error)
    pub animations: bool,
    pub element: Option<Accessor>,
}

/// What the presence of an element is, reactively
#[derive(Clone)]
pub struct PresenceResult {
    /// whether the element should be in the page (also while it exits)
    pub isMounted: Accessor,
    /// whether it has its entered look (from the frame after it mounts until it starts exiting)
    pub isVisible: Accessor,
    pub isAnimating: Accessor,
    pub isEntering: Accessor,
    pub isExiting: Accessor,
    /// `data-starting-style` / `data-ending-style`, for CSS to style the two moments
    pub attrs: Accessor,
    /// the element, for `animations` (a ref callback)
    pub r#ref: Value,
    /// ends the transition running now (an element's `transitionend` / `animationend` handler; `event` given: one
    /// bubbling from a descendant is ignored)
    pub done: Func<dyn Fn(Option<Value>) -> R<()>>,
    /// a `done` bound to the transition running now: a no-op once it is over
    pub bindDone: Func<dyn Fn() -> R<Func<dyn Fn(Option<Value>) -> R<()>>>>,
    /// (createPresence) the item last mounted
    pub mountedItem: Accessor,
}

fn b(v: &Value) -> bool { v.truthy() }
fn memo(f: impl Fn() -> R<Value> + 'static) -> R<SourceAccessor> { createMemo(Func::from_rc(Rc::new(move |_: Option<Value>| f())), None) }
fn num(n: f64) -> Value { Value::with_eq(n) }
fn duration(d: &Duration) -> R<f64> { match d { Some(f) => f(), None => Ok(0.0) } }
fn set(s: &lazuli_signals::signals::Setter, v: Value) -> R<()> { s(WriteArg::Value(v)).map(|_| ()) }

/// Animates the appearance of its children. (`createPresenceBase`, @internal there: to be combined with
/// `createPresence`)
pub fn createPresenceBase(source: Accessor, options: Options, onExited: Option<Func<dyn Fn() -> R<()>>>) -> R<PresenceResult> {
    if options.animations { return Err(port::Thrown::new(port::TypeError("@solid-primitives/presence: `animations` (waiting on an element's running CSS animations) isn't ported to Lazuli yet: give the transition's duration instead".into()))) }
    let exitDuration = options.exitDuration.clone().unwrap_or(options.transitionDuration.clone());
    let enterDuration = options.enterDuration.clone().unwrap_or(options.transitionDuration.clone());
    let refElement: Rc<RefCell<Value>> = Rc::new(RefCell::new(Value::undefined()));
    let re = refElement.clone();
    let r#ref = Value::function(Func::from_rc(Rc::new(move |_: &Value, args: &[Value]| { *re.borrow_mut() = args.first().cloned().unwrap_or_default(); Ok(Value::undefined()) })));

    let s = source.clone();
    let initialSource = b(&untrack(move || s(), None)?);
    let initialState = if options.initialEnter { false } else { initialSource };
    let s = source.clone();
    let generation = createMemo(Func::from_rc(Rc::new(move |previous: Option<Value>| {
        s()?;
        let p = previous.filter(|v| !v.is_undefined()).map(|v| v.to_number()).unwrap_or(-1.0);
        Ok(num(p + 1.0))
    })), None)?;
    let opts = INTERNAL_OPTIONS();
    let (exitedIn, setExitedIn) = createSignal(num(0.0), Some(&opts));
    let (visibleIn, setVisibleIn) = createSignal(num(if initialState { 0.0 } else { -1.0 }), Some(&opts));
    let (enteredIn, setEnteredIn) = createSignal(num(if initialState { 0.0 } else { -1.0 }), Some(&opts));
    let gen = |g: &SourceAccessor| -> R<f64> { Ok(g.get()?.to_number()) };

    let (s, e, g) = (source.clone(), exitedIn.clone(), generation.clone());
    let isMounted = memo(move || Ok(Value::with_eq(b(&s()?) || e.get()?.to_number() != gen(&g)?)))?;
    let (s, v, g) = (source.clone(), visibleIn.clone(), generation.clone());
    let isVisible = memo(move || Ok(Value::with_eq(b(&s()?) && v.get()?.to_number() == gen(&g)?)))?;
    let (s, en, g) = (source.clone(), enteredIn.clone(), generation.clone());
    let hasEntered = memo(move || Ok(Value::with_eq(b(&s()?) && en.get()?.to_number() == gen(&g)?)))?;
    let (m, s) = (isMounted.clone(), source.clone());
    let isExiting = memo(move || Ok(Value::with_eq(b(&m.get()?) && !b(&s()?))))?;
    let (s, h) = (source.clone(), hasEntered.clone());
    let isEntering = memo(move || Ok(Value::with_eq(b(&s()?) && !b(&h.get()?))))?;
    let (en2, ex2) = (isEntering.clone(), isExiting.clone());
    let isAnimating = memo(move || Ok(Value::with_eq(b(&en2.get()?) || b(&ex2.get()?))))?;

    // exiting: when the source turns off, the exit ends after its duration
    let (s, g) = (source.clone(), generation.clone());
    let (e, se, ox, xd) = (exitedIn.clone(), setExitedIn.clone(), onExited.clone(), exitDuration.clone());
    createEffect(
        Func::from_rc(Rc::new(move |_: Option<Value>| if b(&s()?) { Ok(Value::undefined()) } else { g.get() })),
        Func::from_rc(Rc::new(move |exitingIn: Value, _: Value| {
            if exitingIn.is_undefined() { return Ok(None) }
            let (e, se, ox) = (e.clone(), se.clone(), ox.clone());
            let finishExit = move || -> R<()> {
                let (e2, x) = (e.clone(), exitingIn.clone());
                if untrack(move || e2.get(), None)?.to_number() == x.to_number() { return Ok(()) }
                set(&se, exitingIn.clone())?;
                if let Some(f) = &ox { f()? }
                Ok(())
            };
            let t = port::set_timeout(move || { if let Err(err) = finishExit() { port::console::error("presence: exiting threw:", &[Value::new(err)]) } }, duration(&xd)?);
            Ok(Some(Func::from_rc(Rc::new(move || { port::clear_timeout(&t); Ok(()) }))))
        })),
        None,
    )?;
    // entering: the frame after it mounts, it is visible
    let (s, v, g) = (source.clone(), isVisible.clone(), generation.clone());
    let sv = setVisibleIn.clone();
    createEffect(
        Func::from_rc(Rc::new(move |_: Option<Value>| Ok(Value::with_eq(b(&s()?) && !b(&v.get()?))))),
        Func::from_rc(Rc::new(move |shouldAnimate: Value, _: Value| {
            if !b(&shouldAnimate) { return Ok(None) }
            dom::force_layout();
            let g2 = g.clone();
            let enteringIn = untrack(move || g2.get(), None)?;
            let sv = sv.clone();
            let f = dom::request_animation_frame(move || { let _ = set(&sv, enteringIn); });
            Ok(Some(Func::from_rc(Rc::new(move || { dom::cancel_animation_frame(&f); Ok(()) }))))
        })),
        None,
    )?;
    // entered: after the enter duration
    let (v, h, g) = (isVisible.clone(), hasEntered.clone(), generation.clone());
    let (sen, ed) = (setEnteredIn.clone(), enterDuration.clone());
    createEffect(
        Func::from_rc(Rc::new(move |_: Option<Value>| Ok(Value::with_eq(b(&v.get()?) && !b(&h.get()?))))),
        Func::from_rc(Rc::new(move |shouldTrackEnter: Value, _: Value| {
            if !b(&shouldTrackEnter) { return Ok(None) }
            let g2 = g.clone();
            let enteringIn = untrack(move || g2.get(), None)?;
            let sen = sen.clone();
            let t = port::set_timeout(move || { let _ = set(&sen, enteringIn); }, duration(&ed)?);
            Ok(Some(Func::from_rc(Rc::new(move || { port::clear_timeout(&t); Ok(()) }))))
        })),
        None,
    )?;

    let (s, g, h, e) = (source.clone(), generation.clone(), hasEntered.clone(), exitedIn.clone());
    let (sv, sen, se, ox) = (setVisibleIn.clone(), setEnteredIn.clone(), setExitedIn.clone(), onExited.clone());
    let done: Func<dyn Fn(Option<Value>) -> R<()>> = Func::from_rc(Rc::new(move |event: Option<Value>| {
        if let Some(ev) = &event {
            let (t, c) = (lazuli::props::get(ev, "target")?, lazuli::props::get(ev, "currentTarget")?);
            if c.truthy() && !t.strict_eq(&c) { return Ok(()) }
        }
        let g2 = g.clone();
        let current = untrack(move || g2.get(), None)?;
        let s2 = s.clone();
        if b(&untrack(move || s2(), None)?) {
            let h2 = h.clone();
            if b(&untrack(move || h2.get(), None)?) { return Ok(()) }
            set(&sv, current.clone())?;
            set(&sen, current)?;
        } else {
            let e2 = e.clone();
            if untrack(move || e2.get(), None)?.to_number() != current.to_number() {
                set(&se, current)?;
                if let Some(f) = &ox { f()? }
            }
        }
        Ok(())
    }));
    let (g, d) = (generation.clone(), done.clone());
    let bindDone: Func<dyn Fn() -> R<Func<dyn Fn(Option<Value>) -> R<()>>>> = Func::from_rc(Rc::new(move || {
        let g2 = g.clone();
        let boundTo = untrack(move || g2.get(), None)?.to_number();
        let (g, d) = (g.clone(), d.clone());
        let bound: Rc<dyn Fn(Option<Value>) -> R<()>> = Rc::new(move |event: Option<Value>| {
            let g2 = g.clone();
            if untrack(move || g2.get(), None)?.to_number() == boundTo { d(event)?; }
            Ok(())
        });
        Ok(Func::from_rc(bound))
    }));
    let (s, v, x) = (source.clone(), isVisible.clone(), isExiting.clone());
    let attrs = memo(move || {
        let o = port::Object::new();
        let flag = |on: bool| if on { Value::with_eq(String::new()) } else { Value::undefined() };
        o.set(&port::PropertyKey::str("data-starting-style"), flag(b(&s()?) && !b(&v.get()?)))?;
        o.set(&port::PropertyKey::str("data-ending-style"), flag(b(&x.get()?)))?;
        Ok(o.to_value())
    })?;
    let _ = refElement;
    Ok(PresenceResult {
        isMounted: isMounted.to_fn(), isVisible: isVisible.to_fn(), isAnimating: isAnimating.to_fn(), isEntering: isEntering.to_fn(),
        isExiting: isExiting.to_fn(), attrs: attrs.to_fn(), r#ref, done, bindDone,
        mountedItem: Func::from_rc(Rc::new(|| Ok(Value::undefined()))),
    })
}

fn itemShouldBeMounted(item: &Value) -> bool { !(item.is::<bool>() && !item.get::<bool>()) && !item.is_undefined() && !item.is_null() }

/// Utility to animate the presence of an element based on the existence of data or lack thereof: `item` a reactive
/// value driving the transition (mounted while it is neither `false` nor nullish, and through its exit after)
pub fn createPresence(item: Accessor, options: Options) -> R<PresenceResult> {
    let i = item.clone();
    let initial = untrack(move || i(), None)?;
    // (each write a new `{ item }` object in JS, so a write of the same item still notifies: equals never)
    let never = SignalOptions { equals: Some(None), ..INTERNAL_OPTIONS() };
    let (mounted, setMounted) = createSignal(initial.clone(), Some(&never));
    let (shouldBeMounted, setShouldBeMounted) = createSignal(Value::with_eq(itemShouldBeMounted(&initial)), Some(&INTERNAL_OPTIONS()));
    let (m, sm, ssbm) = (mounted.clone(), setMounted.clone(), setShouldBeMounted.clone());
    let syncItem = Rc::new(move |currentItem: Value, isM: bool| -> R<()> {
        let m2 = m.clone();
        if !untrack(move || m2.get(), None)?.strict_eq(&currentItem) {
            if isM { set(&ssbm, Value::with_eq(false))?; }
            else if itemShouldBeMounted(&currentItem) { set(&sm, currentItem)?; set(&ssbm, Value::with_eq(true))?; }
        } else { set(&ssbm, Value::with_eq(itemShouldBeMounted(&currentItem)))?; }
        Ok(())
    });
    // (the base's isMounted, for its onExited, which it calls only after it is made)
    let baseMounted: Rc<RefCell<Option<Accessor>>> = Rc::new(RefCell::new(None));
    let (i, si, bm) = (item.clone(), syncItem.clone(), baseMounted.clone());
    let onExited: Func<dyn Fn() -> R<()>> = Func::from_rc(Rc::new(move || {
        let (i, si, bm) = (i.clone(), si.clone(), bm.clone());
        onFlush(Func::from_rc(Rc::new(move || {
            let i2 = i.clone();
            if lazuli_signals::core::verdict::isPending(move || i2())? { return Ok(()) }
            let i3 = i.clone();
            let Ok(currentItem) = untrack(move || i3(), None) else { return Ok(()) };
            let m = bm.borrow().clone();
            let isM = match m { Some(m) => b(&untrack(move || m(), None)?), None => false };
            si(currentItem, isM)
        })));
        Ok(())
    }));
    let mut base = createPresenceBase(shouldBeMounted.to_fn(), options, Some(onExited))?;
    *baseMounted.borrow_mut() = Some(base.isMounted.clone());
    let (i, si, bm) = (item.clone(), syncItem.clone(), base.isMounted.clone());
    createEffect(
        Func::from_rc(Rc::new(move |_: Option<Value>| i())),
        Func::from_rc(Rc::new(move |currentItem: Value, _: Value| {
            let m = bm.clone();
            si(currentItem, b(&untrack(move || m(), None)?))?;
            Ok(None)
        })),
        None,
    )?;
    let (bm, m) = (base.isMounted.clone(), mounted.clone());
    base.isMounted = Func::from_rc(Rc::new(move || Ok(Value::with_eq(b(&bm()?) && !m.get()?.is_undefined()))));
    base.mountedItem = mounted.to_fn();
    Ok(base)
}
