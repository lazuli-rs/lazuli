//! The router's links in Blitz, headless: plain `<a href>` elements the renderer claims (`aria-current`,
//! `data-active` from the router), and a click on one navigating in the app through the document's listeners.
#![allow(non_snake_case)]
use lazuli_blitz::render::{node_value, renderer};
use lazuli_blitz::{headless, Host};
use lazuli_router::routers::factory::{createRouter, RouterConfig, RouterProps};
use lazuli_router::routers::history::memoryHistory;
use lazuli_router::types::{RouteComponent, RouteDefinition, RoutePath, RouteSectionProps};
use lazuli_signals::core::R;
use lazuli_signals::signals::Accessor;
use port::{Func, Object, Value};
use std::rc::Rc;

fn text(s: &str) -> Value { Value::with_eq(s.to_string()) }

#[test]
fn links_carry_state_and_a_click_navigates() {
    let host = Host::new();
    let r = renderer(&host);

    // a page: <p>{name}</p>
    let page = |r: &lazuli_universal::Renderer, name: &'static str| {
        let r = r.clone();
        RouteComponent::Rust(Func::from_rc(Rc::new(move |_: &RouteSectionProps| -> R<Value> {
            let p = r.createElement("p", None)?;
            r.insertNode(&p, &r.createTextNode(name)?, &Value::undefined())?;
            Ok(p)
        })))
    };
    let route = |path: &str, component| RouteDefinition { key: Object::new().to_value(), path: Some(RoutePath::One(path.into())), component: Some(component), matchFilters: None, preload: None, children: None, search: None, info: None };
    let routes = vec![route("/", page(&r, "home")), route("/about", page(&r, "about"))];
    let inst = createRouter(RouterConfig {
        routes, base: None, history: Some(memoryHistory("/").history), preload: None, singleFlight: None,
        transformUrl: None, explicitLinks: false, actionBase: None, links: None, preloadLinks: vec![], scrollRestoration: None,
    }).unwrap();

    // the root layout: <nav><a href="/">Home</a><a href="/about">About</a>{props.children}</nav>
    let r2 = r.clone();
    let layout = RouteComponent::Rust(Func::from_rc(Rc::new(move |props: &RouteSectionProps| -> R<Value> {
        let nav = r2.createElement("nav", None)?;
        for (href, label) in [("/", "Home"), ("/about", "About")] {
            let a = r2.createElement("a", None)?;
            r2.setProp(&a, "href", text(href), &Value::undefined())?;
            r2.insertNode(&a, &r2.createTextNode(label)?, &Value::undefined())?;
            r2.insertNode(&nav, &a, &Value::undefined())?;
        }
        let children = props.children.clone();
        r2.insert(&nav, Value::new::<Accessor>(Func::from_rc(Rc::new(move || children()))), Value::null(), Value::undefined(), None)?;
        Ok(nav)
    })));
    let component = inst.component.clone();
    let root = node_value(&host, host.root());
    let dispose = r.render(&Func::from_rc(Rc::new(move || component(RouterProps { children: Some(layout.clone()), url: None }))), &root).unwrap();
    let settle = |h: &Host| for _ in 0..5 { headless::settle(h) };
    settle(&host);

    let body = |h: &Host| { let d = h.read(); d.get_node(h.root()).unwrap().text_content() };
    let anchors = |h: &Host| {
        let d = h.read();
        let nav = d.get_node(h.root()).unwrap().children[0];
        d.get_node(nav).unwrap().children.iter().copied().filter(|c| d.get_node(*c).unwrap().element_data().is_some_and(|e| &*e.name.local == "a")).collect::<Vec<_>>()
    };
    let attr = |h: &Host, id, name: &str| h.read().get_node(id).unwrap().element_data().unwrap().attr(blitz_dom::LocalName::from(name)).map(str::to_string);
    let [home, about] = anchors(&host)[..] else { panic!("two links") };
    assert_eq!(body(&host), "HomeAbouthome");
    assert_eq!(attr(&host, home, "aria-current").as_deref(), Some("page"));
    assert_eq!(attr(&host, about, "aria-current"), None);

    headless::layout(&host, 320, 100);
    headless::click(&host, about);
    settle(&host);
    assert_eq!(body(&host), "HomeAboutabout");
    assert_eq!(attr(&host, about, "aria-current").as_deref(), Some("page"));
    assert!(attr(&host, about, "data-active").is_some());
    assert_eq!(attr(&host, home, "aria-current"), None);

    dispose().unwrap();
    settle(&host);
}
