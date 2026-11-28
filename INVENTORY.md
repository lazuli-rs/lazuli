# Inventory: what Solid 2.0's reactive core uses from JS

Status: inventory done 2026-11-27; the portable layer is designed from it. Source read: `solid-js` and
`@solidjs/signals` **2.0.4** (git tag `solid-js@2.0.4`, commit `5420b4a7`, MIT, author Ryan Carniato), in the
`solidjs/solid` monorepo, `packages/signals`.

Lazuli is the working name of the derived product ("based on Solid 2.0"). The portable layer is a separate,
general-purpose crate (working name `port` here); Lazuli is its first real user, and the place its decisions get tested.

## Size

| Part | Lines |
|---|---|
| `packages/signals/src` | 32,057 |
| of which whole development-only modules (`dev.ts`, `attribution*.ts`, `invariants.ts`) | about 7,800 |
| plus inline `__DEV__`/`__OBSERVE__`/`__TEST__` blocks (about 330 sites) | perhaps 1,000–2,000 |
| production code | about 22,000–23,000 |
| `packages/signals/tests`: 560 test files | about 143,000 |

The core proper (`src/core/`: core, scheduler, graph, heap, owner, effect, async, lanes, seat, verdict) is about 11,000
production lines and tightly coupled. Around it: stores (`src/store/`, about 6,800), list mapping (`map.ts`), boundaries,
`from`, `deferred`, `reveal`, `affects`.

## The shape of the core

Plain JS objects with mutable fields that point at each other, and bit flags:

* **Dependency edges** are `Link` objects (`_dep`, `_sub`, `_nextDep`, `_prevSub`, `_nextSub`, `_gen`), each in two
  intrusive doubly-linked lists at once: the source's subscribers and the computation's dependencies (after
  alien-signals, `graph.ts`).
* **Owners** form a tree: `_parent`, `_firstChild`, `_nextSibling`, `_prevSibling`, plus `_disposal` (one function or an
  array) and `_context` (a dictionary keyed by symbols or strings).
* **The scheduler's height-ordered heap** links through fields on the nodes (`_nextHeap`, `_prevHeap`, `_height`).
* **Rare state** lives in a lazily allocated extension object `_x` (in-flight promise, error, pending sources, ...).
* **State** is integer bit flags (`_config`, `_flags`, `_statusFlags`) and counters (`_time`, `_gen`).
* **Collections:** `Set`s and `Map`s keyed by node identity (visited sets, pending sources, readers), and `WeakMap`
  side tables keyed by nodes or by user objects.

So the core is mostly an object graph with cycles (a signal reaches its subscribers through links, and they reach it
back), which JS's garbage collector frees once unreachable. That is the central question for native builds (below).

## Built-ins by purpose, and the portable counterpart

| JS | Used for | Portable layer |
|---|---|---|
| object literals and classes with mutable fields | every node, link, owner | a declared object type: shared, identity, nullable references, fields set through `&self` |
| `Map` (38 uses) | key → row in list diffs and reconcile; reader → source; caches | `Map<K, V>`: insertion order (JS guarantees it), keys by SameValueZero (numbers, strings, booleans by value; objects by identity) |
| `Set` (68) | pending-work registries, visited sets, key sets, set algebra | `Set<T>`, same key rules; one subclass adds a field (`.u` chain) and needs a plain struct instead |
| `WeakMap` (41), `WeakSet` (11) | user object → its store target (same object, same proxy); per-node side tables; `markRaw` | `WeakMap`/`WeakSet` keyed by object identity, entries gone when the key is |
| `WeakRef`, `FinalizationRegistry` | development tier and the GC test only | later, if at all |
| `Symbol(desc)` | brand keys on proxies (`$PROXY`, `$TARGET`, `$TRACK`), sentinels, context keys | `Symbol`: a unique identity with a description; usable as a key |
| `Symbol.asyncIterator`, `"@@observable"` | detecting and making async iterables | an async-iterator trait plus the JS protocol on the web |
| arrays: `push`, `splice`, `slice`, `indexOf`, `includes`, `length =` | everywhere | `Array<T>`: shared handle, JS method names, `set_length` |
| `queueMicrotask` (12), `setTimeout` (5) | the automatic flush after a write; `resolve`/`until`/`from` delivery; `until`'s timeout | `queue_microtask`, `set_timeout`/`clear_timeout`: the real ones on the web; natively a small event loop |
| `Promise`, `.then` (no `async`/`await` in the library) | values a computation returns; `resolve`/`until`/`refresh`; landing in-flight work | `Promise<T>` with JS's exact semantics, including the tick counts of thenable assimilation (tests count microtask ticks) |
| `throw`/`try`/`catch`/`finally` (83/62/28/31) | errors; **`NotReadyError` as control flow** (a read of a pending value throws it); `finally` restores global state | `Result<T, Thrown>`, `?`, `match`; `finally` as a guard or an explicit restore; never panics |
| `instanceof` (33) | `NotReadyError` and the other error classes; a few internal classes | an error enum, plus downcasting for user errors carried through |
| `typeof x === "function"` and similar | "a function or a value" in many APIs (below) | separate Rust constructors or enums; the JS bindings do the `typeof` dispatch |
| `Proxy`, `Reflect.*`, `Object.*` (descriptors, prototypes, `create(null)`, `__lookupGetter__`) | stores, projections, `merge`/`omit` views | a dynamic object model (below); not needed for the core |
| `console.warn`/`error` | development diagnostics: `[CODE] message`, footers once per code | a console facade the tests can watch |
| `globalThis`, `Symbol.for` | development tier publishing records | later |

