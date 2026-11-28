//! The owner tree, against Solid 2.0.4 itself (the JS each test quotes, run on the published package).
use lazuli_signals::core::owner::{cleanup, createOwner, createRoot, getOwner};
use lazuli_signals::core::core::runWithOwner;
use lazuli_signals::core::types::disposable;
use std::cell::RefCell;
use std::rc::Rc;

// createRoot((dispose) => { onCleanup(() => log("root-1")); const child = createOwner();
//   runWithOwner(child, () => { onCleanup(() => log("child-1")); onCleanup(() => log("child-2")); });
//   onCleanup(() => log("root-2")); dispose(); });
// Solid: child-2 child-1 root-2 root-1
#[test]
fn disposal_order() {
    let log: Rc<RefCell<Vec<&str>>> = Rc::default();
    let on = |s: &'static str| { let l = log.clone(); cleanup(disposable(move || { l.borrow_mut().push(s); Ok(()) }), getOwner()); };
    createRoot(|dispose| {
        on("root-1");
        let child = createOwner(None, false)?;
        runWithOwner(Some(child), || { on("child-1"); on("child-2"); Ok(()) })?;
        on("root-2");
        dispose()
    }, None, false).unwrap();
    assert_eq!(log.borrow().join(" "), "child-2 child-1 root-2 root-1");
}

/// a root with an id gives its children ids in Solid's format
#[test]
fn child_ids() {
    createRoot(|_| {
        let a = createOwner(None, false)?;
        let b = createOwner(None, false)?;
        assert_eq!((a.id.get().to_option(), b.id.get().to_option()), (Some("r0".into()), Some("r1".into())));
        Ok(())
    }, Some("r".into()), false).unwrap();
}
