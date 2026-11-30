//! `primitives/create-disclosure-state/create-disclosure-state.ts`
use lazuli::Value;
use lazuli_signals::core::types::WriteArg;
use lazuli_signals::core::R;
use lazuli_signals::signals::Accessor;
use lazuli_solid_primitives::controlled_signal::{createControllableBooleanSignal, ControllableSetter, ControllableSignalProps};
use port::Func;
use std::rc::Rc;

#[derive(Clone, Default)]
pub struct CreateDisclosureStateProps {
    /// The value to be used, in controlled mode.
    pub open: Option<Accessor>,
    /// The initial value to be used, in uncontrolled mode.
    pub defaultOpen: Option<Accessor>,
    /// A function that will be called when the `isOpen` state changes.
    pub onOpenChange: Option<Func<dyn Fn(bool) -> R<()>>>,
}

#[derive(Clone)]
pub struct CreateDisclosureStateResult {
    /// The open state.
    pub isOpen: Func<dyn Fn() -> R<bool>>,
    /// A setter function to manually set the open state.
    pub setIsOpen: ControllableSetter,
    /// A function to set the `isOpen` state to `true`.
    pub open: Func<dyn Fn() -> R<()>>,
    /// A function to set the `isOpen` state to `false`.
    pub close: Func<dyn Fn() -> R<()>>,
    /// A function to toggle the `isOpen` state between `true` and `false`.
    pub toggle: Func<dyn Fn() -> R<()>>,
}
#[cfg(not(limonite))]
impl port::Trace for CreateDisclosureStateResult {
    fn trace(&self, t: &mut gcmodule::Tracer) { self.isOpen.trace(t); self.setIsOpen.trace(t); self.open.trace(t); self.close.trace(t); self.toggle.trace(t) }
    fn is_type_tracked() -> bool { true }
}

pub fn createDisclosureState(props: CreateDisclosureStateProps) -> R<CreateDisclosureStateResult> {
    let (open, defaultOpen, onOpenChange) = (props.open.clone(), props.defaultOpen.clone(), props.onOpenChange.clone());
    let (isOpen, setIsOpen) = createControllableBooleanSignal(ControllableSignalProps {
        value: Some(Func::from_rc(Rc::new(move || match &open { Some(f) => f(), None => Ok(Value::undefined()) }))),
        defaultValue: Some(Func::from_rc(Rc::new(move || Ok(Value::with_eq(match &defaultOpen { Some(f) => f()?.truthy(), None => false }))))),
        onChange: Some(Func::from_rc(Rc::new(move |value: Value| match &onOpenChange { Some(f) => f(value.truthy()), None => Ok(()) }))),
    })?;
    let s = setIsOpen.clone();
    let open: Func<dyn Fn() -> R<()>> = Func::from_rc(Rc::new(move || s(WriteArg::Value(Value::with_eq(true)))));
    let s = setIsOpen.clone();
    let close: Func<dyn Fn() -> R<()>> = Func::from_rc(Rc::new(move || s(WriteArg::Value(Value::with_eq(false)))));
    let (i, o, c) = (isOpen.clone(), open.clone(), close.clone());
    let toggle: Func<dyn Fn() -> R<()>> = Func::from_rc(Rc::new(move || if i()? { c() } else { o() }));
    Ok(CreateDisclosureStateResult { isOpen, setIsOpen, open, close, toggle })
}
