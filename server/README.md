# lazuli-server

Server functions for Lazuli, with Dioxus 0.8's syntax. A function declared with `#[get]`, `#[post]`, `#[put]`,
`#[patch]` or `#[delete]` is an axum handler on the server and an HTTP call on the client, which app code calls
like any async function, in the browser (compiled by limonite) and natively (a Blitz window).

```rust
use lazuli_server::{get, post, ServerFnError};

#[get("/api/todos?page&limit")]                       // query parameters
pub async fn list_todos(page: u32, limit: Option<u32>) -> Result<Vec<Todo>, ServerFnError> { .. }

#[get("/api/todos/{id}")]                             // a path parameter
pub async fn get_todo(id: u32) -> Result<Todo, ServerFnError> { .. }

#[post("/api/todos")]                                 // other arguments: a JSON object, the body
pub async fn add_todo(title: String) -> Result<Todo, ServerFnError> { .. }

// app code, on every target
spawn_local(async move { match list_todos(1, Some(10)).await { Ok(t) => todos.set(t), Err(e) => .. } });
```

* **The app's `server` feature** (`[features] server = ["lazuli-server/server"]`, as Dioxus asks) decides which side
  a build is. With it, the function stays as written and its handler is registered (inventory);
  `lazuli_server::router()` is an axum `Router` of all of them. Without it, the body is replaced by a request to
  `base_url()` + the route. A crate with no `server` feature gets a compile error saying so.
* **Base URL**: on the web the page's origin (the request's path alone, which `fetch` resolves against the page);
  natively `set_base_url("http://host:port")` or `LAZULI_SERVER_URL`, else the call fails with
  `ServerFnError::Request` saying what to set.
* **Arguments**: path parameters (`{id}`, `:id`, a last `{*rest}`) are `Display` on the client and `Deserialize` on
  the server; query parameters (`?a&b`, `?name=binding`, or one struct as `?{params}`) and body arguments are serde
  types. `GET` has no body: an argument that is neither in the path nor the query is a compile error there.
* **Results**: `Result<T, ServerFnError>` (or `ServerFnResult<T>`). `Ok` is JSON with status 200; `Err` takes its
  status from the error (`ServerFnError::status(404, "no todo #3")`, 500 by default) and sends
  `{"message", "code", "data": <the ServerFnError>}`. Undecodable arguments are `ServerFnError::Args` with the
  rejection's status (400, 415, 422). The client turns any of these, a body that is not JSON, or a network failure,
  back into a `ServerFnError`. A `ServerError`'s `details` are an `ErrorDetails`: any JSON value kept as its text
  (`ErrorDetails::new(&v)`, `.json()`, `.read::<T>()`, `From<serde_json::Value>`), on the wire the value itself, as
  Dioxus's `Option<serde_json::Value>` is.
* **JSON**: serde_json natively (the server, a native client). The web client uses its own codec (`src/json.rs`,
  `lazuli_server::json`): the same text and number rules as serde_json, with no text machinery behind its errors
  (below, Size). Floats are read exactly on both targets (serde_json's `float_roundtrip`; JS's `Number` on the
  web). The one difference: serde_json also reads a struct from an array of its fields, which it never writes.
* **Linking**: registration happens in the crate that declares the functions; a server binary that never uses that
  crate (a `src/bin/server.rs` beside a library) does not link it, so `router()` panics when it finds no function.
  `use my_app as _;` in the binary links it.
* Handlers are plain axum handlers: the function's future must be `Send` on the server.

`examples/serverfn` is a server binary and a client app using all of it, checked natively (`cargo test`: the
server started on a free port, every function called through the native client, the app driven in Blitz) and in
headless Chrome (`web-check.mjs`: the limonite-built client served by the axum server itself).

Tests: `cargo test` (the client against a scripted server, tests/client.rs), `cargo test --features server` (the
handlers over HTTP, tests/server.rs), and tests/json.rs on both targets (`cargo test`, `node ../../limonite/bin/limonite.mjs
test`): the web codec against serde_json, written text and values read (nested structs, enums in each serde form,
`Option`, `Vec`, maps with number and `bool` keys, integers to 128 bits, thousands of random `f64`/`f32` bit
patterns, strings with escapes and non-ASCII text), the inputs both refuse, and the error payloads against
Dioxus's own derived `ServerFnError`.

