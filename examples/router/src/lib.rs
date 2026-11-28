//! Routing, one source for the browser and Blitz: links, a route with a parameter, a not-found route, and back. The
//! todo page and About are lazy routes: on the web, their code loads when they are first shown.
#![allow(non_snake_case)]
use lazuli::{lazy, view, Value, R};
use lazuli_router::{back, location, use_param, Route, Router, Routes, A};

fn Home() -> R<Value> { view! { <main><h2>"Home"</h2><p>"Pick a todo."</p></main> } }
fn TodoPage() -> R<Value> { view! { <main><h2>"Todo " {move || use_param("id").unwrap_or_default()}</h2></main> } }
fn About() -> R<Value> { view! { <main><h2>"About"</h2></main> } }
fn NotFound() -> R<Value> { view! { <main><h2>"Not found: " {move || location()}</h2></main> } }

pub fn app() -> R<Value> {
    view! {
        <div>
            <Router>
                <nav>
                    <A href="/">"Home"</A>
                    <A href="/todos/3">"Todo 3"</A>
                    <A href="/todos/7">"Todo 7"</A>
                    <A href="/about">"About"</A>
                    <A href="/nowhere">"Broken"</A>
                    <button on:click={|_| back()}>"Back"</button>
                </nav>
                <Routes>
                    <Route path="/" view={Home}/>
                    <Route path="/todos/:id" view={lazy!(TodoPage)}/>
                    <Route path="/about" view={lazy!(About)}/>
                    <Route path="/*rest" view={NotFound}/>
                </Routes>
            </Router>
        </div>
    }
}
