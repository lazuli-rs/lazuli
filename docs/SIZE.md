# Output size: seeing it and keeping it down

## `limonite size`

```
limonite size                  # bytes per crate, before minifying, and brotli
limonite size --why <text>     # why each matching function is in the output
limonite size --heavy [n]      # what retains the most (default 15)
```

`<text>` matches a function's output name, its Rust path (`core::fmt::float`), or a crate name. For each match
`--why` prints the shortest chain from the program's start (`main`, the exports, the module's start-up code) and how
much removing it would save (its *retained* size: what nothing else reaches). `--heavy` ranks every function, static,
vtable and class by retained size, with the nearest caller outside the standard library.

```
40.9 KB  <str as std::fmt::Debug>::fmt  (core, library/core/src/fmt/mod.rs:2918)
  from main  (counter, src/main.rs:1)
    -> lazuli_signals::core::owner::createOwner  (signals/src/core/owner.rs:206)
    -> lazuli_signals::core::owner::inheritId  (signals/src/core/owner.rs:160)
    -> JsError$ThrownValue
    -> <lazuli_signals::core::error::JsError as std::fmt::Debug>::fmt  (signals/src/core/error.rs:11)
    -> <str as std::fmt::Debug>::fmt
```

The data is the backend's own reference graph, the one it uses to decide what to keep (compiler/src/module.rs,
`JS_REPORT`): every kept function, static, vtable and class, what its final text names, and its bytes, crate, path
and source location. It is written to `target/js-size/<crate>.graph.json`.

## Runtime areas a package avoids

```toml
[package.metadata.limonite]
avoid = ["float-format", "debug-escape"]   # a warning when reached
deny = ["sort"]                            # an error: the build fails
```

```
warning: debug-escape reached from <Price as std::fmt::Debug>::fmt (src/main.rs:1)
    -> <str as std::fmt::Debug>::fmt (library/core/src/fmt/mod.rs:2918)
  = help: a derived Debug on a type holding a String escapes it; write Debug by hand with f.write_str
error: sort reached from main (src/main.rs:3)
  = help: port::sort_by_key is a small stable sort on the web
```

The chain starts at the last frame in the package's own code (or its dependencies'), not the standard library's.

