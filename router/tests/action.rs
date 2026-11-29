//! Solid Router's `test/data/action.spec.ts`, natively (its core: making, binding and running actions, their
//! submissions and hooks, the registry, `aria-busy`, the submit handler). The TS's spec mocks the routing and utils
//! modules, which can't reach the port's: here a router context is made for the test (`createRouterContext` over a
//! signal) and provided in a root, and forms are a fake renderer's elements. Not here: the server-action tests
//! (forms posted to server functions with no action in the graph: 3c) and the name a hash of the source gives an
//! unnamed client action (a Rust function has no source text: the JS edge names it so).
use lazuli::signals::core::context::setContext;
use lazuli::signals::core::owner::{createRoot, getOwner};
use lazuli::signals::core::r#async::Flight;
use lazuli::signals::core::R;
use lazuli::signals::signals::createSignal;
use lazuli::universal::claims::{Element, ElementHost, RootEvent};
use lazuli_router::data::action::*;
use lazuli_router::routing::{createRouterContext, RouterContext, RouterContextObj, RouterContextOptions};
use lazuli_router::types::{LocationChange, LocationWrite, RouterIntegration, RouterUtilsPartial, Submission, WriteValue};
use port::{test_async, Array, Func, Object, Promise, Resolvers, Value};
use std::cell::RefCell;
use std::rc::Rc;

fn text(s: &str) -> Value { Value::with_eq(s.to_string()) }
fn resolved(v: Value) -> Value { Value::new(Flight::Promise(Promise::resolve(v))) }
fn mutation(f: impl Fn(&[Value]) -> R<Value> + 'static) -> Mutation { Func::from_rc(Rc::new(f)) }
fn named(name: &str, f: impl Fn(&[Value]) -> R<Value> + 'static) -> FormAction { formAction(mutation(f), ActionOptions { name: Some(name.into()), url: None }) }

/// a router context over a plain signal (the TS's `createMockRouter`), made in a root that provides it, and the
/// root's dispose
fn router() -> (RouterContext, Rc<dyn Fn() -> R<()>>) {
    createRoot(|dispose| {
        let (get, set) = createSignal(Value::new(String::from("/")), None);
        let integration = RouterIntegration {
            get: Func::from_rc(Rc::new(move || Ok(LocationChange { value: get.get()?.get::<String>(), ..Default::default() }))),
            set: Func::from_rc(Rc::new(move |w: LocationWrite| { if let WriteValue::Path(p) = w.value { set(lazuli::signals::core::types::WriteArg::Value(Value::new(p)))?; } Ok(()) })),
            settled: None, utils: RouterUtilsPartial::default(), paramsWrapper: None, queryWrapper: None,
        };
        let r = createRouterContext(integration, Func::from_rc(Rc::new(|| Ok(vec![]))), None, RouterContextOptions::default())?;
        setContext(&RouterContextObj(), Some(Value::new(r.clone())), getOwner())?;
        Ok((r, dispose))
    }, None, false).unwrap()
}
fn submissions(r: &RouterContext) -> Vec<Submission> {
    let a = ((r.submissions)().unwrap().0).get().unwrap().get::<Array<Value>>();
    let mut out = vec![];
    a.for_each(|v| out.push(v.get::<Submission>()));
    out
}
async fn wait(p: Promise<Value>) -> R<Value> { p.await }
/// lets the transitions commit (their settle runs on the event loop)
async fn settle() { for _ in 0..5 { let _ = Promise::<Value>::resolve(Value::undefined()).await; } }

#[test]
fn urls_and_binding() {
    let a = named("test-action", |_| Ok(resolved(text("x"))));
    assert_eq!(a.url(), "https://action/test-action");
    assert!(registered("https://action/test-action").is_some_and(|r| r.same(&a)));
    let b = a.with(&[Value::with_eq(1.0)]).unwrap();
    assert_eq!(b.url(), "https://action/test-action?args=%5B1%5D");
    assert_eq!(b.base(), "https://action/test-action");
    // a chained `.with` url carries every bound argument
    let c = b.with(&[text("x")]).unwrap();
    assert_eq!(c.url(), "https://action/test-action?args=%5B1%2C%22x%22%5D");
}

#[test]
fn an_owner_unregisters_its_action() {
    let (older, newer) = (Rc::new(RefCell::new(None)), Rc::new(RefCell::new(None)));
    let o = older.clone();
    let d1 = createRoot(|d| { *o.borrow_mut() = Some(named("same-url", |_| Ok(Value::undefined()))); Ok(d) }, None, false).unwrap();
    let n = newer.clone();
    let d2 = createRoot(|d| { *n.borrow_mut() = Some(named("same-url", |_| Ok(Value::undefined()))); Ok(d) }, None, false).unwrap();
    // disposing an older owner doesn't unregister a newer action with the same URL
    d1().unwrap();
    assert!(registered("https://action/same-url").is_some_and(|r| r.same(newer.borrow().as_ref().unwrap())));
    d2().unwrap();
    assert!(registered("https://action/same-url").is_none());
}

#[test]
fn runs_and_records_submissions() {
    test_async(async {
        let (r, _dispose) = router();
        let a = named("run", |args| Ok(resolved(text(&format!("processed: {}", args[0].as_string().unwrap())))));
        let settled: Rc<RefCell<Vec<Option<String>>>> = Rc::new(RefCell::new(vec![]));
        let s2 = settled.clone();
        a.onSettled(Rc::new(move |s: &Submission| { s2.borrow_mut().push(s.result.as_ref().and_then(|v| v.as_string())); Ok(()) })).unwrap();
        let out = wait(a.call(&ActionThis { r: r.clone(), f: None }, &[text("data")]).unwrap()).await.unwrap();
        assert_eq!(out.as_string().unwrap(), "processed: data");
        settle().await;
        let subs = submissions(&r);
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0].url, "https://action/run");
        assert_eq!(subs[0].result.as_ref().and_then(|v| v.as_string()).unwrap(), "processed: data");
        assert_eq!(*settled.borrow(), vec![Some("processed: data".to_string())]);
        // clear() takes it out
        (subs[0].clear)().unwrap();
        settle().await;
        assert!(submissions(&r).is_empty());
    });
}

