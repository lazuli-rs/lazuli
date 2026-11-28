//! TodoMVC, written once for the browser and a Blitz window.
use lazuli::{signal, view, Element, For, Item, Show, Value, R};

const CSS: &str = include_str!("todomvc.css");

#[derive(Clone, PartialEq)]
pub struct Todo { pub id: u32, pub title: String, pub done: bool }

#[derive(Clone, Copy, PartialEq)]
pub enum Filter { All, Active, Completed }

pub fn app() -> R<Value> {
    let todos = signal(Vec::<Todo>::new());
    let draft = signal(String::new());
    let filter = signal(Filter::All);
    let next_id = signal(1u32);
    // the todo being edited, and the edit field's text
    let editing = signal(None::<u32>);
    let edit_text = signal(String::new());
    let save = move |id: u32| {
        if editing.get() != Some(id) { return }
        let title = edit_text.get().trim().to_string();
        editing.set(None);
        if title.is_empty() { todos.update(move |v| v.retain(|x| x.id != id)) }
        else { todos.update(move |v| for x in v.iter_mut() { if x.id == id { x.title = title.clone() } }) }
    };

    let add = move || {
        let title = draft.get().trim().to_string();
        if title.is_empty() { return }
        let id = next_id.get();
        next_id.set(id + 1);
        todos.update(move |t| t.push(Todo { id, title, done: false }));
        draft.set(String::new());
    };
    let shown = move || {
        let f = filter.get();
        todos.get().into_iter().filter(|t| match f { Filter::All => true, Filter::Active => !t.done, Filter::Completed => t.done }).collect::<Vec<_>>()
    };
    let left = move || { let n = todos.get().iter().filter(|t| !t.done).count(); format!("{n} item{} left", if n == 1 { "" } else { "s" }) };
    let tab = move |f: Filter, label: &'static str| view! {
        <button class={move || if filter.get() == f { "selected" } else { "" }} on:click={move |_| filter.set(f)}>{label}</button>
    };

    let all_done = move || { let v = todos.get(); !v.is_empty() && v.iter().all(|t| t.done) };
    let toggle_all = move || todos.update(|v| { let all = v.iter().all(|t| t.done); for t in v.iter_mut() { t.done = !all } });

    view! {
        <section class="todoapp">
            // its look: a <style> element, which the browser and Blitz both apply
            <style>{CSS}</style>
            <h1>"todos"</h1>
            <input class="new-todo" placeholder="What needs to be done?" value={move || draft.get()}
                on:input={move |e| draft.set(e.value())}
                on:keydown={move |e| if e.key() == "Enter" { add() }}/>
            <Show when={move || !todos.get().is_empty()}>
                <button class={move || if all_done() { "toggle-all all-done" } else { "toggle-all" }} on:click={move |_| toggle_all()}></button>
            </Show>
            <ul class="todo-list">
                // keyed by id: a row stays while its todo does, and updates in place when it changes
                <For each={shown} key={|t: &Todo| t.id}>{move |t: Item<Todo>| {
                    let id = t.get().id;
                    view! {
                        <li class={move || [(t.get().done, "completed"), (editing.get() == Some(id), "editing")].iter().filter(|c| c.0).map(|c| c.1).collect::<Vec<_>>().join(" ")}>
                            // a round toggle: the check shows (green) when the todo is done
                            <button class="toggle" on:click={move |_| todos.update(move |v| for x in v.iter_mut() { if x.id == id { x.done = !x.done } })}>"✓"</button>
                            <label on:dblclick={move |_| { edit_text.set(t.get().title); editing.set(Some(id)) }}>{move || t.get().title}</label>
                            <button class="destroy" on:click={move |_| todos.update(move |v| v.retain(|x| x.id != id))}>"×"</button>
                            <Show when={move || editing.get() == Some(id)}>
                                <input class="edit" value={edit_text.get()} ref={|el: Element| el.focus()}
                                    on:input={move |e| edit_text.set(e.value())}
                                    on:keydown={move |e| match e.key().as_str() { "Enter" => save(id), "Escape" => editing.set(None), _ => {} }}
                                    on:blur={move |_| save(id)}/>
                            </Show>
                        </li>
                    }
                }}</For>
            </ul>
            <Show when={move || !todos.get().is_empty()}>
                <footer class="footer">
                    <span class="todo-count">{left}</span>
                    <span class="filters">
                        {tab(Filter::All, "All")}
                        {tab(Filter::Active, "Active")}
                        {tab(Filter::Completed, "Completed")}
                    </span>
                    <Show when={move || todos.get().iter().any(|t| t.done)}>
                        <button class="clear-completed" on:click={move |_| todos.update(|v| v.retain(|x| !x.done))}>"Clear completed"</button>
                    </Show>
                </footer>
            </Show>
        </section>
        <footer class="info">
            <p>"Double-click to edit a todo"</p>
            <p>"Written with Lazuli: Rust, in the browser and in a Blitz window"</p>
        </footer>
    }
}
