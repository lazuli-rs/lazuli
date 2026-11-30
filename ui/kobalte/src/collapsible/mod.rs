//! `collapsible/index.tsx`
mod collapsible_content;
mod collapsible_context;
mod collapsible_root;
mod collapsible_trigger;
pub use collapsible_content::CollapsibleContent as Content;
pub use collapsible_context::{useCollapsibleContext, CollapsibleContextValue};
pub use collapsible_root::CollapsibleRoot as Root;
pub use collapsible_root::CollapsibleRoot as Collapsible;
pub use collapsible_trigger::CollapsibleTrigger as Trigger;
