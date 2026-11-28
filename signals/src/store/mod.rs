//! `src/store/`: stores, projections, optimistic stores, reconcile, merge/omit views. `index.ts`'s re-exports are
//! listed at the end of this file as the store port lands.
pub mod affects;
pub mod edges;
pub mod hooks;
pub mod optimistic;
pub mod projection;
pub mod reconcile;
#[allow(clippy::module_inception)]
pub mod store;
pub mod store_path;
pub mod target;
pub mod types;
pub mod utils;

// ---- `store/index.ts`'s re-exports (TypeScript names; `$X` symbols under the Rust names their modules give them)
// types.ts (types): NoArray, NoFn, NotWrappable (type-level only, no Rust item), ProjectionOptions,
// ProjectionStoreReturn, SolidStore (a module), Store, StoreOptions, StoreReturn, StoreSetter
pub use types::{ProjectionOptions, ProjectionStoreReturn, SolidStore, Store, StoreOptions, StoreReturn, StoreSetter};
// types.ts (values): $PROXY, $RECORD, $TARGET, $TRACK (`PROXY()`, .. and `PROXY_KEY()`, ..), isWrappable, markRaw
pub use types::{isWrappable, markRaw, PROXY, PROXY_KEY, RECORD, RECORD_KEY, TARGET, TARGET_KEY, TRACK, TRACK_KEY};
pub use store::{storeHasFamily, storeHasOptimisticFamily, storeIsShallow};
pub use store_path::storePath;
// (`CustomPartial`: type-level only)
pub use store_path::{ArrayFilterFn, Part, PathSetter, StorePathRange};
pub use optimistic::{createOptimisticStore, createOptimisticStore_fn, createOptimisticStore_seeded};
pub use projection::createProjection;
/// `export type { StoreTarget as StoreNode } from "./target.js"`
pub use target::StoreTarget as StoreNode;
// (`Merge`, `Omit`: type-level only)
pub use utils::{
    hasStaticKeys, isStatic, merge, mergeSources, mergeView, omit, omitView, resolvedTable, sourceGet, sourceHas,
    sourceKeys, sourceOwners, viewOf, MergeView, OmitView, SourceKind, SOURCE_MEMO, SOURCE_MERGE, SOURCE_OMIT,
    SOURCE_PLAIN, SOURCE_PROXY,
};

// ---- index.ts's own functions

use crate::core::R;
use port::{Func, Object, Value};
use projection::ProjectionFn;
use types::ProjectionKey;

/// `createStore(initialValue, options?)` (overload 1): a reactive store, a proxy over plain data with fine-grained
/// subscriptions per read path, written through its setter's draft.
pub fn createStore(initialValue: &Object, options: Option<&StoreOptions>) -> R<StoreReturn> { store::createStore(initialValue, options) }

/// `createStore(fn, seed?: null, options?)` (overload 2): the derived form, seedless — `fn` takes no draft and every
/// answer is a complete value (plain-object roots only).
pub fn createStore_fn(f: Func<dyn Fn() -> R<Value>>, options: Option<&ProjectionOptions>) -> R<ProjectionStoreReturn> {
    let derive: ProjectionFn = Func::from_rc(std::rc::Rc::new(move |_draft: Object| f()) as std::rc::Rc<dyn Fn(Object) -> R<Value>>);
    projection::createStoreDerived(derive, None, options)
}

/// `createStore(fn, seed, options?)` (overload 3): the derived form, seeded — the seed is a complete value the derive
/// drafts against (`[]` for an array).
pub fn createStore_seeded(f: ProjectionFn, seed: &Object, options: Option<&ProjectionOptions>) -> R<ProjectionStoreReturn> {
    projection::createStoreDerived(f, Some(seed.clone()), options)
}

/// A setter transform that reconciles `value` into the store by key (`"id"` by default, `None`; `ProjectionKey::Null`
/// positional), preserving store identity for surviving rows.
pub fn reconcile(value: Value, key: Option<ProjectionKey>) -> Func<dyn Fn(Value) -> R<Value>> {
    let key = key.unwrap_or_else(|| ProjectionKey::Name("id".into()));
    Func::from_rc(std::rc::Rc::new(move |state: Value| -> R<Value> {
        reconcile::reconcileState(&value, &state, &key, false)?;
        Ok(Value::undefined())
    }))
}

/// Non-tracking snapshot of a store's current value (source identity for unmodified subtrees).
pub fn snapshot(value: Value) -> R<Value> { store::snapshot(value) }

/// Tracking snapshot: subscribes to every reachable record.
pub fn deep(value: Value) -> R<Value> { store::deep(value) }