#[test]
fn records_errors_and_void_results() {
    test_async(async {
        let (r, _dispose) = router();
        let failing = named("fails", |_| Ok(Value::new(Flight::Promise(Promise::reject(port::Thrown::new(port::TypeError("nope".into())))))));
        let e = wait(failing.call(&ActionThis { r: r.clone(), f: None }, &[]).unwrap()).await;
        assert!(e.is_err(), "a call (no form) rejects with the error");
        settle().await;
        assert!(submissions(&r).iter().any(|s| s.error.is_some()));
        // a void action settles its hooks but records nothing
        let void = named("void", |_| Ok(resolved(Value::undefined())));
        let fired = Rc::new(RefCell::new(0));
        let f2 = fired.clone();
        void.onSettled(Rc::new(move |_| { *f2.borrow_mut() += 1; Ok(()) })).unwrap();
        let before = submissions(&r).len();
        wait(void.call(&ActionThis { r: r.clone(), f: None }, &[]).unwrap()).await.unwrap();
        settle().await;
        assert_eq!(*fired.borrow(), 1);
        assert_eq!(submissions(&r).len(), before);
    });
}

#[test]
fn on_submit_runs_before_the_mutation_settles() {
    test_async(async {
        let (r, _dispose) = router();
        let log = Rc::new(RefCell::new(vec![]));
        let (l1, l2) = (log.clone(), log.clone());
        let a = named("submit-hook", move |_| { l1.borrow_mut().push("mutation"); Ok(resolved(text("ok"))) });
        a.onSubmit(Rc::new(move |args: &[Value]| { l2.borrow_mut().push(if args[0].as_string().as_deref() == Some("in") { "submit in" } else { "submit ?" }); Ok(()) })).unwrap();
        wait(a.call(&ActionThis { r, f: None }, &[text("in")]).unwrap()).await.unwrap();
        assert_eq!(*log.borrow(), vec!["submit in", "mutation"]);
    });
}

