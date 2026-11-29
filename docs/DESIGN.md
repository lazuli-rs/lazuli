# Lazuli

A Rust UI framework based on Solid 2.0 (MIT, Ryan Carniato): Solid's reactive core and API, compiled to readable JS
for the web (by limonite) and to native code. Working name; it is a derived product and says "based on Solid 2.0",
not "Solid".

## Crates and how they relate (planned 2026-11-27)

```
Solid 2.0.x (TypeScript)
   │  ported close to the source, Solid's names kept (PORTING.md)
   ▼
lazuli-signals            the tracking crate ("mirror"): Solid's code on `port` types. Behaves like Solid on the
   │                      web (checked against Solid's own tests and output); works natively. Fast to update.
   │  a series of named patches, applied in order
   ▼
lazuli-signals-native     the optimized crate: the mirror plus native optimizations and fixes. Same tests, same
   │                      outputs as the mirror (the mirror is its oracle). Reviewed by hand.
   ▼
lazuli                    the facade apps depend on: picks one of the two per target, same API either way
```

* **Tracking Solid.** Names match the TypeScript, so a new Solid release is: diff the TypeScript between the two
  tags, re-port the functions that changed, run Solid's tests. The mirror stays close enough that this is mechanical.
* **Patches, not a fork.** Each native optimization is one patch with a reason, applied on top of the mirror (a patch
  queue / rebased branch). A Solid update re-applies them; only patches that conflict with changed code need review,
  and a patch whose reason is gone is dropped.
* **Below the line first.** An optimization that fits inside `port` (a type's native representation) or inside the
  node storage needs no patch: the mirror gets it for free and the web build keeps tracking Solid exactly. Only
  changes to the algorithms themselves (borrowing instead of cloning handles, a different node layout) are patches.
* **The optimized crate teaches `port`.** When a native optimization recurs, or could be expressed as a type or
  pattern, it moves down into `port` (a new type, a new contract), and the patch goes away. The best native code is
  where `port`'s next types come from.
* **Measure before patching.** The first patches come from benchmarks (Solid's `tests/core/*.bench.ts`, a standard
  reactivity benchmark) run on Lazuli native, Solid on V8, and Leptos's reactive graph natively as a Rust baseline,
  once the public API exists. Known candidates: reference-count churn from cloning handles, one heap object per node
  and link, boxed `Value`s, thread-local globals, the cycle collector.
* **On the web** the facade can use the mirror (closest to Solid) or the optimized crate where its patches help JS too;
  an optimization that would help Solid itself can go upstream as an issue.

## On the radar: Rust features that would simplify stores

* **Field projections** (2026 flagship goal, nightly experiment with `field_of!`): built-in projection from a
  `Store<Todo>` to a `Store<bool>` for `done`, replacing the accessors the `Store` derive generates.
* **Compile-time reflection** (prototype planned for 2026 under "Constify all the things"): a type's fields seen at
  compile time without a derive, so `create_store(any_plain_struct)` and plain structs as `port::Object` work
  without generated code.

Neither changes the design (Rust calls the shared store logic directly; a real `Proxy` exists only for JS callers);
each would delete code. Revisit when an RFC lands.

## Native memory: roots must be disposed (decided 2026-11-27)

Natively memory is reference counting plus port's cycle collector, which frees a cycle only through edges it can
see; a plain Rust closure is opaque. Solid frees its graph by disposal, which unlinks a node from its sources, so
every common pattern frees everything (`signals/tests/leak_survey.rs`: components, effects writing signals,
cleanups, `mapArray` rows, stores, async memos; dev on or off). **The one rule: natively, a root must be disposed.** A
root dropped undisposed whose effects' closures capture the signals they read is a cycle through app closures (JS's
collector frees it). A root meant to live as long as the app is not a leak, and a framework's mount owns its roots
and disposes them, so app code rarely meets the rule. (Leptos's owners and Dioxus's scopes work the same way.)

Considered and not taken:
* **Dispose a root when its handle is dropped**: breaks Solid's `createRoot(() => createEffect(..))` with the
  dispose ignored, for app-lifetime effects; a dropped handle does not mean done.
* **Release a node's closures and state at disposal**: Solid 2.0 revives released (autodisposed) nodes; it broke
  ~1,100 of Solid's tests.
* **Trace closures in the compiler**: native builds use rustc's LLVM backend; a capture-recording pass is a project
  of its own.
