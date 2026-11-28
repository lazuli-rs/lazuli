//! The Lazuli app: lists the server's todos, adds one, shows one. The same source in the browser and in a Blitz
//! window; the server functions are called like any async function.
use crate::api::{add_todo, get_todo, list_todos, Todo};
use lazuli::port::spawn_local;
use lazuli::{signal, view, For, Item, Value, R};
use lazuli_server::ServerFnError;

/// an error as the page shows it
fn show(e: &ServerFnError) -> String {
    match e { ServerFnError::ServerError { message, code, .. } => format!("error {code}: {message}"), e => format!("error: {e}") }
}

pub fn app() -> R<Value> {
    let todos = signal(Vec::<Todo>::new());
    let status = signal(String::from("loading"));
    let detail = signal(String::new());
    let draft = signal(String::new());

    // GET /api/todos?page=1&limit=10
    let refresh = move || spawn_local(async move {
        match list_todos(1, Some(10)).await {
            Ok(t) => { status.set(format!("{} todos", t.len())); todos.set(t) }
            Err(e) => status.set(show(&e)),
        }
    });
    refresh();
    // POST /api/todos
    let add = move || {
        let title = draft.get();
        draft.set(String::new());
        spawn_local(async move {
            match add_todo(title).await { Ok(t) => { detail.set(format!("added #{}", t.id)); refresh() } Err(e) => detail.set(show(&e)) }
        })
    };
    // GET /api/todos/1
    let first = move || spawn_local(async move {
        match get_todo(1).await { Ok(t) => detail.set(format!("#{} {}", t.id, t.title)), Err(e) => detail.set(show(&e)) }
    });

    view! {
        <main class="serverfn">
            <h1>"Server functions"</h1>
            <p class="status">{move || status.get()}</p>
            <ul class="todos">
                <For each={move || todos.get()} key={|t: &Todo| t.id}>{|t: Item<Todo>| view! {
                    <li>{move || { let t = t.get(); if t.done { format!("{} (done)", t.title) } else { t.title } }}</li>
                }}</For>
            </ul>
            <input class="new" placeholder="New todo" value={move || draft.get()} on:input={move |e| draft.set(e.value())}/>
            <button class="add" on:click={move |_| add()}>"Add"</button>
            <button class="first" on:click={move |_| first()}>"Show #1"</button>
            <p class="detail">{move || detail.get()}</p>
        </main>
    }
}
