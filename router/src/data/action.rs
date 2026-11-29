//! Port of `src/data/action.ts` (Solid Router 2.0.1): form actions, the form layer over a mutation. Bound to a
//! `<form action={..}>` (or a `formaction` button) they give submissions, `aria-busy`, redirects and revalidation;
//! `.with(..)` binds leading arguments into the URL.
//!
//! A mutation is the port's ([`Mutation`]: JS's arguments as `Value`s, a promise or a value back); its body runs
//! inside lazuli-signals' `action` (Solid's core primitive), so the default revalidation's refetch and the caller's
//! optimistic writes commit as one frame. Not yet (phase 3c): a mutation's response (a `Response`, `respond()`'s
//! envelope, the redirect and revalidation headers it carries, single flight), forms posted to server functions with
//! no action in the graph (`submitServerForm`), and the flash cookie a no-JS post leaves (`provideFlashDecoder`).
use super::events::setRouterFormHandler;
use super::query::{applyServerResponse, flightApplications, hashKey, responseOf, responsesOf};
use crate::claims::setFormClaimHandler;
use crate::routing::{useRouter, RouterContext};
use crate::types::Submission;
use crate::utils::{isServer, mockBase};
use lazuli::signals::core::action::{action, ActionGenerator, GenResult, GenStep};
use lazuli::signals::core::error::JsError;
use lazuli::signals::core::owner::getOwner;
use lazuli::signals::core::r#async::{isThenable, Flight};
use lazuli::signals::core::types::{disposable, NodeOptions, WriteArg};
use lazuli::signals::core::R;
use lazuli::signals::signals::{createMemo, onCleanup, onSettled};
use lazuli::universal::claims::{Element, ElementHost, RootEvent};
use port::{Array, Func, Key, Next, Obj, Promise, Thrown, Value, URL};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

/// The mutation an action runs: the submission's arguments in, a promise (`Flight::Promise` in the `Value`) or a
/// value out
pub type Mutation = Func<dyn Fn(&[Value]) -> R<Value>>;
/// `onSubmit(hook)`: called with the arguments as the submission starts (inside its transition: optimistic writes)
pub type SubmitHook = Rc<dyn Fn(&[Value]) -> R<()>>;
/// `onSettled(hook)`: called with the submission once its transition commits
pub type SettledHook = Rc<dyn Fn(&Submission) -> R<()>>;

/// `this` of an invocation: the router, and the form it was submitted from
#[derive(Clone)]
pub struct ActionThis { pub r: RouterContext, pub f: Option<Element> }

type Hooks<H> = Rc<RefCell<Vec<(u64, H)>>>;
/// `FormAction<T, U, V>`: a form action (a handle: a clone is the same action)
#[derive(Clone)]
pub struct FormAction(Rc<ActionData>);
struct ActionData {
    f: Mutation,
    /// the action's own URL (the submission's `url`); `.with()` keeps it
    actionUrl: String,
    url: String,
    base: String,
    bound: Vec<Value>,
    submitHooks: Hooks<SubmitHook>,
    settledHooks: Hooks<SettledHook>,
}

port::thread_local! {
    /// `actions`: the client's actions by URL
    static actions: RefCell<HashMap<String, FormAction>> = RefCell::new(HashMap::new());
    static ids: Cell<u64> = const { Cell::new(0) };
    static integrationsInstalled: Cell<bool> = const { Cell::new(false) };
    /// `busyForms`: forms submitted through delegation, by their resolved `action` URL (else the element)
    static busyForms: port::Map<Value, Obj<BusyEntry>> = port::Map::new();
    /// `ownedBusy`: forms whose `aria-busy` the router wrote (an authored one is never overwritten or removed)
    static ownedBusy: port::Set<Value> = port::Set::new();
}
fn nextId() -> u64 { ids.with(|i| { i.set(i.get() + 1); i.get() }) }

// ---- busy forms

/// `BusyEntry`: a counter (not a boolean) keeps the attribute through overlapping submissions
struct BusyEntry { count: Cell<i32>, forms: RefCell<Vec<Element>>, seen: port::Set<Value> }
#[cfg(not(limonite))]
impl port::Trace for BusyEntry { fn is_type_tracked() -> bool { false } }
impl port::WeakKeyed for BusyEntry {}
impl BusyEntry {
    fn add(&self, form: &Element) { if !self.seen.has(&form.node) { self.seen.add(form.node.clone()); self.forms.borrow_mut().push(form.clone()) } }
}