* **Arena-owned nodes** (each node in its root's memory): a different native design; a candidate for
  `lazuli-signals-native`, measured first.

What lifts it: the typed API declaring closures' captures (a macro), so its closures are `Func::traced`; design the
typed layer that way from the start. Library code already follows it (port/PORT.md, "What this means for code on
port").

## On the radar: native on a real platform (noted 2026-11-27)

The reactive core runs natively already; showing UI natively needs a renderer and a document to render into.

* **The seam is Solid's own.** Solid's web renderer is DOM operations (create, insert, set attribute, delegate
  events), and Solid ships a universal renderer (`createRenderer({ createElement, insertNode, setProperty, .. })`)
  for non-DOM targets. Porting that layer gives one interface: the real DOM on the web, a native document natively.
  In port terms, a `port::dom` whose web side is the DOM itself.
* **Blitz** (DioxusLabs, github.com/DioxusLabs/blitz): a modular HTML/CSS engine in Rust. `blitz-dom` is the
  document (Stylo for CSS, Taffy for layout, Parley for text, event handling); `blitz-html` parses HTML into it;
  `blitz` adds a Vello/WGPU renderer. It powers Dioxus Native and can be used without Dioxus. The closest fit:
  Lazuli native would drive `blitz-dom` as Lazuli web drives the DOM, with no JS engine.
* **Servo**: a whole browser engine, embeddable as the `servo` crate (v0.1.0, April 2026; `ServoBuilder`, `WebView`;
  the API still changes). Embedders get web views of pages, so it would most likely run the web build (Lazuli's JS)
  rather than Lazuli native: a second web target. To check: whether Rust code can reach its DOM without JS.
* **Decided (2026-11-27): Blitz is the native platform.** Lazuli tracks Blitz as it moves from beta to 1.0, as it
  tracks Solid: pinned to one Blitz version at a time, updated deliberately, with the native renderer built only
  against `blitz-dom`'s document API, so a Blitz release touches one layer. Servo stays a possible second web
  target, not planned.
* To check when we get there: how stable `blitz-dom`'s API is between releases, event handling and text input, and
  whether hydration from server HTML maps onto it.

## Dependencies from Dioxus (decided 2026-11-27)

Assets, hot patching and CLI pieces come from Dioxus's published crates, used as dependencies, not ported: the
**0.8 line** (0.8.0-alpha.4 at the time: `manganis`, `subsecond`), pinned like Solid and Blitz. Assets: `manganis`
natively; on the web limonite emits `new URL("./asset", import.meta.url)`, which browsers resolve and bundlers such as
Vite also process, so Lazuli's own toolchain needs no Vite. The CLI is limonite, grown into a Rust binary that uses these
crates (`dioxus-cli-opt` for asset optimization when a 0.8 release exists; it was still 0.7.3).

## Status

* `signals/`: Solid's reactive core, public API, list mapping, boundaries and stores ported (`src/store/` over
  `port::Object`/`port::Proxy`). See `signals/PORTING.md` and `INVENTORY.md`.
* `signals-js/`: the JS API. Solid 2.0.4's own suite (2026-11-27): 6664 of 7217 pass (Solid: 7144); `tests/store/`
  1662 of 1719 after `OBSERVE` (6664). Left: the observe tier's records and attribution, tests reading Solid's
  internal fields (`$TARGET` records, `owner._context`), tests needing Solid's `dist/` builds.
* `blitz/` (lazuli-blitz, native only): the host on Blitz 0.3.0-beta.6: a shared `blitz-dom` document, listeners
  with bubbling and `stop_propagation` (run after Blitz's driver lets the document go), port's loop stepped from the
  window's `poll` (`port::run_ready`, `port::set_waker`), `launch(host)`, and `headless` (offscreen render to PNG,
  synthetic clicks) for tests. `render`: the universal renderer's `RendererOptions` over the document (nodes as
  handles keyed by Blitz's id; a detached node no handle names is dropped with its listeners, as in the DOM); the
  counter (`tests/counter.rs`: lazuli-signals + renderer + Blitz, clicked headlessly) works.
* `universal/`: Solid's universal renderer (`@solidjs/universal`'s `createRenderer`), over any host tree's node
  operations; `signals-js` exports it to JS. Solid 2.0.4's universal tests (2026-11-27): 55 of 63 pass (Solid: 63);
  left: the observe tier's attribution records (6) and solid-js's `Show` (2), neither ported. Natively it renders
  into a Rust tree (`universal/tests/tree.rs`) and frees everything once `render`'s dispose runs (`tests/leak.rs`).
* `web/` (lazuli-web): the renderer's `RendererOptions` over the browser's DOM (compiled by limonite). `facade/` (crate
  `lazuli`): `lazuli::mount(app)` picks the DOM on the web and a Blitz window natively. `examples/counter`: one
  source; `cargo test` checks it in Blitz headlessly, `limonite build` + `node web-check.mjs` in headless Chrome; both
  show the same texts (2026-11-27). `macros/` (lazuli-macros): `view!`, JSX-like markup parsed by rstml into one
  renderer call per node; `lazuli::view`'s `Child`/`Attr` traits pick by type (value: set once; `Signal` or closure:
  kept up to date; `on:*`: a handler). `lazuli::signal(v)`: a `Copy` typed `Signal<T>` (an id into a table freed with
  its owner, so closures capture it without cycles; `update` goes through Solid's updater, so two updates in one
  handler both count). The counter is now written with both. Components as tags (`<Card a={x}>..</Card>`;
  `#[component] fn Card(a: String, #[prop(optional)] b: Option<u32>, children: Children)` declares the props as
  parameters and generates a typestate builder, so a missing required prop is a compile error naming it;
  `#[derive(Props)]` for a hand-written props struct; `facade/tests/compile_fail.rs`), fragments, and Solid's
  `<Show>`/`<For>` (`facade/src/flow.rs`); `examples/flow` checks them in Chrome and Blitz. Not yet: spreads, refs,
  input values portably, the web's template cloning. Size: SIZE.md (counter 67 KB brotli minified; Solid 12.5 KB).
