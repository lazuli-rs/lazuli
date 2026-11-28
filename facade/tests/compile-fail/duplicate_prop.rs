#![allow(non_snake_case, unexpected_cfgs)]
use lazuli::{component, view, Value, R};

#[component]
fn Badge(label: String) -> R<Value> {
    view! { <b>{label}</b> }
}

fn app() -> R<Value> {
    view! { <div><Badge label="a" label="b"/></div> }
}

fn main() { let _ = app; }
