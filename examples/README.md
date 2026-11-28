# Lazuli's examples

Each folder is an app. Run it in your browser with `lazuli serve` in its folder.

## Once: the `lazuli` command

```
cargo install --path cli               # from the repository's root; puts `lazuli` in ~/.cargo/bin
```

It needs [Limonite](https://github.com/lazuli-rs/limonite) checked out beside this repository (`../limonite`), set up
as its README says (the pinned nightly, then `./build-sysroot.sh`), and Node. Lazuli itself builds on stable Rust.
Rebuild Limonite's backend after pulling changes to its `compiler/`.

## Running one

```
cd examples/router
lazuli serve --open --watch            # http://127.0.0.1:8080, opened; rebuilt and reloaded when you edit
```

- `--watch` rebuilds when the app or a Lazuli crate changes, restarts the app's server, and reloads the page. A build
  that fails prints why and keeps the last good build running.
- `--release` minifies, the way an app ships. `limonite` builds release code either way.
- `--port N` sets the port. Ctrl-C stops everything.

## Running natively

```
lazuli run --platform macos            # a window on this Mac
lazuli run --platform ios              # the iOS simulator (Simulator.app shows it)
lazuli run --platform android          # the Android emulator
```

The platform's webview draws the app by default; add `--renderer blitz` for Blitz. What the app prints shows here
until it exits. iOS needs Xcode and `rustup target add aarch64-apple-ios-sim`; Android needs Android Studio's SDK and
NDK and `rustup target add aarch64-linux-android`. lazuli says what's missing. Blitz doesn't run in the iOS simulator,
and on Android it draws but doesn't get taps yet.

`cargo run` in an app's folder also works: a Blitz window, without the app's stylesheet.

## Debugging in the browser

A debug build (`lazuli serve` without `--release`) comes with source maps. DevTools' Sources tab then lists the Rust
files the code came from: the app's own `src/` first, then Lazuli's crates by their paths. You can set breakpoints
on Rust lines, step through them, and read stack traces in Rust. Variables have their JS names, which are mostly the
Rust ones, plus the backend's temporaries (`t1`). What a closure captured has its Rust name too (`draft`), in Local
and when you hover over it: a debug build names each captured value at the closure's start. It's skipped when the
name is taken, or when reading the value would need a copy.

Turn on custom formatters to see Rust values as Rust. In Chrome it's DevTools Settings → Preferences → Console →
"Enable custom formatters", and in Firefox Settings → Advanced settings → "Enable custom formatters". Safari doesn't
have them. Then a `String` shows as `"its text"` rather than a byte array, a vector as its length and elements, and a
Lazuli `Signal` as its latest value. A debug build's first console line says whether they're on.

DevTools' Module and Global scopes are large: Module lists every top-level name in the app's module (thousands of
functions and classes), and Global is the browser's `window`. Leave them closed; your variables are in Local, Block
and Closure.

A debug build is not inlined, by rustc or by the backend, so each Rust function stays its own and stepping goes line
by line. That makes it about twice the size of a release build, which is inlined. Rust's own library (`core`, `alloc`,
`std`) and the runtime (`rt.js`) are on DevTools' ignore list: stepping goes over them, and stack traces leave them
out. Within your code, the backend's optimizer still moves some statements, so a step can skip a line or come back to
one.

The generated JS itself (`todomvc.js`) starts with the app's code (`// ---- todomvc: this program`), then each crate's
code under its own heading, with Rust's standard library and the classes last.

## What to try

| Example      | What it shows                                                   | Try                                                                                                                 |
| ------------ | --------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------- |
| `counter`  | a signal, a view, an event                                      | click `+1`                                                                                                        |
| `flow`     | `<Show>`, keyed `<For>`, components, input                  | type, toggle, reorder                                                                                               |
| `todomvc`  | the classic TodoMVC                                             | add, edit (double-click), filter, clear                                                                             |
| `router`   | routes, a parameter, back, not found, lazy routes               | the links, the browser's back; DevTools → Network: `router.TodoPage.js` loads when you first open a todo         |
| `serverfn` | server functions (`#[get]`, `#[post]`, ...)                 | add a todo, an empty one (the error), show one                                                                      |
| `wasmfn`   | `#[wasm]` functions                                           | count; Network: the `.wasm` file                                                                                  |
| `ssr`      | server rendering and hydration, a lazy route                    | view the page's source (the server's HTML); the click counter works on it; `/todos/7` typed loads its chunk first |
| `install`  | installing in the browser, gated parts, platforms, capabilities | see the list below                                                                                                  |
| `data`     | server functions' data in pages (`resource`)                  | see the list below                                                                                                  |
| `styled`   | Tailwind CSS, one stylesheet for every platform                 | `lazuli serve`, then `lazuli run --platform ios`: the text and the bar under the button differ per platform       |
| `daisy`    | daisyUI: its components, a theme of the app's own, dark         | Switch theme; `cargo test` draws both themes in Blitz, headless (`target/daisy-native/`)                          |

`install`:

- `/editor` is behind installing: you see its prompt. Click Install and watch the status, and the editor appears.
- After installing, type `/` or `/sync`. The service worker answers, so the page renders without the server.
- `/sync` is native-only: on the web you get the "get the app" page, and `cargo run` shows the real page.
- `/scanner` is for handhelds only. There is no link to it here, and typing it gives the not-found page with a 404.
- `/devices` needs Bluetooth: it shows the page in Chrome, and the fallback in Safari and Firefox.
- To start over: DevTools → Application → Storage → Clear site data. This removes the service worker and its cache.

`data`:

- Type `/todos/2`. The page arrives with its todo: view its source for `script#lazuli-data`. In the Network tab
  there's no `/api/todos/2` request.
- The links load only their own todo.
- Click Install, then type `/todos/3`. The service worker asks the server for that page's data only: one request
  with the `x-lazuli-data` header. The page renders here.
- `/todos/9` doesn't exist: it shows the error.

## Their checks

Each example has a `web-check.mjs` that drives it in headless Chrome. It builds the example first: `limonite build`, or
`lazuli build` for `install`, `data`, `styled` and `daisy`. Most also have `cargo test`, which runs the native app headless in Blitz.
The server-rendered ones also have `cargo test --no-default-features --features server`.