/// `busyKey(form)`: busy state is keyed by the form's resolved `action` URL rather than the element (a re-render can
/// replace the element, and the claim re-applies it from here); a form without an `action` by the element itself
fn busyKey(form: &Element) -> Value {
    if let Some(action) = form.getAttribute("action").filter(|a| !a.is_empty()) {
        if let Ok(u) = URL::new(&action, Some(&form.host.base_uri())) { return Value::with_eq(u.href()) }
    }
    form.node.clone()
}

fn showBusy(form: &Element) {
    let busy = busyForms.with(|b| b.has(&busyKey(form)));
    // Ownership is read against the element: an owned value something stripped is re-applied, one the author has
    // rewritten since is theirs.
    let value = form.getAttribute("aria-busy");
    let owned = ownedBusy.with(|o| o.has(&form.node));
    if owned && value.as_deref().is_some_and(|v| v != "true") { ownedBusy.with(|o| o.delete(&form.node)); }
    else if busy {
        if value.is_none() { form.setAttribute("aria-busy", "true"); ownedBusy.with(|o| o.add(form.node.clone())); }
    } else if owned {
        if value.is_some() { form.removeAttribute("aria-busy") }
        ownedBusy.with(|o| o.delete(&form.node));
    }
}

/// `markFormBusy(form)`: marks the form busy; the returned release is one-shot
fn markFormBusy(form: &Element) -> Rc<dyn Fn()> {
    let key = busyKey(form);
    let entry = busyForms.with(|b| match b.get(&key) {
        Some(e) => e,
        None => { let e = Obj::new(BusyEntry { count: Cell::new(0), forms: RefCell::new(vec![]), seen: port::Set::new() }); b.set(key.clone(), e.clone()); e }
    });
    entry.count.set(entry.count.get() + 1);
    entry.add(form);
    showBusy(form);
    let released = Cell::new(false);
    Rc::new(move || {
        if released.replace(true) { return }
        entry.count.set(entry.count.get() - 1);
        if entry.count.get() > 0 { return }
        busyForms.with(|b| b.delete(&key));
        let forms = entry.forms.borrow().clone();
        for f in &forms { showBusy(f) }
    })
}

/// `claimBusyForm(form)`: the claims' form slot: a (re-)claimed form whose action is busy shows it
fn claimBusyForm(form: &Element) -> R<()> {
    if let Some(entry) = busyForms.with(|b| b.get(&busyKey(form))) { entry.add(form) }
    showBusy(form);
    Ok(())
}

// ---- delegation

/// `handleFormAction(evt, router, actionBase)`: the document-delegation submit handler for router actions, installed
/// when the first action is made on the client. `host` answers about the event's elements.
pub fn handleFormAction(evt: &dyn RootEvent, host: &Rc<dyn ElementHost>, router: &RouterContext, actionBase: &str) -> R<()> {
    if evt.default_prevented() { return Ok(()) }
    let Some(form) = evt.target().map(|node| Element { node, host: host.clone() }) else { return Ok(()) };
    let submitter = evt.submitter().map(|node| Element { node, host: host.clone() });
    let actionRef = match &submitter { Some(s) if s.hasAttribute("formaction") => s.getAttribute("formaction"), _ => form.getAttribute("action") };
    let Some(mut actionRef) = actionRef.filter(|a| !a.is_empty()) else { return Ok(()) };
    let serverAction = !actionRef.starts_with("https://action/");
    if serverAction {
        // normalize server actions
        let url = URL::new(&actionRef, Some(mockBase))?;
        actionRef = (router.parsePath)(&(url.pathname() + &url.search()))?;
        if !actionRef.starts_with(actionBase) { return Ok(()) }
    }
    if form.getAttribute("method").unwrap_or_else(|| "get".into()).to_uppercase() != "POST" {
        return Err(Thrown::new(JsError("Only POST forms are supported for Actions".into())));
    }
    // (a registry miss on a server action's URL is a form bound straight to a server function: 3c's)
    let Some(handler) = findAction(&actionRef)? else { return Ok(()) };
    evt.prevent_default();
    let data = evt.form_data()?;
    let multipart = form.getAttribute("enctype").is_some_and(|e| e.eq_ignore_ascii_case("multipart/form-data"));
    let arg = if multipart { Value::new(FormDataValue(data)) } else {
        let p = port::URLSearchParams::new();
        for (k, v) in data.entries() { p.append(&k, &v) }
        Value::new(SearchParamsValue(p))
    };
    // (the submission's promise: its failure is the submission's error, recorded, a form not throwing)
    let _ = handler.call(&ActionThis { r: router.clone(), f: Some(form) }, &[arg])?.catch(|_| Ok(Next::Value(Value::undefined())));
    Ok(())
}

