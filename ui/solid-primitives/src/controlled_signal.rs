//! `@solid-primitives/controlled-signal` (`packages/controlled-signal/src/index.ts`)
use crate::utils::isServer;
use lazuli::Value;
use lazuli_signals::core::core::untrack;
use lazuli_signals::core::types::WriteArg;
use lazuli_signals::core::R;
use lazuli_signals::signals::{createWritableMemo, Accessor, MemoOptions};
use port::Func;
use std::cell::RefCell;
use std::rc::Rc;

/// What `createControllableSignal` takes: `value` (controlled when it gives something other than `undefined`),
/// `defaultValue` (the start, uncontrolled), `onChange` (called with each new value)
#[derive(Clone, Default)]
pub struct ControllableSignalProps {
    pub value: Option<Accessor>,
    pub defaultValue: Option<Accessor>,
    pub onChange: Option<Func<dyn Fn(Value) -> R<()>>>,
}
/// The setter: a value, or a function of the current one (`WriteArg::Update`)
pub type ControllableSetter = Func<dyn Fn(WriteArg) -> R<()>>;

/// Creates a reactive signal that can operate in either controlled or uncontrolled mode. In **uncontrolled** mode
/// (no `value` prop), the signal manages its own internal state starting from `defaultValue`. In **controlled** mode
/// (`value` prop provided and not `undefined`), the signal defers to the external value and calls `onChange` instead
/// of updating internal state.
pub fn createControllableSignal(props: ControllableSignalProps) -> R<(Accessor, ControllableSetter)> {
    let p = props.clone();
    let (value, _setValue) = createWritableMemo(
        Func::from_rc(Rc::new(move |_: Option<Value>| {
            let v = match &p.value { Some(f) => f()?, None => Value::undefined() };
            if !v.is_undefined() { return Ok(v) }
            let d = p.defaultValue.clone();
            untrack(move || match &d { Some(f) => f(), None => Ok(Value::undefined()) }, None)
        })),
        Some(&MemoOptions { ownedWrite: true, ..Default::default() }),
    )?;
    let serverOverride: Rc<RefCell<Option<Value>>> = Rc::new(RefCell::new(None));
    let read: Accessor = if isServer() {
        let (o, p, v) = (serverOverride.clone(), props.clone(), value.clone());
        Func::from_rc(Rc::new(move || {
            let controlled = match &p.value { Some(f) => !f()?.is_undefined(), None => false };
            match (&*o.borrow(), controlled) { (Some(s), false) => Ok(s.clone()), _ => v.get() }
        }))
    } else { value.to_fn() };
    let (r, p) = (read.clone(), props.clone());
    let setValue: ControllableSetter = Func::from_rc(Rc::new(move |next: WriteArg| {
        let (r, p, o, set) = (r.clone(), p.clone(), serverOverride.clone(), _setValue.clone());
        untrack(move || {
            let current = r()?;
            let nextValue = match &next { WriteArg::Value(v) => v.clone(), WriteArg::Update(f) => f(current.clone())? };
            if !nextValue.object_is(&current) {
                let controlled = match &p.value { Some(f) => !f()?.is_undefined(), None => false };
                if !controlled {
                    if isServer() { *o.borrow_mut() = Some(nextValue.clone()) } else { set(WriteArg::Value(nextValue.clone()))?; }
                }
                if let Some(f) = &p.onChange { f(nextValue)? }
            }
            Ok(())
        }, None)
    }));
    Ok((read, setValue))
}

/// Variant of [`createControllableSignal`] for boolean values. Falls back to `false` when the value is `undefined`.
pub fn createControllableBooleanSignal(props: ControllableSignalProps) -> R<(Func<dyn Fn() -> R<bool>>, ControllableSetter)> {
    let (_value, setValue) = createControllableSignal(props)?;
    let value: Func<dyn Fn() -> R<bool>> = Func::from_rc(Rc::new(move || { let v = _value()?; Ok(if v.is_undefined() || v.is_null() { false } else { v.truthy() }) }));
    Ok((value, setValue))
}
