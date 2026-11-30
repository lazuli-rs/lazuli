//! `primitives/create-register-id/create-register-id.ts`
use lazuli::Value;
use lazuli_signals::core::types::WriteArg;
use lazuli_signals::core::R;
use lazuli_signals::signals::Setter;
use port::Func;
use std::rc::Rc;

/// `(id) => { setter(id); return () => setter(undefined) }`
pub fn createRegisterId(setter: Setter) -> Func<dyn Fn(String) -> R<Func<dyn Fn() -> R<()>>>> {
    Func::from_rc(Rc::new(move |id: String| {
        setter(WriteArg::Value(Value::with_eq(id)))?;
        let s = setter.clone();
        let unregister: Rc<dyn Fn() -> R<()>> = Rc::new(move || s(WriteArg::Value(Value::undefined())).map(|_| ()));
        Ok(Func::from_rc(unregister))
    }))
}