/// A form's fields as a mutation gets them (multipart forms): the `FormData`
#[derive(Clone)]
pub struct FormDataValue(pub port::FormData);
/// A form's fields as a mutation gets them (other forms): the fields as `URLSearchParams`
#[derive(Clone)]
pub struct SearchParamsValue(pub port::URLSearchParams);
#[cfg(not(limonite))]
impl port::Trace for FormDataValue { fn is_type_tracked() -> bool { false } }
#[cfg(not(limonite))]
impl port::Trace for SearchParamsValue { fn is_type_tracked() -> bool { false } }

/// `findAction(url)`: a rendered action URL in the registry. A server-rendered `.with()` URL is only registered if this
/// client made the same binding; otherwise its base action (the URL without `?args`) is rebound to the rendered
/// arguments, so the submission runs through that action's hooks and is recorded under its base.
fn findAction(url: &str) -> R<Option<FormAction>> {
    if let Some(a) = actions.with(|a| a.borrow().get(url).cloned()) { return Ok(Some(a)) }
    let Some(q) = url.find('?') else { return Ok(None) };
    let Some(base) = actions.with(|a| a.borrow().get(&url[..q]).cloned()) else { return Ok(None) };
    let Some(args) = port::URLSearchParams::parse(&url[q..]).get("args") else { return Ok(None) };
    let Ok(bound) = port::json::parse(&args) else { return Ok(None) };
    let Some(o) = port::Object::from_value(&bound).filter(|o| o.is_array()) else { return Ok(None) };
    let n = o.get(&port::PropertyKey::str("length"))?.to_number() as usize;
    let items: R<Vec<Value>> = (0..n).map(|i| o.get(&port::PropertyKey::str(&i.to_string()))).collect();
    Ok(Some(base.with(&items?)?))
}

/// (Lazuli's) the client's action registered under `url`
pub fn registered(url: &str) -> Option<FormAction> { actions.with(|a| a.borrow().get(url).cloned()) }

/// Wires the action layer into the router's slots once, at the first action
fn installRouterIntegrations() {
    if integrationsInstalled.with(|i| i.replace(true)) { return }
    // (a server's flash decoder is 3c's)
    if !isServer() {
        setRouterFormHandler(Some(Rc::new(handleFormAction)));
        setFormClaimHandler(Some(Rc::new(claimBusyForm)));
    }
}

/// `useSubmissions(fn, filter?)`: the action's settled submissions (a reactive read)
pub fn useSubmissions(f: &FormAction, filter: Option<Rc<dyn Fn(&[Value]) -> bool>>) -> R<Func<dyn Fn() -> R<Vec<Submission>>>> {
    let router = useRouter()?;
    let base = f.0.base.clone();
    let (subs, _) = (router.submissions)()?;
    // Submissions are immutable records, so the same records in the same order are the same list: another action's
    // submissions changing re-runs the filter but must not re-run this list's readers.
    let memo = createMemo(Func::from_rc(Rc::new(move |_| {
        let all = subs.get()?.get::<Array<Value>>();
        let out = Array::<Value>::new();
        all.for_each(|v| { let s = v.get::<Submission>(); if s.url == base && filter.as_ref().is_none_or(|f| f(&s.input)) { out.push(v) } });
        Ok(Value::new(out))
    })), Some(&NodeOptions {
        equals: Some(Some(Func::from_rc(Rc::new(|a: &Value, b: &Value| {
            let (a, b) = (a.get::<Array<Value>>(), b.get::<Array<Value>>());
            Ok(a.len() == b.len() && (0..a.len()).all(|i| match (a.get(i), b.get(i)) { (Some(x), Some(y)) => Key::key(&x) == Key::key(&y), _ => false }))
        })))),
        ..NodeOptions::default()
    }))?;
    Ok(Func::from_rc(Rc::new(move || {
        let a = memo.get()?.get::<Array<Value>>();
        let mut out = Vec::with_capacity(a.len());
        a.for_each(|v| out.push(v.get::<Submission>()));
        Ok(out)
    })))
}