#[test]
fn use_submissions_filters_by_action() {
    test_async(async {
        let (r, _dispose) = router();
        let (one, two) = (named("one", |_| Ok(resolved(text("1")))), named("two", |_| Ok(resolved(text("2")))));
        let this = ActionThis { r: r.clone(), f: None };
        wait(one.call(&this, &[text("a")]).unwrap()).await.unwrap();
        wait(two.call(&this, &[text("b")]).unwrap()).await.unwrap();
        wait(one.call(&this, &[text("c")]).unwrap()).await.unwrap();
        settle().await;
        let (o1, o2) = (one.clone(), one.clone());
        let read = createRoot(move |_| {
            setContext(&RouterContextObj(), Some(Value::new(this.r.clone())), getOwner())?;
            let all = useSubmissions(&o1, None)?;
            let only_c = useSubmissions(&o2, Some(Rc::new(|input: &[Value]| input[0].as_string().as_deref() == Some("c"))))?;
            Ok((all, only_c))
        }, None, false).unwrap();
        assert_eq!(read.0().unwrap().len(), 2);
        assert_eq!(read.1().unwrap().len(), 1);
    });
}

/// a form: a fake renderer's element whose attributes are kept
#[derive(Default)]
struct Host { attrs: RefCell<Vec<(Value, Vec<(String, String)>)>> }
impl Host {
    fn form(self: &Rc<Self>, attrs: &[(&str, &str)]) -> Element {
        let n = Object::new().to_value();
        self.attrs.borrow_mut().push((n.clone(), attrs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()));
        Element { node: n, host: self.clone() }
    }
}
impl ElementHost for Host {
    fn tag(&self, _: &Value) -> String { "form".into() }
    fn get_attribute(&self, n: &Value, name: &str) -> Option<String> {
        self.attrs.borrow().iter().find(|(m, _)| m.same(n)).and_then(|(_, a)| a.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone()))
    }
    fn set_attribute(&self, n: &Value, name: &str, value: &str) {
        if let Some((_, a)) = self.attrs.borrow_mut().iter_mut().find(|(m, _)| m.same(n)) { a.retain(|(k, _)| k != name); a.push((name.into(), value.into())) }
    }
    fn remove_attribute(&self, n: &Value, name: &str) {
        if let Some((_, a)) = self.attrs.borrow_mut().iter_mut().find(|(m, _)| m.same(n)) { a.retain(|(k, _)| k != name) }
    }
    fn is_connected(&self, _: &Value) -> bool { true }
    fn base_uri(&self) -> String { "https://example.com/".into() }
    fn origin(&self) -> String { "https://example.com".into() }
}
fn deferred() -> (Value, Resolvers<Value>) {
    let slot: Rc<RefCell<Option<Resolvers<Value>>>> = Rc::new(RefCell::new(None));
    let s2 = slot.clone();
    let p = Promise::new(move |r| *s2.borrow_mut() = Some(r));
    let r = slot.borrow_mut().take().unwrap();
    (Value::new(Flight::Promise(p)), r)
}

