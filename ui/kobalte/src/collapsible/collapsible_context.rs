//! `collapsible/collapsible-context.tsx`
use lazuli::Value;
use lazuli_signals::core::context::{createContext, Context};
use lazuli_signals::core::R;
use lazuli_signals::signals::Accessor;
use port::Func;

#[derive(Clone)]
pub struct CollapsibleContextValue {
    /// `data-expanded`, `data-closed`, `data-disabled`, as an object to spread
    pub dataset: Accessor,
    pub isOpen: Func<dyn Fn() -> R<bool>>,
    pub disabled: Func<dyn Fn() -> R<bool>>,
    pub shouldMount: Func<dyn Fn() -> R<bool>>,
    pub contentId: Accessor,
    pub toggle: Func<dyn Fn() -> R<()>>,
    pub generateId: Func<dyn Fn(String) -> R<String>>,
    pub registerContentId: Func<dyn Fn(String) -> R<Func<dyn Fn() -> R<()>>>>,
}
#[cfg(not(limonite))]
impl port::Trace for CollapsibleContextValue {
    fn trace(&self, t: &mut gcmodule::Tracer) {
        self.dataset.trace(t); self.isOpen.trace(t); self.disabled.trace(t); self.shouldMount.trace(t); self.contentId.trace(t);
        self.toggle.trace(t); self.generateId.trace(t); self.registerContentId.trace(t);
    }
    fn is_type_tracked() -> bool { true }
}

port::thread_local! { static CONTEXT: Context = createContext(None, Some("CollapsibleContext".into())); }
pub fn CollapsibleContext() -> Context { CONTEXT.with(|c| c.clone()) }

pub fn useCollapsibleContext() -> R<CollapsibleContextValue> {
    match lazuli::flow::useContext(&CollapsibleContext()) {
        Ok(v) if v.is::<CollapsibleContextValue>() => Ok(v.get::<CollapsibleContextValue>()),
        _ => Err(crate::error("[kobalte]: `useCollapsibleContext` must be used within a `Collapsible.Root` component")),
    }
}
pub(crate) fn context_value(c: CollapsibleContextValue) -> Value { Value::new(c) }