/// `useAction(action)` (deprecated in the TS: call the server function, or a core `action`, directly)
pub fn useAction(a: &FormAction) -> R<Func<dyn Fn(&[Value]) -> R<Promise<Value>>>> {
    let r = useRouter()?;
    let a = a.clone();
    Ok(Func::from_rc(Rc::new(move |args: &[Value]| a.call(&ActionThis { r: r.clone(), f: None }, args))))
}

/// What a run settles with: a result, an error, or nothing worth recording
#[derive(Clone)]
enum Outcome { Nothing, Data(Value), Error(Thrown) }

/// One invocation's state: its outcome, captured inside the body, and whether its transition committed
struct Run {
    this: ActionThis,
    variables: Vec<Value>,
    current: FormAction,
    outcome: RefCell<Option<(Outcome, Vec<SettledHook>)>>,
    committed: Cell<bool>,
    settled: Cell<bool>,
    release: RefCell<Option<Rc<dyn Fn()>>>,
}
impl Run {
    /// The busy release, the submission record and the settled hooks wait for the action's transition to commit,
    /// not just its body: the body's final slice can start reads that hold the transition with the old UI still on
    /// screen. Which comes first varies, so the outcome is captured inside the body and this runs once both are in.
    fn settle(self: &Rc<Run>) -> R<()> {
        let Some((response, hooks)) = self.outcome.borrow().clone() else { return Ok(()) };
        if self.settled.get() || !self.committed.get() { return Ok(()) }
        self.settled.set(true);
        if let Some(r) = self.release.borrow().clone() { r() }
        let router = self.this.r.clone();
        let id = nextId();
        let (result, error) = match &response { Outcome::Data(d) => (Some(d.clone()), None), Outcome::Error(e) => (None, Some(Value::new(e.clone()))), Outcome::Nothing => (None, None) };
        let r2 = router.clone();
        let clear: Func<dyn Fn() -> R<()>> = Func::from_rc(Rc::new(move || {
            let (get, set) = (r2.submissions)()?;
            let _ = get;
            set(WriteArg::Update(Func::from_rc(Rc::new(move |entries: Value| {
                let out = Array::<Value>::new();
                entries.get::<Array<Value>>().for_each(|v| if v.get::<Submission>().id != id { out.push(v) });
                Ok(Value::new(out))
            }))))?;
            Ok(())
        }));
        let (c2, this, variables, current) = (clear.clone(), self.this.clone(), self.variables.clone(), self.current.clone());
        let submission = Submission {
            id, input: self.variables.clone(), url: self.current.0.actionUrl.clone(), result, error, clear,
            retry: Func::from_rc(Rc::new(move || { c2()?; invoke(this.clone(), variables.clone(), current.clone()) })),
        };
        // Book-keeping is intentional: only outcomes worth showing or retrying (a result or an error) enter the
        // submissions list, so the typical void mutation leaves nothing behind. Settled hooks still see every
        // completion, one per invocation.
        if !matches!(response, Outcome::Nothing) {
            let v = Value::new(submission.clone());
            ((router.submissions)()?.1)(WriteArg::Update(Func::from_rc(Rc::new(move |entries: Value| {
                let out = Array::<Value>::new();
                entries.get::<Array<Value>>().for_each(|e| out.push(e));
                out.push(v.clone());
                Ok(Value::new(out))
            }))))?;
        }
        // runs inside the scheduler's effect pass: a throwing hook must not abort the pass (or the hooks after it),
        // so it is reported on its own
        for hook in hooks {
            if let Err(e) = hook(&submission) { crate::utils::rethrowLater(e) }
        }
        Ok(())
    }
    /// The hooks that settle this submission are the ones registered when its body finished
    fn finish(self: &Rc<Run>, response: Outcome) -> R<()> {
        if self.outcome.borrow().is_none() {
            let hooks = self.current.0.settledHooks.borrow().iter().map(|(_, h)| h.clone()).collect();
            *self.outcome.borrow_mut() = Some((response, hooks));
        }
        self.settle()
    }
    /// what the invocation's promise resolves to: the result (a form's error is recorded, a call's thrown)
    fn result(self: &Rc<Run>) -> R<Value> {
        match self.outcome.borrow().as_ref().map(|o| o.0.clone()) {
            Some(Outcome::Data(d)) => Ok(d),
            Some(Outcome::Error(e)) if self.this.f.is_none() => Err(e),
            _ => Ok(Value::undefined()),
        }
    }
}