## What comes from Dioxus, and why (decided 2026-11-27)

Investigated: `dioxus-fullstack`, `dioxus-fullstack-macro`, `dioxus-fullstack-core` and `dioxus-server`, all
0.8.0-alpha.4.

| Crate | What it holds | Its dependencies | Used? |
|---|---|---|---|
| dioxus-fullstack | the macro's runtime: the autoref "magic" encoders/decoders (`magic.rs`), `ClientRequest` (reqwest natively, gloo-net/web-sys on wasm), payloads (JSON, CBOR, MessagePack, postcard, forms, files, SSE, streams, websockets) | dioxus-vdom, dioxus-signals, dioxus-hooks, dioxus-html, dioxus-fullstack-core, reqwest, gloo-net, wasm-bindgen, js-sys, web-sys, tokio, tungstenite... (the UI ones unconditionally) | no |
| dioxus-fullstack-core | `ServerFnError`, `HttpError`, `FullstackContext`, the hydration transport, `use_server_future`/loaders (UI hooks), streaming | dioxus-vdom, dioxus-signals, dioxus-hooks, dioxus-document, dioxus-history, generational-box (unconditionally) | no |
| dioxus-fullstack-macro | `#[get]`/`#[post]`/..., `#[server]`: route parsing and code generation | syn, quote, xxhash, convert_case, const_format (no UI) | no; route syntax adapted |
| dioxus-server | registration (`ServerFunction`, inventory), SSR, incremental rendering, `launch`, `FullstackState` running handlers on a local pool | the whole Dioxus runtime, axum, tokio | no; registration pattern adapted |

**No Dioxus crate is a dependency.** Each runtime crate pulls Dioxus's virtual DOM and signals into every build
that uses it (the client included), which is what Lazuli must not ship. The macro crate is the only one without
them, but it cannot be used on its own: its expansion names `dioxus_fullstack::…` and `dioxus_server::…` items (the
`ServerFnEncoder`/`ServerFnDecoder` autoref traits, `ClientRequest`, `FullstackContext`, `dioxus_server::ServerFunction`
with Dioxus's router state). Using it would mean shipping crates under those names that reproduce `magic.rs` and the
client: an internal, alpha-stage interface that changes between alphas, for a macro whose useful part (parsing the
route) is a few hundred lines.

**Adapted, with the notice below:**
* the route syntax and its rules (`RouteParser`, `PathParam`, `QueryParam` in dioxus-fullstack-macro): `{id}` and
  `:id` captures, a last wildcard, `?a&b`, `?name=binding`, a catch-all `?{params}`;
* the `server` feature in the app's crate, and the compile error when it is missing (`deny(unexpected_cfgs)` with a
  reason);
* `ServerFnError` and `RequestError` (dioxus-fullstack-core `error.rs`) with the same variants and serialized form,
  and `ErrorPayload` (`magic.rs`); the decoding rules for responses (`decode_client_response`/`decode_client_err`);
* the wire format: the body as a JSON object of the named arguments, JSON results, the error payload; so for what
  both support, a Lazuli client and a Dioxus 0.8 server (or the reverse) should speak the same HTTP (not tested);
* registration through inventory (`ServerFunction` in dioxus-server `serverfn.rs`), without `FullstackState`.

