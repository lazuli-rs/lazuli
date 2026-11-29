# Porting Kobalte 2.0 to Rust: the plan

Status (2026-11-29): **begun.** `polymorphic/`, `separator/` and `button/` are ported (`ui/kobalte`, crate
`lazuli-kobalte`), with `primitives/create-tag-name`; Kobalte's own tests for them pass on the port's JS build:
`polymorphic.test` 2/2, `separator.test` 8/8, `button.test` 15/15 (`node harness/check.mjs kobalte`). Natively they
wait on getters (below).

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

1. Separator and Button (done on the web): the polymorphic `as`, the element's tag and attributes read back
   (`lazuli::view::tag_name`, `get_attribute`).
2. Collapsible: `@solid-primitives/presence` (staying mounted through a closing animation).
3. Tabs: selection and roving focus (`list/`, `selection/`).
4. Dialog: the focus scope, the dismissable layer, scroll lock, portals.
5. Popover: the popper, on floating-ui (async `computePosition`; its DOM platform behind a seam natively).

Then the rest by what apps need. Kobalte's other dependencies: 15 `@solid-primitives` packages (Solid code, ported
beside it as they're reached), `@internationalized/number`.

## Ledger: where the port differs, and why

* **Native getters (waiting on port).** `props!`'s `"key" => expr` is a getter property, as Solid's compiled props
  are. Natively port 0.1.5's objects have data properties only (`define_property` says so), so a component with a
  reactive prop can't render natively yet; asked of Limonite (accessor properties on native `port::Object`). Until
  then `ui/kobalte`'s native tests fail at the first getter, saying so, and the crate is not in `check.mjs crates`.
* **`Dynamic`'s unported parts:** server components' bindings and a component that is a promise fail clearly
  (lazuli-universal's `dynamicCore`). A spread's `children` go into any element, a void one too, as in Solid.