* `server/` (lazuli-server): server functions in Dioxus 0.8's syntax (`#[get("/api/todos/{id}")]`, `#[post]`,
  put/patch/delete; path and query parameters, JSON bodies, `ServerFnError` with a status), adapted from Dioxus
  (MIT, notice in its README) without its UI runtime: an axum handler on the server (`lazuli_server::router()`), an
  HTTP call through `port::fetch` in the browser and natively. `examples/serverfn`: checked against a real server
  natively and in Chrome. On the web, requests and replies go through a small serde codec of its own
  (`server/src/json.rs`, checked against serde_json), not serde_json: about 10 KB brotli. Not yet: request context.
* Data (lazuli-server's `query(name, load)`, whose `get(args)` gives `Loading`, `Ready(T)` or `Failed`, and
  `resource(key, load)`, a `Copy` handle over one): views that load what they show, usually from a server function;
  the arguments are reactive (a route's parameter). Both are Solid Router's `query` cache (the router's
  `data::query`): a read within a few seconds of a preload is that preload's, `revalidate(keys)` makes the views
  reading them load again, and a key no view has shown for a while loads again when read. Mutations are actions
  (lazuli-server's `action(name, mutate)`, Solid Router's `formAction`): `<form action={add} method="post">` submits
  through the router (its fields read with serde as the input), the form is `aria-busy` until the action's
  transition commits, and every query loads again when it is done; `submissions()` are its results and errors. A
  server function redirects with `return Err(redirect("/login"))` and names what to revalidate with
  `revalidate(["todos"])` (just those load again); a page whose data redirects is the server's 302. A form bound
  to a server function itself (`server_action::<api::add_todo>()`) works without a script too: the browser posts it
  to the function, which redirects back with the outcome in a flash cookie the next page shows. A
  server renders with `render_to_string_async`: render, wait for the loads the render started, render again with
  them; the page carries what it loaded, and the client hydrates with it (no second fetch); later loads happen in the
  background. Installed, a typed URL gets only its data (`render_data_async`): the service worker asks the server for
  it and puts it in the app's page. `examples/data` (Chrome: a typed URL's data from the page, adopted; links load
  only theirs; installed, typed URLs rendered here with their data in one request, no page rendered by the server).
