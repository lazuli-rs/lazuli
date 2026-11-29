//! **Lazuli's, not part of the Solid mirror:** typed actions over the router's form actions (Solid Router's
//! `formAction`, `lazuli_router::data::action`). An [`Action`] runs a mutation (usually a server function) with its
//! input, typed:
//!
//! ```text
//! #[derive(Serialize, Deserialize)] struct NewTodo { title: String }
//! let add = action("add-todo", |t: NewTodo| api::add_todo(t.title));
//! view! { <form action={add.clone()} method="post"><input name="title"/><button>"Add"</button></form> }
//! ```
//!
//! A form bound to it submits through the router: its fields are the input (read with serde, as a query string's
//! fields are), the form is `aria-busy` until the action's transition commits, and when the mutation is done every
//! query loads again (the default revalidation), so the views showing data show what it changed. `call(input)` runs it
//! from code; `submissions()` are its settled records (a result or an error), cleared by the next navigation.
//! Inputs and results travel as JSON (this crate's codec), so `A` and `T` are serde types.
use crate::json;
use crate::query::{args_value, failure, message, settled, Failure};
use lazuli::signals::core::r#async::Flight;
use lazuli::signals::core::R;
use lazuli_router::data::action::{self as a, ActionOptions, ActionThis, FormAction, FormDataValue, SearchParamsValue};
use lazuli_router::routing::{useRouter, RouterContext};
use port::{Func, Promise, Thrown, Value};
use serde::{de::DeserializeOwned, Serialize};
use std::fmt::Display;
use std::future::Future;
use std::marker::PhantomData;
use std::rc::Rc;

/// A typed action (see the module's documentation). Made in a component under the router: its submissions are the
/// router's.
pub struct Action<A, T> { fa: FormAction, router: Option<RouterContext>, _t: PhantomData<fn(A) -> T> }
impl<A, T> Clone for Action<A, T> { fn clone(&self) -> Self { Action { fa: self.fa.clone(), router: self.router.clone(), _t: PhantomData } } }

/// A settled submission of an action: what it returned, or what it failed with
pub struct Submitted<T> { pub result: Option<T>, pub error: Option<String>, clear: Func<dyn Fn() -> R<()>> }
impl<T: Clone> Clone for Submitted<T> { fn clone(&self) -> Self { Submitted { result: self.result.clone(), error: self.error.clone(), clear: self.clear.clone() } } }
impl<T> Submitted<T> {
    /// takes it out of the list
    pub fn clear(&self) { let _ = (self.clear)(); }
}

/// the mutation's input: a form's fields (read as a query string's are), or a call's JSON
fn input_of<A: DeserializeOwned>(v: Option<&Value>) -> Result<A, String> {
    let pairs = match v {
        Some(v) if v.is::<SearchParamsValue>() => Some(v.get::<SearchParamsValue>().0.entries()),
        Some(v) if v.is::<FormDataValue>() => Some(v.get::<FormDataValue>().0.entries()),
        _ => None,
    };
    if let Some(pairs) = pairs {
        let text = serde_urlencoded::to_string(&pairs).map_err(|e| e.to_string())?;
        return serde_urlencoded::from_str::<A>(&text).map_err(|e| format!("the form's fields don't read as this action's input: {e}"));
    }
    let text = match v { Some(v) => port::json::stringify(v).map_err(|e| message(&e))?.unwrap_or_else(|| "null".into()), None => "null".into() };
    json::from_str::<A>(&text).map_err(|e| e.to_string())
}

/// `action(name, mutate)`: a typed action (see the module's documentation)
pub fn action<A, T, F, E>(name: &str, mutate: impl Fn(A) -> F + 'static) -> Action<A, T>
where
    A: Serialize + DeserializeOwned + 'static,
    T: Serialize + DeserializeOwned + 'static,
    F: Future<Output = Result<T, E>> + 'static,
    E: Display + 'static,
{
    action_with(ActionOptions { name: Some(name.to_string()), url: None }, mutate)
}

/// A server function a form can post to: a non-GET one whose arguments are all its body's. Its `#[post]` (`#[put]`,
/// ..) implements this for a type named as the function, which [`server_action`] takes.
pub trait FormFunction: 'static {
    /// its route (`/api/todos`): the form's `action`, and its submissions' `url`
    const PATH: &'static str;
    /// its arguments, by name: the form's fields
    type Input: Serialize + DeserializeOwned + 'static;
    type Output: Serialize + DeserializeOwned + 'static;
    fn call(input: Self::Input) -> std::pin::Pin<Box<dyn Future<Output = Result<Self::Output, crate::ServerFnError>>>>;
}