**Used as dependencies instead:** axum 0.8 (handlers, `Path`/`Query`/`Json` extractors), inventory, serde,
serde_json (natively; features `raw_value` for `ErrorDetails` and `float_roundtrip`), serde_urlencoded, and port's
`fetch` for the client (JS's `fetch` on the web, ureq natively), so the client side compiles with limonite like the rest
of Lazuli.

**Not here (Dioxus has them):** `#[server]` (prefix and hashed paths), server-only extractor arguments
(`#[get("/x", session: Session)]`), `#[middleware]`, encodings other than JSON, streaming, files, websockets, custom
error types (`Result<T, MyError>`, `anyhow`, `StatusCode`), `FullstackContext` (request headers, response headers),
`!Send` handlers (Dioxus runs them on a local pool), nested query structures (Dioxus uses serde_qs; this is
serde_urlencoded, flat), and generic server functions.

## Size (limonite, examples/serverfn, 2026-11-27)

The example's client, against the same UI with local async functions instead of server functions (all three
built with one backend; brotli of `limonite size`, and of esbuild's minified bundle):

| | `limonite size` | minified |
|---|---|---|
| with serde_json on the web | 120.5 KB (881.2 KB of JS) | 94.5 KB |
| with the web codec (now) | 76.8 KB (521.5 KB) | 59.4 KB |
| local async functions | 67.2 KB (447.1 KB) | 52.8 KB |

Server functions added 53 KB brotli and now add about 10 KB (7 KB minified): the request (port's `fetch`), the
codec, `ServerFnError`'s decoding, and serde_urlencoded for the query.

What was there (`limonite size --why`, `--heavy`): serde_json formats its error messages when it makes them, whether or
not one ever happens, and no feature turns that off. `peek_invalid_type` writes `invalid type: floating point
`1.5``, which brought in the float printer zmij (60.1 KB retained, 44.8 KB of it its tables), Rust's string escaping
(`escape_debug_ext` through serde's `Unexpected` Display, 26.7 KB), and line/column counting (`parse_line_col`, 28.1
KB). `ServerFnError`'s derived `Deserialize` held 47.9 KB, and `details: Option<serde_json::Value>` brought in
`Value`'s visitor and `BTreeMap::insert` (19.2 KB).

What took it away:
* **The web codec** (`src/json.rs`, about 1,000 lines): serde's `Serializer` and `Deserializer` over JSON text,
  writing and reading what serde_json does. Its errors are plain messages, with a value in one written as JSON or
  by JS, never by `Debug` or Rust's float printer. Floats use JS's own number text and parsing (`String(n)`,
  `Number(s)` through port), laid out in serde_json's notation. Each `deserialize_*` takes only its own kind of value,
  as serde_json's do, so a type brings in only the `visit_*` methods it needs, and every mismatch is one error made
  in one place.
* **Text, not `JSON.parse`**: it parses the text itself rather than walking the result of JS's `JSON.parse`. That
  keeps serde_json's rules, which `JSON.parse` would lose: integers beyond 2^53 (`u64`, `i128`) read exactly, `1.0`
  is not an integer, object keys in their order (JS puts integer-like ones first), duplicate fields an error, and
  borrowed strings. It also saves converting the body to a JS string and every string back.
* **`ServerFnError` and `RequestError` deserialized by hand**, in the derived form (checked against a derived copy
  of Dioxus's), and `details` as JSON text (`ErrorDetails`), through serde_json's `RawValue` protocol natively and the
  codec's on the web. An error body is decoded in one pass.

Left: serde_urlencoded formats a float query parameter with ryu (not in this example); `ServerFnError`'s derived
`Debug` (unused here) would escape its strings; the async request (7 KB of JS) is mostly port's `fetch` future.

## Notice

Parts of this crate and of `macros/` are adapted from Dioxus (https://github.com/DioxusLabs/dioxus): from
dioxus-fullstack-macro, dioxus-fullstack-core, dioxus-fullstack and dioxus-server 0.8.0-alpha.4, by Jonathan
Kelley, Evan Almloff and the Dioxus contributors, licensed MIT OR Apache-2.0, used here under the MIT license:

> Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
> documentation files (the "Software"), to deal in the Software without restriction, including without limitation
> the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to
> permit persons to whom the Software is furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all copies or substantial portions of
> the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE
> WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
> COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
> OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

The crates as published carry no license file; the copyright holders are those named in their `Cargo.toml`
(`authors`) and the Dioxus repository's own license files.

## What is left for fullstack

* **Serving the client's files**: the example's server serves limonite's `target/js` by hand (a fallback handler); a
  helper here (or the CLI, with manganis for hashed asset names) should do it, with caching headers and compression.
* **SSR**: rendering the app to HTML on the server. Lazuli's renderer is Solid's universal renderer over a host's
  node operations, so a string (or `blitz-dom`) host on the server is the seam; server functions called during SSR
  would run directly (they already do with `server`).
* **Hydration**: the client adopting the server's DOM instead of building it, and the data the server already
  fetched travelling in the page (Dioxus's `transport.rs`, Solid's `sharedConfig`/`renderToString` + `hydrate`), so
  the first render does not call the server functions again.
* **Request context**: headers, cookies and the response's headers inside a server function (Dioxus's
  `FullstackContext` and server-only extractor arguments), for sessions and auth.
* Streaming and other encodings, if an app needs them.