/// The action body (an async generator in the TS): call the mutation, read its response, `yield`, then apply it
/// inside the transition
struct Body { run: Rc<Run>, stage: Cell<u8>, read: Rc<RefCell<Option<Read>>>, flightBefore: u64 }

/// `ReadResponse`: what the mutation gave, read: its error, or its data with the response's metadata and any
/// single-flight data
#[derive(Clone)]
enum Read { Error(Thrown), Data { data: Value, flight: Option<port::Object>, meta: Option<port::Response> } }
impl Body {
    fn optimistic(&self) -> R<()> {
        let hooks: Vec<SubmitHook> = self.run.current.0.submitHooks.borrow().iter().map(|(_, h)| h.clone()).collect();
        for h in hooks { h(&self.run.variables)? }
        Ok(())
    }
    /// `readResponse(response, error)`: an envelope's value rides in memory beside its metadata; a response the
    /// transport hands over whole carries a body the codec decodes (its value, and any single-flight data); else an
    /// error is the error and a value the data
    fn readResponse(value: Result<Value, Thrown>) -> Result<Read, Promise<Read>> {
        let v = match &value { Ok(x) => x.clone(), Err(e) => Value::new(e.clone()) };
        if let Some(resp) = responseOf(&v) {
            let meta = resp.meta().ok();
            if let Some(e) = resp.envelope.clone() { return Ok(Read::Data { data: e, flight: None, meta }) }
            if resp.hasBody {
                if let Some(p) = responsesOf().and_then(|r| (r.decodePayload)(&resp)) {
                    return Err(p.then(move |(data, flight)| Ok(Next::Value(Read::Data { data, flight, meta })), |e| Ok(Next::Value(Read::Error(e)))));
                }
            }
            return Ok(Read::Data { data: Value::undefined(), flight: None, meta });
        }
        Ok(match value { Ok(v) => Read::Data { data: v, flight: None, meta: None }, Err(e) => Read::Error(e) })
    }
    /// `applyResponse(read, router, metadataHandled)`: the transport's consumer applied a single-flight response's
    /// metadata already; else it is applied here, and a mutation with no header revalidates everything
    fn applyResponse(&self, read: Read) -> R<Outcome> {
        let (data, flight, meta) = match read { Read::Error(e) => return Ok(Outcome::Error(e)), Read::Data { data, flight, meta } => (data, flight, meta) };
        let metadataHandled = flightApplications.with(|f| f.get()) != self.flightBefore;
        if !metadataHandled || meta.is_some() || flight.is_some() {
            let router = &self.run.this.r;
            let navigate = (router.navigatorFactory)(None)?;
            applyServerResponse(meta.as_ref(), Some(router), Some(&navigate), true, flight.as_ref())?;
        }
        Ok(if data.is_undefined() || data.is_null() { Outcome::Nothing } else { Outcome::Data(data) })
    }
}
impl ActionGenerator for Body {
    fn next(&self, _v: Value) -> R<GenResult> {
        match self.stage.replace(self.stage.get() + 1) {
            0 => {
                // try { optimistic(); value = await call() } catch (e) { the body's own failure }
                if let Err(e) = self.optimistic() { self.run.finish(Outcome::Error(e.clone()))?; return Err(e) }
                let called = (self.run.current.0.f)(&self.run.variables);
                let (p, res) = Promise::<GenStep>::with_resolvers();
                let read = self.read.clone();
                let landed = Rc::new(move |r: Result<Read, Promise<Read>>| match r {
                    Ok(o) => { *read.borrow_mut() = Some(o); res.resolve(GenStep::Yield(Value::undefined())) }
                    Err(p) => { let (read, res) = (read.clone(), res.clone()); let _ = p.then_ok(move |o| { *read.borrow_mut() = Some(o); res.resolve(GenStep::Yield(Value::undefined())); Ok(Next::Value(Value::undefined())) }); }
                });
                match called {
                    Ok(v) if isThenable(&v) => {
                        let Flight::Promise(q) = v.get::<Flight>() else { unreachable!() };
                        let l2 = landed.clone();
                        let _ = q.then(move |v| { landed(Self::readResponse(Ok(v))); Ok(Next::Value(Value::undefined())) },
                                       move |e| { l2(Self::readResponse(Err(e))); Ok(Next::Value(Value::undefined())) });
                    }
                    other => landed(Self::readResponse(other)),
                }
                Ok(GenResult::Async(p))
            }
            _ => {
                let read = self.read.borrow_mut().take().unwrap_or(Read::Data { data: Value::undefined(), flight: None, meta: None });
                // Apply inside the transition so the default revalidation's refetch and the release of the caller's
                // optimistic writes commit as one frame
                match self.applyResponse(read) {
                    Ok(response) => {
                        self.run.finish(response.clone())?;
                        Ok(GenResult::Sync(GenStep::Done(match response { Outcome::Data(d) => d, _ => Value::undefined() })))
                    }
                    Err(e) => { self.run.finish(Outcome::Error(e.clone()))?; Err(e) }
                }
            }
        }
    }
    fn throw(&self, e: Thrown) -> R<GenResult> {
        // a failure outside the mutation still settles, with the error recorded
        self.run.finish(Outcome::Error(e.clone()))?;
        Err(e)
    }
}

