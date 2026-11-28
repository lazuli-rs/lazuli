# Lazuli

**A Rust UI framework based on Solid 2.0: write an app once, run it in the browser, on the desktop and on mobile.**
Lazuli ports Solid's fine-grained reactivity and its API to Rust. In the browser the app is compiled to JavaScript by
[Limonite](https://github.com/lazuli-rs/limonite); natively it runs as Rust, drawn by
[Blitz](https://github.com/DioxusLabs/blitz) or by the platform's webview.

> Early and unreleased: nothing is on crates.io yet. Developed on macOS.

```rust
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
```

## What's here

* **Solid's reactivity, in Rust.** Signals, memos, effects, stores and async values (`lazuli-signals`), ported close
  to Solid's source, and `<Show>` and `<For>` in views. Solid's own test suite runs against the JS build: 6,666 of
  7,218 tests passed on November 27, 2026 (`harness/solid-suite`).
* **One app, every platform.** The browser (DOM, through Limonite); macOS, iOS and Android in the platform's webview
  (wry); and Blitz, a native renderer, on the desktop (`lazuli run --platform macos|ios|android [--renderer blitz]`).
* **Platforms in the code.** `platform="mobile"` on an element, `#[platform("native")]` on a page, and runtime checks
  for what a device supports, so a part of an app can exist only where it works.
* **Full-stack.** A router, server functions (`#[get]`, `#[post]`), server rendering with hydration, data loaded with
  the page, code splitting, `#[wasm]` functions for heavy computing, and installable, offline-capable web apps.
* **Styles without Node.** Tailwind CSS and daisyUI, pinned in `Cargo.toml` and fetched by the CLI with checksums,
  one stylesheet for every platform (`ios:`, `mobile:`, `web:` variants).
* **A CLI.** `lazuli build`, `lazuli serve --watch` (rebuild and reload), `lazuli run --platform ...`; source maps to
  your Rust in the browser's DevTools.

## Trying it

You need stable Rust (with rustup), Node 22 or later, and [Limonite](https://github.com/lazuli-rs/limonite)'s command,
which compiles the browser's side. For mobile: Xcode for iOS, Android Studio's SDK and NDK for Android.

```sh
cargo install limonite-cli                  # `limonite`: its first use installs its own nightly and backend
cargo install --path cli                    # the `lazuli` command
cd examples/todomvc && lazuli serve --open  # http://127.0.0.1:8080
lazuli run --platform macos                 # the same app in a window
```

[`examples/`](examples/README.md) has eleven apps, from a counter to server rendering, installing and daisyUI, each
with what to try.

## Repository

| | |
|---|---|
| `signals/`, `universal/` | the reactive core and the renderer core, ported from Solid |
| `facade/` | `lazuli`, the crate apps depend on |
| `macros/` | `view!`, components, platforms |
| `web/`, `blitz/`, `webview/`, `ssr/` | the renderers: DOM, Blitz, webviews, HTML |
| `router/`, `server/` | routing; server functions and data |
| `cli/` | the `lazuli` command |
| `harness/` | Solid's test suite against Lazuli, size and speed comparisons |
| `site/` | Lazuli's website, written in Lazuli (`lazuli build --static --release` in it) |
| `docs/` | design notes |

## License

MIT OR Apache-2.0, at your option.

Lazuli is based on [Solid](https://github.com/solidjs/solid) (MIT, Copyright (c) 2016-2025 Ryan Carniato); the crates
ported from it carry Solid's license (`signals/LICENSE-SOLID`, `universal/LICENSE-SOLID`). The mobile project templates
in `cli/assets/` are adapted from Dioxus and Tauri (see the `NOTICE` files there).