#[test]
fn a_form_is_busy_while_its_action_runs() {
    test_async(async {
        let (r, _dispose) = router();
        let host = Rc::new(Host::default());
        let gate: Rc<RefCell<Option<Resolvers<Value>>>> = Rc::new(RefCell::new(None));
        let g = gate.clone();
        let a = named("busy", move |_| { let (p, res) = deferred(); *g.borrow_mut() = Some(res); Ok(p) });
        let form = host.form(&[("action", "https://action/busy"), ("method", "post")]);
        let done = a.call(&ActionThis { r: r.clone(), f: Some(form.clone()) }, &[]).unwrap();
        assert_eq!(form.getAttribute("aria-busy").as_deref(), Some("true"));
        gate.borrow().as_ref().unwrap().resolve(text("ok"));
        wait(done).await.unwrap();
        settle().await;
        assert_eq!(form.getAttribute("aria-busy"), None, "released at the commit");
        // a programmatic (formless) call touches no form
        let done = a.call(&ActionThis { r, f: None }, &[]).unwrap();
        assert_eq!(form.getAttribute("aria-busy"), None);
        gate.borrow().as_ref().unwrap().resolve(text("ok"));
        wait(done).await.unwrap();
    });
}

/// a submit of `form` (by `submitter`), its fields `fields`
struct Submit { form: Value, submitter: Option<Value>, fields: Vec<(String, String)>, prevented: RefCell<bool> }
impl RootEvent for Submit {
    fn default_prevented(&self) -> bool { *self.prevented.borrow() }
    fn button(&self) -> i32 { 0 }
    fn modified(&self) -> bool { false }
    fn path(&self) -> Vec<Value> { vec![self.form.clone()] }
    fn prevent_default(&self) { *self.prevented.borrow_mut() = true }
    fn submitter(&self) -> Option<Value> { self.submitter.clone() }
    fn form_data(&self) -> R<port::FormData> {
        let d = port::FormData::new();
        for (k, v) in &self.fields { d.append(k, v) }
        Ok(d)
    }
}

#[test]
fn the_submit_handler_runs_the_registered_action() {
    test_async(async {
        let (r, _dispose) = router();
        let host: Rc<Host> = Rc::new(Host::default());
        let got: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(vec![]));
        let g = got.clone();
        let _a = named("submit", move |args| {
            if args[0].is::<SearchParamsValue>() { g.borrow_mut().push(args[0].get::<SearchParamsValue>().0.get("title").unwrap_or_default()) }
            Ok(resolved(Value::undefined()))
        });
        let dyn_host: Rc<dyn ElementHost> = host.clone();
        // a registered action: invoked with the form's fields, the event prevented
        let form = host.form(&[("action", "https://action/submit"), ("method", "post")]);
        let e = Submit { form: form.node.clone(), submitter: None, fields: vec![("title".into(), "milk".into())], prevented: RefCell::new(false) };
        handleFormAction(&e, &dyn_host, &r, "/_server").unwrap();
        assert!(*e.prevented.borrow());
        settle().await;
        assert_eq!(*got.borrow(), vec!["milk".to_string()]);
        // a form without a registered action is left to the browser
        let other = host.form(&[("action", "https://action/nothing-here"), ("method", "post")]);
        let e = Submit { form: other.node.clone(), submitter: None, fields: vec![], prevented: RefCell::new(false) };
        handleFormAction(&e, &dyn_host, &r, "/_server").unwrap();
        assert!(!*e.prevented.borrow());
        // the submitter's formaction wins over the form's action
        let plain = host.form(&[("method", "post")]);
        let button = host.form(&[("formaction", "https://action/submit")]);
        let e = Submit { form: plain.node.clone(), submitter: Some(button.node.clone()), fields: vec![("title".into(), "eggs".into())], prevented: RefCell::new(false) };
        handleFormAction(&e, &dyn_host, &r, "/_server").unwrap();
        settle().await;
        assert_eq!(*got.borrow(), vec!["milk".to_string(), "eggs".to_string()]);
        // a GET form is refused
        let get = host.form(&[("action", "https://action/submit")]);
        let e = Submit { form: get.node.clone(), submitter: None, fields: vec![], prevented: RefCell::new(false) };
        assert!(handleFormAction(&e, &dyn_host, &r, "/_server").is_err());
    });
}
