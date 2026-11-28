#![allow(non_snake_case, unexpected_cfgs)]
use lazuli::{component, view, Children, Value, R};

#[component]
fn Badge(label: String, #[prop(optional)] note: Option<String>, children: Children) -> R<Value> {
    let _ = note;
    view! { <b>{label} {children}</b> }
}

fn app() -> R<Value> {
    view! { <div><Badge note="x">"kid"</Badge></div> }
}

fn main() { let _ = app; }
