//! `routes!`, natively: the route definitions it gives, its typed `paths`, its params structs, the status of a URL
#![allow(non_snake_case)]
use lazuli::{Value, R};
use lazuli_router::app::{status_of, RouteParams};
use lazuli_router::routers::factory::RouterConfig;
use lazuli_router::types::{NavigateTo, RouteChildren, RoutePath, RouteSectionProps};
use lazuli_router::routes;

fn Home() -> R<Value> { Ok(Value::undefined()) }
fn Page() -> R<Value> { Ok(Value::undefined()) }
fn Layout(props: &RouteSectionProps) -> R<Value> { (props.children)() }

mod app {
    use super::*;
    routes! {
        Layout {
            "/" => Home,
            "/todos/:id" (id: int) => Page,
            "/about" => Page,
            "/users/:id" => Layout {
                "/" => Page,
                "/settings" => Page,
            },
            "/limonite" => Page,
            "/limonite/crates" => Page,
            "/limonite/crates/:crate" => Page,
            "/files/*path" => Page,
            "/lang/:lang" (lang: ["en", "fr"]) => Page,
            #[when(|| false)] "/hidden" => Page,
            #[not_found] "/*rest" => Page,
        }
    }
}

#[test]
fn definitions() {
    let rs = app::routes();
    let paths: Vec<String> = rs.iter().map(|r| match &r.path { Some(RoutePath::One(p)) => p.clone(), _ => "-".into() }).collect();
    // (`#[when(|| false)]` without a fallback: not there)
    assert_eq!(paths, ["/", "/todos/:id", "/about", "/users/:id", "/limonite", "/limonite/crates", "/limonite/crates/:crate", "/files/*path", "/lang/:lang", "/*rest"]);
    assert!(matches!(&rs[3].children, Some(RouteChildren::Many(c)) if c.len() == 2));
    assert!(rs[1].matchFilters.is_some());
}

#[test]
fn typed_paths() {
    assert_eq!(app::paths::root().to_string(), "/");
    assert_eq!(app::paths::todos(3).to_string(), "/todos/3");
    assert_eq!(app::paths::about().to_string(), "/about");
    assert_eq!(app::paths::users("ann").to_string(), "/users/ann");
    assert_eq!(app::paths::users(7).settings().to_string(), "/users/7/settings");
    assert_eq!(app::paths::limonite().crates().to_string(), "/limonite/crates");
    assert_eq!(app::paths::limonite().crates().crate_("limonite-port").to_string(), "/limonite/crates/limonite-port");
    assert_eq!(app::paths::files("a/b c").to_string(), "/files/a/b%20c");
    assert!(matches!(NavigateTo::from(app::paths::about()), NavigateTo::Path(p) if p == "/about"));
}

#[test]
fn params_and_status() {
    let o = port::Object::new();
    o.set(&port::PropertyKey::str("id"), Value::with_eq("12".to_string())).unwrap();
    assert_eq!(app::paths::TodosParams::from_params(&o).unwrap(), app::paths::TodosParams { id: 12 });
    // the router made (as <Router/> makes it), the status of a URL
    lazuli_router::app::instance(RouterConfig::default, app::routes).unwrap();
    assert_eq!(status_of("/about").unwrap(), 200);
    assert_eq!(status_of("/nowhere").unwrap(), 404);
    assert_eq!(status_of("/todos/x").unwrap(), 404);
}

#[test]
fn deep_link_paths() {
    use lazuli_router::app::deep_link_path;
    assert_eq!(deep_link_path("myapp://todos/3").as_deref(), Some("/todos/3"));
    assert_eq!(deep_link_path("myapp://about").as_deref(), Some("/about"));
    assert_eq!(deep_link_path("myapp://").as_deref(), Some("/"));
    assert_eq!(deep_link_path("myapp:/todos/3?x=1#h").as_deref(), Some("/todos/3?x=1#h"));
    assert_eq!(deep_link_path("https://example.com/todos/3?x=1").as_deref(), Some("/todos/3?x=1"));
    assert_eq!(deep_link_path("not a url"), None);
}
