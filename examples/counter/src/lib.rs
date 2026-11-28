//! The counter, written once for both targets: `limonite build` runs it in the browser, `cargo run` in a Blitz window.
use lazuli::{signal, view, Value, R};

pub fn app() -> R<Value> {
    let count = signal(0);
    view! {
        <div class="counter">
            <span>"count: " {count}</span>
            <button on:click={move |_| count.update(|c| *c += 1)}>"+1"</button>
        </div>
    }
}
