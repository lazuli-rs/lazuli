#![allow(non_snake_case, unexpected_cfgs)]
use lazuli::{component, view, Children, Value, R};

#[component]
fn Badge(label: String, children: Children) -> R<Value> {
    view! { <b>{label} {children}</b> }
}

fn app() -> R<Value> {
    view! { <div><Badge label="x" colour="red">"kid"</Badge></div> }
}

fn main() { let _ = app; }
