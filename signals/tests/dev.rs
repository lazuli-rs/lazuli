//! The development tier (dev.rs): devtools hooks, graph traversal, the diagnostics channel and its console face, as
//! Solid's `tests/dev.test.ts` and `tests/diagnostics.test.ts` use them. Runs with `--features dev`, natively and
//! compiled to JS.
#![cfg(feature = "dev")]
use lazuli_signals::core::core::{computed, read};
use lazuli_signals::core::dev::{self, diagnostics, DiagnosticEvent};
use lazuli_signals::core::owner::{createRoot, getOwner};
use lazuli_signals::core::scheduler::flush;
use lazuli_signals::core::types::N;
use lazuli_signals::signals::{createEffect, createSignal, onCleanup};
use port::{console, Func, Value};
use std::cell::RefCell;
use std::rc::Rc;

fn num(n: i32) -> Value { Value::with_eq(n) }

#[test]
fn signals_are_tracked_on_their_owner_and_cleared_on_disposal() {
    let saved: Rc<RefCell<Option<N>>> = Rc::default();
    let s = saved.clone();
    let dispose = createRoot(move |d| {
        let owner = getOwner().unwrap();
        *s.borrow_mut() = Some(owner.clone());
        let (_count, _) = createSignal(num(0), None);
        let (_other, _) = createSignal(num(1), None);
        let signals = dev::getSignals(&owner);
        assert_eq!(signals.len(), 2);
        assert!(signals.get(0).unwrap().get::<N>()._owner.get().unwrap().same(&owner));
        // a copy each time
        assert_eq!(dev::getSignals(&owner).len(), 2);
        // memos are children, not signals
        computed(Func::from_rc(Rc::new(|_| Ok(num(42)))), None)?;
        assert_eq!(dev::getChildren(&owner).len(), 1);
        assert!(dev::getParent(&owner).is_none());
        Ok(d)
    }, None, false).unwrap();
    let owner = saved.borrow().clone().unwrap();
    assert_eq!(dev::getSignals(&owner).len(), 2);
    dispose().unwrap();
    assert_eq!(dev::getSignals(&owner).len(), 0);
}

#[test]
fn hooks_fire() {
    let owners = Rc::new(RefCell::new(0));
    let o = owners.clone();
    dev::hooks().onOwner.set(Some(Func::from_rc(Rc::new(move |_: &N| { *o.borrow_mut() += 1; Ok(()) }))));
    let graphs = Rc::new(RefCell::new(vec![]));
    let g = graphs.clone();
    dev::hooks().onGraph.set(Some(Func::from_rc(Rc::new(move |_: &Value, owner: Option<&N>| g.borrow_mut().push(owner.is_some())))));
    let updates = Rc::new(RefCell::new(0));
    let u = updates.clone();
    dev::hooks().onUpdate.set(Some(Func::from_rc(Rc::new(move || { *u.borrow_mut() += 1; Ok(()) }))));
    createRoot(|_| {
        computed(Func::from_rc(Rc::new(|_| Ok(num(1)))), None)?;
        let (c, _) = createSignal(num(0), None);
        let n = c.node.clone();
        createEffect(Func::from_rc(Rc::new(move |_| read(&n))), Func::from_rc(Rc::new(|_, _| Ok(None))), None)?;
        Ok(())
    }, None, false).unwrap();
    createSignal(num(0), None);
    flush().unwrap();
    // root + memo + effect
    assert_eq!(*owners.borrow(), 3);
    assert_eq!(*graphs.borrow(), vec![true, false]);
    assert_eq!(*updates.borrow(), 1);
    dev::hooks().onOwner.set(None);
    dev::hooks().onGraph.set(None);
    dev::hooks().onUpdate.set(None);
}

#[test]
fn sources_and_observers() {
    createRoot(|_| {
        let (a, _) = createSignal(num(1), None);
        let (b, _) = createSignal(num(2), None);
        let (an, bn) = (a.node.clone(), b.node.clone());
        let m = computed(Func::from_rc(Rc::new(move |_| Ok(num(read(&an)?.get::<i32>() + read(&bn)?.get::<i32>())))), None)?;
        read(&m)?;
        assert_eq!(dev::getSources(&m).len(), 2);
        assert_eq!(dev::getObservers(&a.node).len(), 1);
        Ok(())
    }, None, false).unwrap();
}

#[test]
fn set_signal_writes_unowned() {
    createRoot(|_| {
        let owner = getOwner().unwrap();
        let (count, _) = createSignal(num(0), None);
        let node = dev::getSignals(&owner).get(0).unwrap().get::<N>();
        dev::setDevSignal(&node, num(7))?;
        flush()?;
        assert_eq!(read(&count.node)?.get::<i32>(), 7);
        Ok(())
    }, None, false).unwrap();
}

#[test]
fn guide_url_is_the_codes_page() {
    assert_eq!(dev::guideUrl("STRICT_READ_UNTRACKED"), "https://docs.solidjs.com/reference/solid-js/diagnostics/strict-read-untracked");
    assert_eq!(dev::guideUrl("NO_OWNER_EFFECT"), "https://docs.solidjs.com/reference/solid-js/diagnostics/no-owner-effect");
}

#[test]
fn diagnostics_reach_the_channel_and_the_console_once_with_the_footer() {
    let printed: Rc<RefCell<Vec<(String, String)>>> = Rc::default();
    let p = printed.clone();
    console::set_listener(Some(Rc::new(move |m: &'static str, s: &str| p.borrow_mut().push((m.into(), s.into())))));
    dev::setConsoleFooter(Some(Func::from_rc(Rc::new(|e: &dev::Entry| Some(format!("see {}", dev::guideUrl(&e.code)))))));
    let capture = diagnostics::capture();
    // onCleanup outside an owner: NO_OWNER_CLEANUP, reported (warn)
    onCleanup(lazuli_signals::core::types::disposable(|| Ok(()))).unwrap();
    onCleanup(lazuli_signals::core::types::disposable(|| Ok(()))).unwrap();
    let events = diagnostics::stop(&capture);
    assert_eq!(events.len(), 2);
    assert_eq!(events.get(0).unwrap().code, "NO_OWNER_CLEANUP");
    assert!(events.get(1).unwrap().sequence.get() > events.get(0).unwrap().sequence.get());
    let printed_now = printed.borrow().clone();
    assert_eq!(printed_now.len(), 2);
    assert_eq!(printed_now[0].0, "warn");
    assert!(printed_now[0].1.starts_with("[NO_OWNER_CLEANUP]"));
    // the footer once per code
    assert!(printed_now[0].1.ends_with("\nsee https://docs.solidjs.com/reference/solid-js/diagnostics/no-owner-cleanup"));
    assert!(!printed_now[1].1.contains("see "));
    // the owner path of a located event
    createRoot(|_| {
        getOwner().unwrap()._name.set(port::MaybeStr::of("<App>"));
        let e = dev::emitDiagnostic_(DiagnosticEvent::new("HUGE_FAN_OUT", "graph", "warn", "[HUGE_FAN_OUT] app"));
        assert_eq!(dev::locationLines(&e), "\n  in <App>");
        Ok(())
    }, None, false).unwrap();
    dev::setConsoleFooter(None);
    console::set_listener(None);
}