| Area | What it is | Instead |
|---|---|---|
| `float-format` | Rust's float formatting (`{:e}`, `{:.3}`; a plain `{}` of a float the backend lowers itself) | `port::number_to_string` (JS's `String(n)`) |
| `float-parse` | `str::parse::<f64>` | `port::string_to_number` (JS's `Number(s)`) |
| `debug-escape` | `Debug` of a `str`/`char` (string escaping tables), as a derived `Debug` writes | `Debug` by hand with `f.write_str` |
| `sort` | `slice::sort*` | `port::sort_by_key` |
| `hash-map` | `std::collections::HashMap` (SipHash, the random seed) | `port::Map` |
| `fmt` | `format!`, `to_string`: Rust's formatter | `push_str` |

## What was cut this way (the Lazuli counter, brotli of the minified bundle)

| | |
|---|---|
| start | 105 KB |
| store modules installed on first use, not by the core (as importing them does in JS) | 89 KB |
| JS's own number text and parsing, a small sort on the web | 85 KB |
| the renderer's number text through `port::number_to_string` (Rust float formatting, 70.6 KB retained) | |
| error types' `Debug` written plainly (Rust string escaping, 40.9 KB retained) | 67 KB |
| `Rc` counts skipped where nothing can observe them (below; 865 KB to 656 KB unminified) | 56.8 KB |
| lazuli-signals' thread-locals initialized `const { .. }` (no lazy-init storage and its initializer per thread-local) | 54.7 KB |
| functions and classes that are the same text but for their name merged (compiler/src/module.rs, `merge_same`) | 53.0 KB |
| `LocalKey::with` without the "during or after destruction" check: never null with no threads (patch-std.py) | 51.4 KB |
| library functions that are one expression (a thread-local's accessor) put in place everywhere (inline.rs, `exprs`) | 50.4 KB |
| lanes, guesses and verdict installed only when the program uses them, as Solid's bundles do (`js:weak`, below) | 40.5 KB |
| constructor arguments that are the same literal everywhere set in the constructor; field-by-field copies as `C.$copy(x)` | 40.1 KB |
| `TypeId`s compared as four address words (core's fallback built a BigInt each time: also 20x faster) | 39.5 KB |
| `Result`: `Ok(v)` is `v` itself, `Err(e)` a small `$Err` (when nothing the Ok type holds can be one) | 39.3 KB |
| a pointer to a `dyn Fn`/`dyn FnMut` is a JS function, called as `f(x)` (made once per `Rc`, shared by its clones) | 38.7 KB |
| all of the above measured again with `view!`'s hydration changes (hydration's own code only with `hydrate`) | 37.8 KB |
| Solid's own counter, for scale | 12.5 KB |

TodoMVC over the same steps: 72.4 KB to 51.8 KB. Speed (headless Chrome, median of 5): 10,000 counter clicks took
935 ms before the `TypeId` change and 42 ms after; adding, toggling and removing 200 todos 1205 ms, then 173 ms.

**`js:weak`** (imports.rs): `#[link_name = "js:weak"] fn weak(f: fn())` calls `f`, a module's `install`, only when
the program uses something else of that module (a function or a static whose path is in it); otherwise `f` and what
only it reaches are left out. It is how a bundler treats a `sideEffects: false` package: a module is in the bundle
when something imports from it. lazuli-signals' `init` installs lanes, guesses and verdict this way (`imported!`);
natively it is a plain call. `JS_WEAK_REPORT=1` prints which modules were kept and what used them. References are
read from the output's text, so the reachability pass ignores a function's own variable names, properties
(`x.name`), object keys and a class's own fields.

What remains is mostly Solid's core as compiled Rust; the next lever is the backend's output itself.

### Against other frameworks (the same counter, brotli of what the browser downloads)

| | |
|---|---|
| Solid 2.0.4 (its JSX compiled, bundled and minified by esbuild) | 12.3 KB |
| Lazuli (`lazuli build --release`: limonite, then oxc on the app and its runtime as one module) | 37.3 KB |
| Dioxus 0.8.0-alpha.4, `dx bundle --web --release` with size settings (`opt-level = "z"`, LTO, one codegen unit, `panic = "abort"`, strip) | 146.1 KB (138.0 wasm, 8.1 JS) |
| Dioxus 0.8.0-alpha.4, `dx bundle --web --release` as it comes | 186.5 KB (175.5 wasm, 10.9 JS) |

Both Dioxus builds were checked in headless Chrome (three clicks: `count: 3`). `dx` ran `wasm-opt` on them (running
`wasm-opt -Oz` again saves 0.1%).

### Where the rest is, against Solid's own counter

`node harness/size.mjs examples/counter --solid <dir>` measures all of this again (after `limonite size` in the
example; the comment at its top says how to install a Solid to compare with).

Solid 2.0.4's counter (the same three elements, its JSX compiled as babel-preset-solid writes it, bundled by esbuild):
32.3 KB minified, 12.3 KB brotli, of which `@solidjs/signals` is 25.3 KB and `@solidjs/web` 6.6 KB. Lazuli's: 152.4 KB
minified, 37.8 KB brotli (3.1x; minified 4.7x: compiled code compresses better).

* **Not more of Solid.** The two keep about the same functions of the signals core: 106 of the 160 names in ours are
  functions in Solid's bundle, and most of the others are classes there.
* **The same functions, 2.7x the text.** The 98 functions in both, minified the same way with names kept: 68.5 KB
  against 25.4 KB. Patterns that are Rust's in the output, across the whole counter (202.6 KB minified, names kept):
  control flow rebuilt from MIR as labelled blocks (1,083 labels and breaks, 7.4 KB); panic checks with their message
  and location (57, 5.0 KB); integer wrapping (`>>>0`, `|0`: 247, 0.8 KB); `Vec::get`'s Option from an array read
  (23, 0.7 KB). The rest is spread thin: temporaries, enums as tagged objects where Solid keeps `null | fn | fn[]` in
  one field (`runDisposal`), what the port's Rust spells out.
* **What Solid has no counterpart for:** rt.js (18.0 KB of the minified bundle), port's `Value` and type erasure (8%
  before minifying), vtables and closure environments (7%), closure call shims (3%), thread-local accessors (2%).
  core, alloc and std together are under 10%.
* **Inlining is not it.** Less MIR inlining is bigger: thresholds 100/300 (limonite's): 37.8 KB; 50/100: 38.0 KB;
  25/50: 47.2 KB; none: 51.8 KB.

## Rc without counting

JS's collector frees memory, so the backend keeps an `Rc<T>`'s counts only for a `T` whose counts something can
observe: code reading them (`get_mut`, `make_mut`, `try_unwrap`, `strong_count`, `Weak::upgrade`, ...), a drop
that does something visible, or an allocation shared with such a `T` (unsizing, `from_raw`). For every other `T`,
clones and drops of `Rc<T>` and `Weak<T>` do nothing and `T` is never dropped (compiler/src/rcfree.rs, patched std
in patch-std.py). `JS_RC_REPORT=1` prints which types keep their counts and why; `JS_KEEP_RC_COUNTS=1` keeps all of
them (limonite rebuilds when it changes).
