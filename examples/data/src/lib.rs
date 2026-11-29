//! Views that load data (lazuli-server's `resource`) from server functions: the list on the home page, one todo on
//! its page (a reactive key: the route's parameter). The server renders each page with its data; the client
//! hydrates it with that data, and loads only what a later link needs. The home page's form adds a todo through an
//! action (a server function): when it is done, the list loads again.
#![allow(non_snake_case)]
pub mod api;
use lazuli::{view, For, Item, Value, R};
use lazuli_router::app::use_params;
use lazuli_router::routes;
use lazuli_router::types::RouteSectionProps;
use lazuli_server::{query, resource, server_action, Loaded};

fn Home() -> R<Value> {
    // (a query named `todos`: what `revalidate(["todos"])` names)
    let list = query("todos", |_: ()| api::list_todos());
    let todos = { let l = list.clone(); move || l.get(()) };
    let rows = move || list.get(()).ready().cloned().unwrap_or_default().into_iter().map(|t| t.title).collect::<Vec<String>>();
    // (the form posts to the server function itself: with the app's script the router submits it; without one the
    // browser does, and the next page shows the outcome)
    let add = server_action::<api::add_todo>();
    let added = add.submissions()?;
    view! {
        <section>
            <h2>"Todos"</h2>
            <form class="add" action={add} method="post"><input name="title"/> <button type="submit">"Add"</button></form>
            <p class="added">{move || added().last().map(|s| match (&s.result, &s.error) { (Some(t), _) => ["added #", &t.id.to_string()].concat(), (_, Some(e)) => ["error: ", e].concat(), _ => String::new() }).unwrap_or_default()}</p>
            <p class="state">{move || match todos() { Loaded::Loading => "loading".to_string(), Loaded::Ready(v) => [&v.len().to_string(), " todos"].concat(), Loaded::Failed(e) => e }}</p>
            <ul><For each={rows}>{|t: Item<String>| view! { <li>{t}</li> }}</For></ul>
        </section>
    }
}

fn TodoPage() -> R<Value> {
    // (a reactive key: moving from /todos/1 to /todos/2 keeps this page and loads the new todo)
    let params = use_params::<paths::TodosParams>()?;
    let todo = resource(move || ["todo/", &params().map(|p| p.id.to_string()).unwrap_or_default()].concat(), |k: String| api::get_todo(k[5..].parse().unwrap_or(0)));
    view! {
        <section>
            <h2 class="title">{move || match todo.get() { Loaded::Loading => "…".to_string(), Loaded::Ready(t) => t.title, Loaded::Failed(e) => ["error: ", &e].concat() }}</h2>
            <p class="done">{move || match todo.get() { Loaded::Ready(t) => if t.done { "done" } else { "to do" }.to_string(), _ => String::new() }}</p>
        </section>
    }
}

/// A page whose data's server function redirects home
fn Secret() -> R<Value> {
    let secret = query("secret", |_: ()| api::secret());
    view! { <section><h2 class="title">{move || match secret.get(()) { Loaded::Ready(s) => s, Loaded::Loading => "…".to_string(), Loaded::Failed(e) => e }}</h2></section> }
}

/// The install state, and a button for it (installed, a typed URL gets only its data from the server)
fn InstallBar() -> R<Value> {
    use lazuli::install::{enable_install, state, Install};
    view! {
        <header>
            <span class="install-state">{move || match state() { Install::Installed { .. } => "installed: typed URLs get only their data".to_string(), Install::Installing { done, total } if total > 0 => ["installing ", &(done * 100 / total).to_string(), "%"].concat(), Install::NotInstalled { error: Some(e), .. } => e, Install::Unavailable => "this browser cannot install".into(), _ => "not installed".into() }}</span>
            " "
            <button class="install" on:click={|_| enable_install()}>"Install"</button>
        </header>
    }
}

fn Layout(props: &RouteSectionProps) -> R<Value> {
    let page = props.children.clone();
    view! {
        <div class="app">
            {InstallBar()}
            <nav><a href={paths::root()}>"Todos"</a> <a href={paths::todos(1)}>"One"</a> <a href={paths::todos(2)}>"Two"</a> <a href={paths::todos(3)}>"Three"</a> <a href={paths::todos(9)}>"Nine"</a> <a href={paths::secret()}>"Secret"</a></nav>
            <main>{page}</main>
        </div>
    }
}

routes! {
    Layout {
        "/" => Home,
        "/todos/:id" (id: int) => TodoPage,
        "/secret" => Secret,
    }
}

pub fn app() -> R<Value> { view! { <Router/> } }

/// (the server) The page for `path`, rendered with its data, and its status; or where it redirects (its data's
/// server function sent the app elsewhere): `302` and that `Location`. `flash`: what a form posted without a script
/// left (`lazuli_server::flash_of(cookie)`), which the page shows.
#[cfg(feature = "server")]
pub async fn page(path: &str, flash: Option<String>) -> (u16, String, Option<String>) {
    lazuli_router::app::set_request_url(path);
    lazuli_router::app::set_request_flash(flash);
    let body = lazuli::render_to_string_async(app).await.unwrap_or_else(|e| format!("<pre>render failed: {e:?}</pre>"));
    if let Some(to) = lazuli_router::app::redirect_of() { return (302, String::new(), Some(to)) }
    (lazuli_router::app::status_of(path).unwrap_or(500), shell(&body), None)
}
/// (the server) The app's page around `body` (empty: what an installed app's service worker keeps)
#[cfg(feature = "server")]
pub fn shell(body: &str) -> String {
    format!("<!doctype html><html><head><meta charset=utf-8><title>Lazuli data</title></head><body><div id=app>{body}</div><script type=module src=/data.js></script></body></html>")
}
/// (the server) Only the data the page for `path` shows, and its status: an installed app's service worker asks
/// for it (`x-lazuli-data`), and puts it in the page it has
#[cfg(feature = "server")]
pub async fn page_data(path: &str) -> (u16, String) {
    lazuli_router::app::set_request_url(path);
    let data = lazuli::render_data_async(app).await.unwrap_or_default();
    (lazuli_router::app::status_of(path).unwrap_or(500), data)
}
