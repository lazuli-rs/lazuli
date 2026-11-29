//! A routed app rendered on the server: each page's HTML comes from the server (render_to_string), then the client
//! script hydrates it: it adopts the server's nodes, attaches the handlers and keeps them up to date from then on.
//! The todo page is a lazy route (its code a chunk of its own): on a page the server rendered with it, the client
//! loads that chunk before hydrating.
#![allow(non_snake_case)]
use lazuli::{lazy, signal, view, For, Item, Value, R};
use lazuli_router::app::use_params;
use lazuli_router::routes;
use lazuli_router::routing::useLocation;
use lazuli_router::types::RouteSectionProps;

fn Home() -> R<Value> {
    let items = signal(vec!["milk".to_string(), "dog".to_string(), "docs".to_string()]);
    view! { <main><h2>"Home"</h2><ul><For each={move || items.get()}>{|t: Item<String>| view! { <li>{t}</li> }}</For></ul></main> }
}
fn TodoPage() -> R<Value> {
    let params = use_params::<paths::TodosParams>()?;
    view! { <main><h2>"Todo " {move || params().map(|p| p.id.to_string()).unwrap_or_default()}</h2></main> }
}
fn NotFound() -> R<Value> {
    let location = useLocation()?;
    view! { <main><h2>"Not found: " {move || location.pathname().unwrap_or_default()}</h2></main> }
}

fn Layout(props: &RouteSectionProps) -> R<Value> {
    let clicks = signal(0);
    let page = props.children.clone();
    view! {
        <div class="app">
            <nav>
                <a href={paths::root()}>"Home"</a> <a href={paths::todos(3)}>"Todo 3"</a> <a href={paths::todos(7)}>"Todo 7"</a>
                <button class="clicks" on:click={move |_| clicks.update(|n| *n += 1)}>{clicks} " clicks"</button>
            </nav>
            {page}
        </div>
    }
}

routes! {
    Layout {
        "/" => Home,
        "/todos/:id" (id: int) => lazy!(TodoPage),
        #[not_found] "/*rest" => NotFound,
    }
}

pub fn app() -> R<Value> { view! { <Router/> } }

/// (the server) The page for `path`: its HTML rendered here, and the client script
#[cfg(feature = "server")]
pub fn page(path: &str) -> String {
    lazuli_router::app::set_request_url(path);
    let body = lazuli::render_to_string(app).unwrap_or_else(|e| format!("<pre>render failed: {e:?}</pre>"));
    format!("<!doctype html><html><head><meta charset=utf-8><title>Lazuli SSR</title></head><body><div id=app>{body}</div><script type=module src=/ssr.js></script></body></html>")
}