* `router/` (lazuli-router): Solid Router 2.0, ported close to its source (`router/PORTING.md`), its own tests run
  against the port (`check.mjs router`). An app's routes are `routes! { Layout { "/" => Home, "/todos/:id" (id: int)
  => lazy!(TodoPage), .. } }`: Solid's `createRouter({ routes })` config tree, once, giving the route definitions, a
  `<Router/>` component and a typed `paths` module (`paths::todos(3)`; a params struct per route for `use_params`).
  Links are plain `<a href>`: the renderer claims each (`lazuli_universal::claims`, on the DOM, a server's tree,
  Blitz and the webview), and the router gives them `aria-current`/`data-active` and handles their clicks through
  the renderer's root events. The History API on the web (deep links), an in-app history natively; scroll
  restoration and link preloading (intent, tap, viewport, eager) on the web. `examples/router` checked in Chrome and
  Blitz. The data layer: `query` (phase 3a) and actions (3b), Solid's own tests for them passing on the port; forms
  submit to actions on the web, in Blitz and in the webview; a server function's redirect and revalidation reach
  them; forms work without a script (the flash cookie). Not yet: single flight and data-only requests, the platforms'
  histories (Android's back, deep links: phase 4).
* Code splitting: `lazy!(Page)` is a component whose code loads on the web when it is first shown: `Page` and what
  only it reaches are a module of their own (`port::split!`, which the backend splits at; `router.Page.js` beside
  `router.js`). Natively it is `Page`. In `examples/router` (Chrome: the first page loads no chunk, each lazy route
  loads its own once). `lazy!` costs the first module about 2.5 KB brotli once (promises and the task queue, when
  the app has none yet), so it pays off for pages bigger than that. On a server-rendered page: the server notes
  the lazy components it rendered (by their function's `type_name`) in the page, and the client (`hydrate`) loads
  those chunks first, through a table the backend writes of every split point by `type_name`, then hydrates them
  as it does the rest. `examples/ssr`'s todo page is one (Chrome: its chunk loads before hydrating, and its nodes
  are adopted). Not yet: `<link rel=modulepreload>` for them in the page's head (they load after the app's script).
* `ssr/` (lazuli-ssr): server-side rendering. The universal renderer over an in-memory tree, serialized to HTML;
  `lazuli::render_to_string(app)` with the facade's `ssr` feature (no Blitz). `lazuli_router::app::set_request_url(path)`
  picks the request's route. Hydration (the facade's `hydrate` feature, for the web client): the server writes a key
  on each template root (`data-hk`, its owner's next child id, as Solid 2 does) and marks each dynamic region
  (`<!--[-->..<!--]-->`); `mount` takes those nodes instead of making new ones, and a page that does not match is an
  error. `examples/ssr`: an axum server sends each page's HTML, the client hydrates it (checked in Chrome: the
  server's nodes stay and respond; a mismatched page is refused). Without `hydrate`, the client renders over the
  page, and no hydration code is in the bundle. Not yet: replaying events from before the script loads, streaming,
  async data (Suspense) on the server; text in a region is replaced by an equal text node rather than adopted.
* Installing in the browser (`lazuli::install`): the whole app cached by a service worker, so a typed URL is
  answered from the cache (the client renders it; no server render) and what is gated behind it is there. Not a PWA
  manifest's install, and separate from the network. `install::state()` (a signal: not available, not installed
  with its download size, installing with progress, installed and whether an update waits), `enable_install()`,
  `apply_update()`. Gates, views like any other (a page, a widget): `installed!(Feature, fallback = Prompt)`
  (`Feature` a chunk fetched only once installed; `Prompt` the app's own), `native_only!(Feature, fallback =
  GetTheApp)` (`Feature` not in the web build at all). A server renders the prompts (a browser that has not
  installed), in the page's layout. Natively everything is there. `examples/install`: Chrome from not installed
  through installing to typed URLs served without the server; Blitz. Not yet: the installed app's typed URL asking the
  server for the page's data only (route data), offline (the network signal, local data).
* Platforms: which builds a part of an app is in, decided when it is compiled. An expression of names (`web`,
  `desktop`, `macos`, `windows`, `linux`, `android`, `ios`, `mobile`, `native`, and the app's own from its
  Cargo.toml's `[package.metadata.lazuli.platforms]`), `|`, `&`, `!`, parentheses and `cfg(..)`:
  `platform="desktop | android"` on any element or component in `view!` (a link: elsewhere it is not there),
  `#[platform("..")]` on a route in `routes!`, `#[platform("..")]` on an item, `is_platform!("..")`, and `on!("..", Feature, fallback = Prompt)` (what
  `native_only!` is). The web's server renders as `web`. lazuli-cli says which platform a build is for
  (`lazuli_platform`); without it the target does. The router's `app::status_of(url)` is 404 for a path no route matches (a
  route not on this platform) or the app's not-found route (`#[not_found]` in `routes!`), for a server to send.
  `examples/install`: a handheld-only page (an app-defined name) with no link, route or code on the web, its URL a 404.
* Conditions checked when the app runs (`lazuli::platform`): `supports(Capability::Bluetooth)` (on the web the
  browser's own feature: `navigator.bluetooth`, ...; natively what a plugin `provide`s), `permission(..)` (a signal:
  unsupported, not asked, granted, denied; `request(..)` asks where the platform asks by using it), `os()` (name, and
  natively its version: `os().is_at_least(17, 0)`), and `client(f)` for any condition of the app's own that the
  browser may answer differently from the server. Capabilities are named as Dioxus's `[permissions]` keys. Each is
  false or unknown on a server and while the client hydrates (the server's fallbacks are adopted), then the client's
  answer takes over. Use them in `<Show when=..>` (a widget), a route's `when` with its `fallback` (or none: the route
  is as if not there, and its path is a 404), or text. `examples/install`: /devices gated on Bluetooth (Chrome: the
  server's fallback adopted, then the page; its chunk loaded only then; Blitz: the fallback until a plugin provides
  Bluetooth).
* `cli/` (lazuli-cli): the `lazuli` command. `lazuli build` builds the client (limonite), its `#[wasm]` functions and
  the server at once, with a progress bar each, into `target/lazuli/`. `lazuli serve` then runs the app's server, or
  serves the client's files itself. `cli/README.md` has the conventions.
* The portable layer is the general-purpose `port/` crate at the repository root (`port/PORT.md`).
