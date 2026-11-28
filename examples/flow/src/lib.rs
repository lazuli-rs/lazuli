//! Components and control flow, one source for both targets: `<Show>` with a fallback, `<For>` over a list that
//! reorders and grows, a component with props and children, and a text field read with `e.value()`.
#![allow(non_snake_case)]
use lazuli::{component, signal, view, Children, For, Item, Show, Value, R};

/// A required `label` (`<Badge>` without one does not compile), optional children
#[component]
pub fn Badge(label: String, children: Option<Children>) -> R<Value> {
    view! { <b>{label} ":" {children}</b> }
}

pub fn app() -> R<Value> {
    let n = signal(0);
    let items = signal(vec![1u32, 2, 3]);
    let name = signal(String::new());
    view! {
        <div>
            <button on:click={move |_| n.update(|v| *v += 1)}>"+"</button>
            <button on:click={move |_| items.update(|v| { v.reverse(); v.push(4) })}>"r"</button>
            <Show when={move || n.get() >= 2} fallback={|| view! { <i>"low"</i> }}>
                <em>"high"</em>
            </Show>
            <ul><For each={move || items.get()}>{|x: Item<u32>| view! { <li>{x}</li> }}</For></ul>
            <Badge label="tag">"child"</Badge>
            <input on:input={move |e| name.set(e.value())}/>
            <p id="greet">"hello " {name}</p>
        </div>
    }
}
