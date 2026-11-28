#![allow(unexpected_cfgs)]
use lazuli::{view, Show, Value, R};

fn app() -> R<Value> {
    view! { <div><Show>"shown"</Show></div> }
}

fn main() { let _ = app; }
