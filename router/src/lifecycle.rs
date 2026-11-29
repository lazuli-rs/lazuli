//! Port of `src/lifecycle.ts` (Solid Router 2.0.1): guarding leaves (`useBeforeLeave`)
use crate::types::{BeforeLeaveEventArgs, BeforeLeaveListener, NavigateOptions, NavigateTo};
use lazuli::signals::core::R;
use port::{Func, Obj, Set};
use std::cell::Cell;
use std::rc::Rc;

/// `BeforeLeaveLifecycle`: `{ subscribe, confirm }`
#[derive(Clone)]
pub struct BeforeLeaveLifecycle {
    listeners: Set<Obj<BeforeLeaveListener>>,
    ignore: Rc<Cell<bool>>,
}
#[cfg(not(limonite))]
impl port::Trace for BeforeLeaveListener {
    fn trace(&self, t: &mut gcmodule::Tracer) { self.listener.trace(t); self.location.trace(t); self.navigate.trace(t) }
    fn is_type_tracked() -> bool { true }
}
impl port::WeakKeyed for BeforeLeaveListener {}

/// `createBeforeLeave()`
pub fn createBeforeLeave() -> BeforeLeaveLifecycle {
    BeforeLeaveLifecycle { listeners: Set::new(), ignore: Rc::new(Cell::new(false)) }
}

impl BeforeLeaveLifecycle {
    /// `subscribe(listener)`: and the function that unsubscribes it
    pub fn subscribe(&self, listener: BeforeLeaveListener) -> Func<dyn Fn()> {
        let l = Obj::new(listener);
        self.listeners.add(l.clone());
        let listeners = self.listeners.clone();
        Func::from_rc(Rc::new(move || { listeners.delete(&l); }))
    }

    /// `confirm(to, options?)`: whether the navigation may go ahead (no listener prevented it)
    pub fn confirm(&self, to: NavigateTo, options: Option<NavigateOptions>) -> R<bool> {
        if self.ignore.get() { self.ignore.set(false); return Ok(true) }
        let prevented = Rc::new(Cell::new(false));
        let mut result = Ok(());
        self.listeners.for_each(|l| {
            if result.is_err() { return }
            let (ignore, nav, to2, opts) = (self.ignore.clone(), l.navigate.clone(), to.clone(), options.clone());
            let e = BeforeLeaveEventArgs {
                from: l.location.clone(),
                to: to.clone(),
                options: options.clone(),
                // delegate to the shared event so later listeners' preventDefault calls are observable from earlier
                // listeners
                prevented: prevented.clone(),
                retry: Func::from_rc(Rc::new(move |force: Option<bool>| {
                    if force == Some(true) { ignore.set(true) }
                    let o = NavigateOptions { resolve: Some(false), ..opts.clone().unwrap_or_default() };
                    nav(to2.clone(), Some(o))
                })),
            };
            result = (l.listener)(&e);
        });
        result?;
        Ok(!prevented.get())
    }
}

// `useBeforeLeave(listener)`: needs the router's context (`useRouter`, `useLocation`, `useNavigate`), which comes with
// phase 2 (routing.ts's hooks).

/// `useBeforeLeave(listener)`: `listener` runs before the router leaves this route (`e.preventDefault()` blocks the
/// navigation, `e.retry(force?)` tries it again). Installing the guard here, instead of eagerly in the router or the
/// history, keeps `createBeforeLeave` out of apps that never block leaves.
pub fn useBeforeLeave(listener: Func<dyn Fn(&BeforeLeaveEventArgs) -> R<()>>) -> R<()> {
    let slot = crate::routing::useRouter()?.beforeLeave;
    let lifecycle = { let mut s = slot.borrow_mut(); s.get_or_insert_with(createBeforeLeave).clone() };
    let location = crate::routing::useLocation()?;
    // (`from` in the listener's events: the location as the app's code sees it; on the JS edge, the TS's object)
    let location = match crate::types::js_conversions() { Some(c) => (c.location)(&location), None => port::Value::new(location) };
    let s = lifecycle.subscribe(BeforeLeaveListener { listener, location, navigate: crate::routing::useNavigate()? });
    lazuli::signals::signals::onCleanup(Func::from_rc(Rc::new(move || { s(); Ok(()) })))?;
    Ok(())
}
