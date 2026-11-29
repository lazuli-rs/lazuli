//! `resource(key, load)`: data a view shows, usually from a server function.
//!
//! ```text
//! let todo = resource(move || ["todo/", &params().map(|p| p.id.to_string()).unwrap_or_default()].concat(),
//!                     |key| get_todo(key[5..].parse().unwrap_or(0)));
//! view! { <h2>{move || match todo.get() { Loaded::Ready(t) => t.title, Loaded::Loading => "…".into(), Loaded::Failed(e) => e }}</h2> }
//! ```
//!
//! A [`Resource`] is a `Copy` handle (as a signal is), freed with the owner it was made under; `get` is reactive: it
//! follows `key` (a new key loads anew) and the load landing. It is a [`crate::query`] whose argument is the key, so
//! the router's query cache keeps what it loaded, as Solid Router's `query` does: a key a view shows stays loaded; one
//! no view has shown for a few seconds loads again when read (`revalidate` makes it load again at once). And:
//! * on a server, `render_to_string_async` waits for what a render started and renders again with it, and the page
//!   carries it;
//! * the client that hydrates that page starts with it: its first render shows the same, with no second fetch;
//! * later (a link, a new key) the client loads in the background and shows `Loading` until it lands.
//! Values travel as JSON (this crate's codec), so `T` is a serde type.
use crate::query::{query, Query};
use serde::{de::DeserializeOwned, Serialize};
use std::fmt::Display;
use std::future::Future;
use std::rc::Rc;

/// What a resource has for its key now
#[derive(Clone, PartialEq, Debug)]
pub enum Loaded<T> {
    Loading,
    Ready(T),
    /// the load's error, as text (it crossed from a server as text)
    Failed(String),
}
impl<T> Loaded<T> {
    pub fn ready(&self) -> Option<&T> { if let Loaded::Ready(v) = self { Some(v) } else { None } }
}

/// Data a view shows (see the module's documentation): a `Copy` handle
pub struct Resource<T> { id: u32, gen: u32, _t: std::marker::PhantomData<fn() -> T> }
impl<T> Clone for Resource<T> { fn clone(&self) -> Self { *self } }
impl<T> Copy for Resource<T> {}

type Read = Rc<dyn std::any::Any>;
struct Slot { gen: u32, read: Option<Read> }
port::thread_local! {
    static TABLE: std::cell::RefCell<Vec<Slot>> = const { std::cell::RefCell::new(Vec::new()) };
    static FREE: std::cell::RefCell<Vec<u32>> = const { std::cell::RefCell::new(Vec::new()) };
}

impl<T: 'static> Resource<T> {
    /// What it has for its key now; in a view or computation, also a dependency (the key, and the load landing)
    pub fn get(&self) -> Loaded<T> {
        let read = TABLE.with(|t| { let t = t.borrow(); let s = &t[self.id as usize]; (s.gen == self.gen).then(|| s.read.clone()).flatten() })
            .expect("lazuli-server: a resource read after its owner was disposed");
        (read.downcast_ref::<Box<dyn Fn() -> Loaded<T>>>().expect("lazuli-server: a resource's type"))()
    }
}

/// A resource: `key()` names the data (reactive), `load(key)` loads it (see the module's documentation). A query
/// (`crate::query`) whose argument is the key: the router's query cache keeps it, so `revalidate` reaches it too.
pub fn resource<T, F, E>(key: impl Fn() -> String + 'static, load: impl Fn(String) -> F + 'static) -> Resource<T>
where
    T: Serialize + DeserializeOwned + Clone + PartialEq + 'static,
    F: Future<Output = Result<T, E>> + 'static,
    E: Display + 'static,
{
    let q: Query<String, T> = query("", load);
    let read: Box<dyn Fn() -> Loaded<T>> = Box::new(move || q.get(key()));
    let read: Read = Rc::new(read);
    let (id, gen) = TABLE.with(|t| {
        let mut t = t.borrow_mut();
        match FREE.with(|f| f.borrow_mut().pop()) {
            Some(id) => { let s = &mut t[id as usize]; s.gen += 1; s.read = Some(read); (id, s.gen) }
            None => { t.push(Slot { gen: 0, read: Some(read) }); ((t.len() - 1) as u32, 0) }
        }
    });
    // freed with its owner (as a signal is)
    let _ = lazuli::signals::signals::onCleanup(lazuli::signals::core::types::disposable(move || {
        TABLE.with(|t| { let mut t = t.borrow_mut(); let s = &mut t[id as usize]; if s.gen == gen { s.read = None; FREE.with(|f| f.borrow_mut().push(id)) } });
        Ok(())
    }));
    Resource { id, gen, _t: std::marker::PhantomData }
}