## Where the JS relies on dynamic typing

* "A function or a value": `createSignal(fn)` is a writable memo, `createStore(fn)` a derived store, a setter's
  argument may be an updater, `merge` turns a function source into a memo, `omit` takes a key list or a predicate,
  `storePath` parts are a key, keys, a filter function or a `{from, to, by}` range.
* Return values sniffed at run time: a computation may return a value, a thenable or an async iterable.
* `from` accepts a subscribe function, an object with `subscribe`, or an async iterable; a teardown is a function or
  `{unsubscribe}`.
* `x?.[$TARGET]` tells store proxies, accessors and plain values apart.
* Ad-hoc fields on foreign objects (`.u` on a `Set`, `px`/`pxv` on nodes); modules install hooks into static slots so
  unused features tree-shake away.

In Rust each of these becomes explicit (an enum, a trait, a separate function). The JS bindings keep Solid's exact
signatures and do the dispatch, so Solid's tests see the JS API unchanged.

## What Solid's tests need

* **The suite imports the TypeScript source in its development tier** (`__DEV__`, `__OBSERVE__`, `__TEST__` all on),
  not a built package; vitest, node environment, fake timers in 27 files. The bindings stand in through a vitest alias
  for `src/index.js`, and must behave like the development tier: error codes such as `[PENDING_ASYNC_UNTRACKED_READ]`,
  `console.warn`/`error` output (65 files spy on the console), the error classes.
* **About 96 files reach into internals** (private `_` fields, `src/core/*`, flag constants, `DEV.hooks`): not
  applicable to a port. About 8 test the build artifacts (dist, tree-shaking, byte ceilings, GC). The rest, roughly 450
  files, test through the public API and are the bar.
* **Timing must match JS exactly:** writes flush on a microtask; `await Promise.resolve()` (175 files) and `flush()`
  (564) step it; promise rejections and resolutions land on counted ticks; effect order (render effects before user
  effects; children disposed before parents; cleanups in reverse order) is asserted.
* **User errors keep their identity** when rethrown (`"boom"`, falsy errors); `StatusError` wraps the original as
  `cause`.

## Decisions this raises

1. **Native object graphs.** On the web every object is a JS object and the garbage collector frees cycles. Natively
   the graph is full of cycles (signal ↔ link ↔ computation; owner ↔ child; heap links). The options:
   * reference counting with explicit unlinking on dispose: Solid does dispose owned nodes and unlink their edges, but
     a signal nobody disposes, still linked to a live computation's link, is a cycle that leaks;
   * a cycle-collecting or tracing collector for the portable object type;
   * an arena per reactive runtime with generational ids: no cycles to collect, nodes freed on disposal, unowned nodes
     live until the runtime ends.
2. **`throw` as `Result`.** Every read inside a computation can "throw" (not ready, or a source's error), so Rust code
   reads with `?`: `let n = count.get()?;`. That is close to the JS and works the same on both targets; the cost is a
   `?` on every read, in Lazuli's code and in apps written in Rust.
3. **A native event loop** in the portable layer: microtasks, timers and a `Promise` with JS's semantics, so native
   Lazuli has the same timing the tests assert. A native UI loop later drives it.
4. **Stores** need a dynamic object model (ordered string and symbol keys, presence apart from `undefined`,
   descriptors with getters, prototypes, array versus object) and interception of reads and writes. On the web that is
   a real `Proxy`; natively it is a dynamic object type in the portable layer. A typed Rust store API (per-field
   signals, as a derive) could sit on top. Decided when stores come, after the core.
5. **A development tier**: `cfg(feature = "dev")` with Solid's diagnostics and codes (`dev.ts`, about 1,700 lines),
   because the tests expect them. Attribution (about 5,000 lines) can come much later or not at all.