/// `server_action::<api::add_todo>()`: an action whose mutation is the server function itself, and whose form
/// posts to it: with the app's script the router submits it (as any action's), without one the browser posts the
/// form's fields to the function, which answers with a redirect back and the outcome in a flash cookie (the next
/// page's `submissions()` have it). The form's fields are the function's arguments, by name.
pub fn server_action<F: FormFunction>() -> Action<F::Input, F::Output> {
    action_with(ActionOptions { name: None, url: Some(F::PATH.to_string()) }, |i: F::Input| F::call(i))
}

fn action_with<A, T, F, E>(options: ActionOptions, mutate: impl Fn(A) -> F + 'static) -> Action<A, T>
where
    A: Serialize + DeserializeOwned + 'static,
    T: Serialize + DeserializeOwned + 'static,
    F: Future<Output = Result<T, E>> + 'static,
    E: Display + 'static,
{
    let m: a::Mutation = Func::from_rc(Rc::new(move |args: &[Value]| {
        let fut = input_of::<A>(args.first()).map(&mutate);
        let (p, r) = Promise::<Value>::with_resolvers();
        port::spawn_local(async move {
            let v = match fut { Ok(f) => f.await.map_err(failure), Err(e) => Err(Failure::Text(e)) };
            let v = v.and_then(|v| json::to_string(&v).map_err(|e| Failure::Text(e.to_string())));
            // (its response's keys: the action revalidates just those, rather than every query)
            match settled(v, crate::client::take_revalidate()) { Ok(x) => r.resolve(x), Err(e) => r.reject(e) }
        });
        Ok(Value::new(Flight::Promise(p)))
    }));
    let fa = a::formAction(m, options);
    Action { fa, router: useRouter().ok(), _t: PhantomData }
}

impl<A: Serialize + 'static, T: DeserializeOwned + 'static> Action<A, T> {
    /// what a `<form action>` names
    pub fn url(&self) -> &str { self.fa.url() }
    fn router(&self) -> Result<RouterContext, String> {
        self.router.clone().ok_or_else(|| "lazuli-server: this action was made outside the router (make it in a component under <Router/>): its submissions are the router's".into())
    }

    /// Runs it with `input`, as a form's submit would (without a form): what the mutation returned
    pub fn call(&self, input: A) -> impl Future<Output = Result<T, String>> + 'static {
        let started = (|| -> Result<Promise<Value>, String> {
            let r = self.router()?;
            let v = args_value(&input)?;
            self.fa.call(&ActionThis { r, f: None }, &[v]).map_err(|e| message(&e))
        })();
        async move {
            let v = started?.await.map_err(|e| message(&e))?;
            // (a response's envelope is the action's data: `undefined` after a redirect)
            json::from_str::<T>(&v.as_string().unwrap_or_else(|| "null".into())).map_err(|e| e.to_string())
        }
    }

    /// Its settled submissions (a reactive read): each one's result, or its error
    pub fn submissions(&self) -> R<impl Fn() -> Vec<Submitted<T>> + 'static> {
        let read = a::useSubmissions(&self.fa, None)?;
        Ok(move || {
            read().unwrap_or_default().into_iter().map(|s| Submitted {
                result: s.result.and_then(|v| v.as_string()).and_then(|t| json::from_str::<T>(&t).ok()),
                error: s.error.map(|e| if e.is::<Thrown>() { message(&e.get::<Thrown>()) } else { e.as_string().unwrap_or_default() }),
                clear: s.clear,
            }).collect()
        })
    }

    /// `f` when each submission settles (removed with the owner it was added under)
    pub fn on_settled(&self, f: impl Fn(&Submitted<T>) + 'static) -> R<Self> {
        self.fa.onSettled(Rc::new(move |s: &lazuli_router::types::Submission| {
            f(&Submitted {
                result: s.result.as_ref().and_then(|v| v.as_string()).and_then(|t| json::from_str::<T>(&t).ok()),
                error: s.error.as_ref().map(|e| if e.is::<Thrown>() { message(&e.get::<Thrown>()) } else { e.as_string().unwrap_or_default() }),
                clear: s.clear.clone(),
            });
            Ok(())
        }))?;
        Ok(self.clone())
    }
}

/// `<form action={add}>` in `view!`: the action's URL
impl<A: 'static, T: 'static> lazuli::view::AttrValue for Action<A, T> { fn to_attr(&self) -> Value { Value::with_eq(self.fa.url().to_string()) } }
impl<A: 'static, T: 'static> lazuli::view::Attr for Action<A, T> {
    fn set_on(self, r: &lazuli::universal::Renderer, node: &Value, name: &'static str) -> R<()> {
        r.setProp(node, name, Value::with_eq(self.fa.url().to_string()), &Value::undefined()).map(|_| ())
    }
}
