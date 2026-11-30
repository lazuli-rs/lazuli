# Porting Kobalte 2.0 to Rust: the plan

Status (2026-11-29): **begun.** `polymorphic/`, `separator/`, `button/` and `collapsible/` are ported (`ui/kobalte`,
crate `lazuli-kobalte`), with `primitives/` `create-tag-name`, `create-disclosure-state`, `create-register-id` and
`@kobalte/utils`' `callHandler`; the Solid Primitives they stand on in `ui/solid-primitives` (`controlled-signal`,
`presence`, `props`' `combineStyle`, `utils`). Kobalte's own tests for them pass on the port's JS build:
`polymorphic.test` 2/2, `separator.test` 8/8, `button.test` 15/15, `collapsible.test` 4/4 (`node harness/check.mjs
kobalte`), and natively in Blitz (`tests/`: Separator 8, Button 16, Collapsible 4).

## What and why

Kobalte (kobaltedev/kobalte, `@kobalte/core` 2.0.0, Solid 2.0) is a library of headless, accessible components:
focus, keyboard, ARIA, dismissal, positioning, no styles. Lazuli ports it, rather than UI SDK (vercel-labs/ui), for
now: Kobalte is written in Solid, so it ports the way Solid Router did, its tests gating the port; and it reads the
page synchronously far less (31 `getBoundingClientRect`, 7 `activeElement`), which the webview can't do. UI SDK comes
back when Blitz is ready for whole apps (decided with the user, 2026-11-29). A styled layer on top (shadcn-style,
shadcn-solid's Kobalte components as the model) and charts (SVG) come later.

Pinned: **e3b5697** (2026-11-28). Kobalte's files are its own: copied into a work folder for its tests, never
changed, never committed here. LICENSE-KOBALTE.md is its license.

## How it is ported

* **One module per TypeScript file**, Kobalte's names (`separator/separator-root.tsx` is
  `src/separator/separator_root.rs`, `SeparatorRoot`), each file's credits kept (react-spectrum, Radix, ariakit).
* **Props are objects inside, typed outside** (decided with the user). A component's body takes a props object, as
  Solid's does, so Kobalte's `merge`/`omit`/spread code ports line by line: `lazuli::props` (`get`, `merge`, `omit`,
  `ref_to`) and `props!`, which writes what Solid's compiler makes of JSX props:
  `<Polymorphic as="hr" role={..} {...others} />` is
  `Polymorphic(props!{ "as": "hr", "role" => .., ..&others }?)`. Typed builders for apps come later, generated over
  the objects (each component's own props checked, the rest open attributes spread onto its element).
* **What Lazuli needed first**, done before the first component: the webview's handlers run while the event happens
  (`preventDefault` and `stopPropagation` work there; Kobalte calls `preventDefault` 174 times); spreads in `view!`;
  `Dynamic` (solid-js's `dynamicCore`, `@solidjs/web`'s `Dynamic`), under `Polymorphic`; element identity natively
  (two handles to one node are `===`: `facade/tests/identity.rs`).
* **Types have no runtime part.** `PolymorphicProps`, `OverrideProps` and the like are not ported; the docs of each
  component say which props it takes.

## Checks

* `node harness/check.mjs kobalte` (`KOBALTE_WORK`: a work folder outside the repository): for each ported file,
  Kobalte's own tests with that file swapped for Lazuli's build (`harness/kobalte`: `@solidjs/signals` is Lazuli's
  port, the ported files the port's exports, `kobalte_<file>_<name>` in `signals-js/src/kobalte.rs`). Every one must
  pass. `SOLID=1 harness/kobalte/run.sh <work>` is the baseline on Solid's own signals and Kobalte's own files.
* `cargo test` in `ui/kobalte`: Kobalte's tests for each component again, natively in Blitz (`tests/separator.rs`).

## The order

Each step brings in one new piece of what Kobalte stands on:

1. Separator and Button (done): the polymorphic `as`, the element's tag and attributes read back
   (`lazuli::view::tag_name`, `get_attribute`).
2. Collapsible (done): `@solid-primitives/presence`, Solid's context provider and `createUniqueId`
   (`lazuli::flow`), and the element's style and box (`lazuli::dom`, on every renderer).
3. Tabs: selection and roving focus (`list/`, `selection/`).
4. Dialog: the focus scope, the dismissable layer, scroll lock, portals.
5. Popover: the popper, on floating-ui (async `computePosition`; its DOM platform behind a seam natively).

Then the rest by what apps need. Kobalte's other dependencies: 15 `@solid-primitives` packages (Solid code, ported
beside it as they're reached), `@internationalized/number`.

## Ledger: where the port differs, and why

* **Native getters** (port 0.1.6). `props!`'s `"key" => expr` is a getter property, as Solid's compiled props are;
  port's native objects have had accessor properties since 0.1.6 (asked of Limonite for this port), so the
  components render natively as on the web.
* **`Dynamic`'s unported parts:** server components' bindings and a component that is a promise fail clearly
  (lazuli-universal's `dynamicCore`). A spread's `children` go into any element, a void one too, as in Solid.
* **Collapsible's size is read with `lazuli::dom::measure_then`** (`collapsible-content.tsx`), not
  `el.getBoundingClientRect()`: in the webview the page is another process and answers later, so the size is applied
  when it arrives (decided with the user after a demo: within a frame it looks the same as the browser's). On the web
  and in Blitz it is read at once, as Kobalte does. The one change to Kobalte's code so far.
* **`@solid-primitives/presence`'s `animations` option** (waiting on the element's running CSS animations,
  `getAnimations`) is not ported and says so; durations work. Kobalte's Collapsible doesn't use it.
* **Animation frames natively** are a frame's time (16 ms, `lazuli::dom::request_animation_frame`): Blitz and the
  webview's host draw on demand, with no frame clock to ask.
* **Found by the port, fixed in Lazuli** (each as Solid or browsers do it): lazuli-signals' `flatten` takes JS arrays
  and JS functions on the web (children made by Solid's own JSX); the web renderer skips a disabled element's own
  handler for Solid's delegated events (`!node.disabled`); Blitz's host delivers no mouse event to a disabled form
  control, as browsers don't; `lazuli::props::merge` takes a Rust accessor as a function source.
