//! A click handler calling `#[wasm]` functions: in the browser they run in wasmfn.wasm (loaded on the first click),
//! natively (Blitz) they are plain Rust. The handler is the same on both: spawn a task, await, set a signal.
use lazuli::port::spawn_local;
use lazuli::{signal, view, Value, R};
use limonite_wasm::wasm;

/// Words separated by Unicode white space
#[wasm]
pub fn word_count(text: &str) -> u32 {
    text.split_whitespace().count() as u32
}

/// Adler-32 of the bytes
#[wasm]
pub fn checksum(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5552) {
        for &x in chunk { a += x as u32; b += a; }
        a %= 65521;
        b %= 65521;
    }
    (b << 16) | a
}

pub const TEXT: &str = "Lazuli calls into WebAssembly from a click handler. ";

pub fn app() -> R<Value> {
    let clicks = signal(0u32);
    let result = signal(String::from("not counted yet"));
    // the text grows with each click, so each result differs
    let count = move || {
        let n = clicks.get() + 1;
        clicks.set(n);
        let text = TEXT.repeat(n as usize);
        spawn_local(async move {
            let words = word_count(&text).await;
            let sum = checksum(text.as_bytes()).await;
            result.set(format!("{words} words, adler32 {sum:08x}"));
        })
    };
    view! {
        <div class="wasmfn">
            <button on:click={move |_| count()}>"Count"</button>
            <span class="result">{move || result.get()}</span>
        </div>
    }
}
