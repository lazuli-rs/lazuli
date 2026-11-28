//! A routed app rendered on the server: each page's HTML comes from the server (render_to_string), then the client
//! script hydrates it: it adopts the server's nodes, attaches the handlers and keeps them up to date from then on.
//! The todo page is a lazy route (its code a chunk of its own): on a page the server rendered with it, the client
//! loads that chunk before hydrating.
#![allow(non_snake_case)]
use lazuli::{lazy, signal, view, For, Item, Value, R};
use lazuli_router::{location, use_param, Route, Router, Routes, A};

fn Home() -> R<Value> {
    let items = signal(vec!["milk".to_string(), "dog".to_string(), "docs".to_string()]);
    view! { <main><h2>"Home"</h2><ul><For each={move || items.get()}>{|t: Item<String>| view! { <li>{t}</li> }}</For></ul></main> }
}
fn TodoPage() -> R<Value> { view! { <main><h2>"Todo " {move || use_param("id").unwrap_or_default()}</h2></main> } }
fn NotFound() -> R<Value> { view! { <main><h2>"Not found: " {move || location()}</h2></main> } }

pub fn app() -> R<Value> {
    let clicks = signal(0);
    view! {
        <div class="app">
            <Router>
                <nav>
                    <A href="/">"Home"</A> <A href="/todos/3">"Todo 3"</A> <A href="/todos/7">"Todo 7"</A>
                    <button class="clicks" on:click={move |_| clicks.update(|n| *n += 1)}>{clicks} " clicks"</button>
                </nav>
                <Routes>
                    <Route path="/" view={Home}/>
                    <Route path="/todos/:id" view={lazy!(TodoPage)}/>
                    <Route path="/*rest" view={NotFound}/>
                </Routes>
            </Router>
        </div>
    }
}

/// (the server) The page for `path`: its HTML rendered here, and the client script
#[cfg(feature = "server")]
pub fn page(path: &str) -> String {
    lazuli_router::set_location(path);
    let body = lazuli::render_to_string(app).unwrap_or_else(|e| format!("<pre>render failed: {e:?}</pre>"));
    format!("<!doctype html><html><head><meta charset=utf-8><title>Lazuli SSR</title></head><body><div id=app>{body}</div><script type=module src=/ssr.js></script></body></html>")
}
