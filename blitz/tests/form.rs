//! A form bound to an action, in Blitz, headless: Blitz submits it (its fields, as it reads them from the form), the
//! host delivers that as the document's `submit`, and the router's action runs with them; the form is `aria-busy`
//! until the action settles, and the submission's result shows.
#![allow(non_snake_case)]
use lazuli_blitz::render::{node_value, renderer};
use lazuli_blitz::{headless, Host};
use lazuli_router::data::action::{formAction, useSubmissions, ActionOptions, SearchParamsValue};
use lazuli_router::routers::factory::{createRouter, RouterConfig, RouterProps};
use lazuli_router::routers::history::memoryHistory;
use lazuli_router::types::{RouteComponent, RouteDefinition, RoutePath, RouteSectionProps};
use lazuli_signals::core::r#async::Flight;
use lazuli_signals::core::R;
use lazuli_signals::signals::Accessor;
use port::{Func, Object, Promise, Value};
use std::rc::Rc;

fn text(s: &str) -> Value { Value::with_eq(s.to_string()) }

#[test]
fn a_form_submits_to_its_action() {
    let host = Host::new();
    let r = renderer(&host);
    let add = formAction(Func::from_rc(Rc::new(|args: &[Value]| -> R<Value> {
        let title = if args[0].is::<SearchParamsValue>() { args[0].get::<SearchParamsValue>().0.get("title").unwrap_or_default() } else { "?".into() };
        Ok(Value::new(Flight::Promise(Promise::resolve(text(&format!("added {title}"))))))
    })), ActionOptions { name: Some("add".into()), url: None });

    // the page: <form action={add} method="post"><input name="title" value="milk"><button type="submit">Add</button></form><p>{result}</p>
    let (r2, a2) = (r.clone(), add.clone());
    let page = RouteComponent::Rust(Func::from_rc(Rc::new(move |_: &RouteSectionProps| -> R<Value> {
        let r = &r2;
        let main = r.createElement("main", None)?;
        let form = r.createElement("form", None)?;
        r.setProp(&form, "action", text(a2.url()), &Value::undefined())?;
        r.setProp(&form, "method", text("post"), &Value::undefined())?;
        let input = r.createElement("input", None)?;
        r.setProp(&input, "name", text("title"), &Value::undefined())?;
        r.setProp(&input, "value", text("milk"), &Value::undefined())?;
        let button = r.createElement("button", None)?;
        r.setProp(&button, "type", text("submit"), &Value::undefined())?;
        r.insertNode(&button, &r.createTextNode("Add")?, &Value::undefined())?;
        r.insertNode(&form, &input, &Value::undefined())?;
        r.insertNode(&form, &button, &Value::undefined())?;
        let p = r.createElement("p", None)?;
        let subs = useSubmissions(&a2, None)?;
        let shown: Func<dyn Fn() -> R<Value>> = Func::from_rc(Rc::new(move || {
            let last = subs()?.last().and_then(|s| s.result.clone()).and_then(|v| v.as_string()).unwrap_or_default();
            Ok(text(&last))
        }));
        r.insert(&p, Value::new::<Accessor>(shown), Value::null(), Value::undefined(), None)?;
        r.insertNode(&main, &form, &Value::undefined())?;
        r.insertNode(&main, &p, &Value::undefined())?;
        Ok(main)
    })));
    let routes = vec![RouteDefinition { key: Object::new().to_value(), path: Some(RoutePath::One("/".into())), component: Some(page), matchFilters: None, preload: None, children: None, search: None, info: None }];
    let inst = createRouter(RouterConfig {
        routes, base: None, history: Some(memoryHistory("/").history), preload: None, singleFlight: None,
        transformUrl: None, explicitLinks: false, actionBase: None, links: None, preloadLinks: vec![], scrollRestoration: None,
    }).unwrap();
    let component = inst.component.clone();
    let root = node_value(&host, host.root());
    let dispose = r.render(&Func::from_rc(Rc::new(move || component(RouterProps { children: None, url: None }))), &root).unwrap();
    let settle = |h: &Host| for _ in 0..8 { headless::settle(h) };
    settle(&host);

    let find = |h: &Host, tag: &str| {
        let d = h.read();
        let mut stack = vec![h.root()];
        while let Some(id) = stack.pop() {
            let n = d.get_node(id).unwrap();
            if n.element_data().is_some_and(|e| &*e.name.local == tag) { return id }
            stack.extend(n.children.iter().rev().copied());
        }
        panic!("no <{tag}>")
    };
    let attr = |h: &Host, id, name: &str| h.read().get_node(id).unwrap().element_data().unwrap().attr(blitz_dom::LocalName::from(name)).map(str::to_string);
    let content = |h: &Host, id| h.read().get_node(id).unwrap().text_content();
    let (form, button, p) = (find(&host, "form"), find(&host, "button"), find(&host, "p"));
    assert_eq!(content(&host, p), "");

    headless::layout(&host, 320, 200);
    headless::click(&host, button);
    assert_eq!(attr(&host, form, "aria-busy").as_deref(), Some("true"), "busy while the action runs");
    settle(&host);
    assert_eq!(content(&host, p), "added milk");
    assert_eq!(attr(&host, form, "aria-busy"), None, "released when it settles");

    dispose().unwrap();
    settle(&host);
}