/// `invoke.call(this, variables, current)`
fn invoke(this: ActionThis, variables: Vec<Value>, current: FormAction) -> R<Promise<Value>> {
    let run = Rc::new(Run { this, variables, current, outcome: RefCell::new(None), committed: Cell::new(false), settled: Cell::new(false), release: RefCell::new(None) });
    // The transport consumer is awaited before a single-flight mutation resolves, so a counter delta over the call
    // tells whether this action's metadata was already applied.
    let flightBefore = flightApplications.with(|f| f.get());
    let r2 = run.clone();
    let body = action(move |_: ()| Ok(Rc::new(Body { run: r2.clone(), stage: Cell::new(0), read: Rc::new(RefCell::new(None)), flightBefore }) as Rc<dyn ActionGenerator>));
    if let Some(f) = &run.this.f { *run.release.borrow_mut() = Some(markFormBusy(f)) }
    let pending = match body(()) {
        Ok(p) => p,
        // refused before a transition began: nothing will commit
        Err(e) => { if let Some(r) = run.release.borrow().clone() { r() } return Err(e) }
    };
    // Registered unowned, synchronously after the invocation, this lands on the action's own transition (or the outer
    // one a nested call joined) and fires at its commit, failures included.
    let r3 = run.clone();
    onSettled(Func::from_rc(Rc::new(move || { r3.committed.set(true); r3.settle()?; Ok(None) })))?;
    // The returned promise still means "the body finished": an outer action composing this one is the transition that
    // has to commit, so it cannot wait for the commit.
    let (ok, err) = (run.clone(), run);
    Ok(pending.then(
        move |_| ok.result().map(Next::Value),
        move |e| { err.finish(Outcome::Error(e))?; err.result().map(Next::Value) },
    ))
}

