//! Routing, one source for the browser and Blitz: links, a route with a parameter, a not-found route, and back. The
//! todo page and About are lazy routes: on the web, their code loads when they are first shown. The routes are
//! Solid 2.0's config tree (`routes!`); links are plain `<a href>`, built from the typed `paths`.
#![allow(non_snake_case)]
use lazuli::{lazy, view, Value, R};
use lazuli_router::app::use_params;
use lazuli_router::routes;
use lazuli_router::routing::{useLocation, useNavigate};
use lazuli_router::types::{NavigateTo, RouteSectionProps};

fn Home() -> R<Value> { view! { <main><h2>"Home"</h2><p>"Pick a todo."</p></main> } }
fn TodoPage() -> R<Value> {
    let params = use_params::<paths::TodosParams>()?;
    view! { <main><h2>"Todo " {move || params().map(|p| p.id.to_string()).unwrap_or_default()}</h2></main> }
}
fn About() -> R<Value> { view! { <main><h2>"About"</h2></main> } }
fn NotFound() -> R<Value> {
    let location = useLocation()?;
    view! { <main><h2>"Not found: " {move || location.pathname().unwrap_or_default()}</h2></main> }
}

/// The root layout: the nav, then the matched route
fn Layout(props: &RouteSectionProps) -> R<Value> {
    let navigate = useNavigate()?;
    let page = props.children.clone();
    view! {
        <div>
            <nav>
                <a href={paths::root()}>"Home"</a>
                <a href={paths::todos(3)}>"Todo 3"</a>
                <a href={paths::todos(7)}>"Todo 7"</a>
                <a href={paths::about()}>"About"</a>
                <a href="/nowhere">"Broken"</a>
                <button on:click={move |_| { let _ = navigate(NavigateTo::Delta(-1.0), None); }}>"Back"</button>
            </nav>
            {page}
        </div>
    }
}

routes! {
    Layout {
        "/" => Home,
        "/todos/:id" (id: int) => lazy!(TodoPage),
        "/about" => lazy!(About),
        #[not_found] "/*rest" => NotFound,
    }
}

pub fn app() -> R<Value> { view! { <Router/> } }
