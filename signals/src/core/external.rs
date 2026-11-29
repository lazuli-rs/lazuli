//! Port of `src/core/external.ts`: the bridge that lets external reactive systems (MobX, Vue refs) track their own
//! dependencies inside Solid computations.
#![allow(non_snake_case, dead_code, unused_variables)]
use super::core::{context, read, setSignal, signal};
use super::owner::cleanup;
use super::scheduler::{setExternalHooks, UntrackFn};
use super::types::{disposable, ComputeFn, Disposable, NodeOptions, WriteArg, N};
use super::{Global, R};
use port::{Func, Slot, Value};
use std::rc::Rc;

/// `ExternalSourceFactory = (fn: (prev) => any, trigger: () => void) => ExternalSource`
pub type ExternalSourceFactory = Func<dyn Fn(ComputeFn, Disposable) -> R<ExternalSource>>;

/// `ExternalSource`
#[derive(Clone)]
pub struct ExternalSource {
    /// `(prev: any) => any`
    pub track: ComputeFn,
    pub dispose: Disposable,
}

/// `ExternalSourceConfig`: what `enableExternalSource` takes
#[derive(Clone)]
pub struct ExternalSourceConfig {
    pub factory: ExternalSourceFactory,
    pub untrack: Option<UntrackFn>,
}

/// The active config: `untrack` filled in (`fn => fn()` by default)
#[derive(Clone)]
pub struct ActiveExternalSourceConfig {
    pub factory: ExternalSourceFactory,
    pub untrack: UntrackFn,
}

port::thread_local! {
    pub static externalSourceConfig: Slot<Option<ActiveExternalSourceConfig>> = const { Slot::new(None) };
}

/// Wires a freshly created computed through the active external-source bridge (installed as a scheduler hook while
/// a config is active, so bundles without it carry none of this).
fn wireExternalSource(self_: &N) -> R<()> {
    let bridgeSignal = signal(Value::undefined(), Some(&NodeOptions { equals: Some(None), ownedWrite: true, ..Default::default() }));
    let b = bridgeSignal.clone();
    let source = (externalSourceConfig.get().unwrap().factory)(self_._fn.get().unwrap(), disposable(move || {
        setSignal(&b, WriteArg::Value(Value::undefined()))?;
        Ok(())
    }))?;
    let s = source.clone();
    cleanup(disposable(move || (s.dispose)()), context.get());
    let track = source.track.clone();
    self_._fn.set(Some(Func::from_rc(Rc::new(move |prev: Option<Value>| {
        read(&bridgeSignal)?;
        track(prev)
    }))));
    Ok(())
}

fn externalUntrack(f: &dyn Fn() -> R<Value>) -> R<Value> { (externalSourceConfig.get().unwrap().untrack)(f) }

/// The hooks mirror the config's liveness exactly (installed on enable, removed on reset).
fn syncExternalHooks() {
    if externalSourceConfig.get().is_some() {
        setExternalHooks(Some(Func::from_rc(Rc::new(wireExternalSource))), Some(Func::from_rc(Rc::new(externalUntrack))));
    } else {
        setExternalHooks(None, None);
    }
}

/// Registers a factory that bridges an external reactive system into Solid's tracking graph. Multiple calls pipe
/// together: each new factory wraps the previous one.
pub fn enableExternalSource(config: ExternalSourceConfig) {
    let factory = config.factory;
    let untrackFn: UntrackFn = config.untrack.unwrap_or_else(|| Func::from_rc(Rc::new(|f: &dyn Fn() -> R<Value>| f())));
    match externalSourceConfig.get() {
        Some(old) => {
            let (oldFactory, oldUntrack) = (old.factory, old.untrack);
            let newFactory: ExternalSourceFactory = Func::from_rc(Rc::new(move |f: ComputeFn, trigger: Disposable| {
                let oldSource = oldFactory(f, trigger.clone())?;
                let os = oldSource.clone();
                let source = factory(Func::from_rc(Rc::new(move |x: Option<Value>| (os.track)(x))), trigger)?;
                let (s1, s2, os2) = (source.clone(), source.clone(), oldSource.clone());
                Ok(ExternalSource {
                    track: Func::from_rc(Rc::new(move |x: Option<Value>| (s1.track)(x))),
                    dispose: disposable(move || {
                        (s2.dispose)()?;
                        (os2.dispose)()
                    }),
                })
            }));
            let newUntrack: UntrackFn = Func::from_rc(Rc::new(move |f: &dyn Fn() -> R<Value>| oldUntrack(&|| untrackFn(f))));
            externalSourceConfig.set(Some(ActiveExternalSourceConfig { factory: newFactory, untrack: newUntrack }));
        }
        None => externalSourceConfig.set(Some(ActiveExternalSourceConfig { factory, untrack: untrackFn })),
    }
    syncExternalHooks();
}

pub fn _resetExternalSourceConfig() {
    externalSourceConfig.set(None);
    syncExternalHooks();
}