impl FormAction {
    /// `action.url`: what a `<form action>` names (`https://action/<name>`, with `?args` once bound)
    pub fn url(&self) -> &str { &self.0.url }
    /// the action's base URL (what `useSubmissions` filters by)
    pub fn base(&self) -> &str { &self.0.base }
    /// `String(action)`: its URL (a client action needs a name to be rendered)
    pub fn to_url(&self) -> R<String> {
        if self.0.url.is_empty() { return Err(Thrown::new(JsError("Client Actions need explicit names if server rendered".into()))) }
        Ok(self.0.url.clone())
    }
    /// `action.call({ r, f }, ...args)`: a submission
    pub fn call(&self, this: &ActionThis, args: &[Value]) -> R<Promise<Value>> {
        let mut variables = self.0.bound.clone();
        variables.extend(args.iter().cloned());
        invoke(this.clone(), variables, self.clone())
    }
    /// `action.with(...args)`: these arguments bound before the submission's
    pub fn with(&self, args: &[Value]) -> R<FormAction> {
        let mut bound = self.0.bound.clone();
        bound.extend(args.iter().cloned());
        let uri = URL::new(&self.0.url, Some(mockBase))?;
        // the server prepends `args` to the submitted arguments, so it must carry the whole binding
        uri.search_params().set("args", &hashKey(&bound)?);
        let origin = uri.origin();
        let url = (if origin == "https://action" { origin } else { String::new() }) + &uri.pathname() + &uri.search();
        Ok(toAction(self.0.f.clone(), self.0.actionUrl.clone(), url, bound, self.0.base.clone(), self.0.submitHooks.clone(), self.0.settledHooks.clone()))
    }
    /// `action.onSubmit(hook)`: removed with the owner it was added under
    pub fn onSubmit(&self, hook: SubmitHook) -> R<FormAction> {
        let id = nextId();
        self.0.submitHooks.borrow_mut().push((id, hook));
        if getOwner().is_some() { let h = self.0.submitHooks.clone(); onCleanup(disposable(move || { h.borrow_mut().retain(|e| e.0 != id); Ok(()) }))?; }
        Ok(self.clone())
    }
    /// `action.onSettled(hook)`: removed with the owner it was added under
    pub fn onSettled(&self, hook: SettledHook) -> R<FormAction> {
        let id = nextId();
        self.0.settledHooks.borrow_mut().push((id, hook));
        if getOwner().is_some() { let h = self.0.settledHooks.clone(); onCleanup(disposable(move || { h.borrow_mut().retain(|e| e.0 != id); Ok(()) }))?; }
        Ok(self.clone())
    }
    /// the same action (JS's `===`)
    pub fn same(&self, other: &FormAction) -> bool { Rc::ptr_eq(&self.0, &other.0) }
}
#[cfg(not(limonite))]
impl port::Trace for FormAction { fn is_type_tracked() -> bool { false } }

/// `toAction(invoke, url, boundArgs, base, submitHooks, settledHooks)`
fn toAction(f: Mutation, actionUrl: String, url: String, bound: Vec<Value>, base: String, submitHooks: Hooks<SubmitHook>, settledHooks: Hooks<SettledHook>) -> FormAction {
    let a = FormAction(Rc::new(ActionData { f, actionUrl, url: url.clone(), base, bound, submitHooks, settledHooks }));
    installRouterIntegrations();
    if !isServer() {
        actions.with(|m| m.borrow_mut().insert(url.clone(), a.clone()));
        // Only remove the registration if it still belongs to this instance: a re-created action may have registered
        // itself under the same URL since.
        if getOwner().is_some() {
            let me = a.clone();
            let _ = onCleanup(disposable(move || {
                actions.with(|m| { let mut m = m.borrow_mut(); if m.get(&url).is_some_and(|x| x.same(&me)) { m.remove(&url); } });
                Ok(())
            }));
        }
    }
    a
}

/// `formAction(fn, name | { name })`'s options. (The TS names an unnamed client action by a hash of its source;
/// a Rust function has none: an action is named, or given its URL. A mutation that is a server function brings its
/// URL: lazuli-server's, 3c.)
#[derive(Clone, Default)]
pub struct ActionOptions { pub name: Option<String>, pub url: Option<String> }

/// `formAction(fn, options)`: a form action from a mutation (a server function or any async function)
pub fn formAction(f: Mutation, options: ActionOptions) -> FormAction {
    let url = options.url.clone().or_else(|| options.name.as_ref().map(|n| format!("https://action/{n}"))).unwrap_or_default();
    toAction(f, url.clone(), url.clone(), vec![], url, Rc::new(RefCell::new(vec![])), Rc::new(RefCell::new(vec![])))
}
/// `hashString(s)`: what the TS names an unnamed client action by (the hash of its source); the JS edge uses it
pub fn hashString(s: &str) -> i32 { s.encode_utf16().fold(0i32, |a, b| a.wrapping_shl(5).wrapping_sub(a).wrapping_add(b as i32)) }
