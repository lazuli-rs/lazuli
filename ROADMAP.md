# Roadmap

What's planned for Lazuli and not built yet, roughly by priority within each section. `docs/DESIGN.md` has the decisions
behind the framework; Limonite's own roadmap is in the limonite repository.

## Infrastructure

* **CI on macOS.** `check.yml` runs on Linux (the crates, every example in headless Chrome and in Blitz, the site,
  Solid's suite); a macOS job would add the native webview runs (`LAZULI_WEBVIEW_TEST`) and the iOS simulator.
* **Deploying the site on its own.** A workflow that rebuilds `site/` (`lazuli build --static --release`) and
  publishes it to lazuli-rs.github.io when this repository's or limonite's `main` changes, so the crate survey's pages
  follow each weekly survey. Today it's built and pushed by hand.

## Routing and static sites

* **Single flight** (Solid Router's): an action's response carries the next page's data (the server runs the
  destination's preloads after the mutation), one round trip instead of two. With it, **data-only requests**
  (`dataOnly`: the server answers just the named queries' data). Both are speed: actions are correct without them.
* **`liveQuery`**: queries kept current by the server, which needs a streaming transport for server functions.

* **Nested routes.** A parent route carrying a section's layout (navigation, footer, theme), its children rendered
  inside it. The site's `/limonite` section does this today by checking the location.
* **Base paths.** Apps served under a path, as a GitHub project site is (`<user>.github.io/<repo>/`): a `base` setting
  that the page's asset links, the router (it has Solid's `base`), the static export and the service worker all respect
  (Dioxus calls it `base_path`). Sites at a domain's root, like lazuli-rs.github.io, don't need it.
* **Page data as files in static builds.** A page's `resource` data is in its pre-rendered HTML, but navigating in the
  app asks a server function for the next page's data, and a static host has none. `lazuli build --static` would save
  each page's data beside it (the server already serves it alone, for the service worker), and the client would fetch
  that file instead.

## Installed and offline apps

Already built: installing (a service worker, the whole app precached), gated parts (`installed!`, `native_only!`),
platforms, runtime capabilities, page data. Next:

* **Offline:** a `network()` signal (online or not), portable local storage (IndexedDB on the web, a local store
  natively), and optional caching of server functions' results.
* **Feature tiers:** each feature in the first module, lazy, offline-only (never fetched until the app is installed,
  then precached), or native-only, with the app's own fallback component (enable offline, or get the app).
* Two separate axes, never one "offline" switch: **installed** (what gates check) and **network** (online or offline).
  The app decides the policy; Lazuli gives the signals and pieces.

## Platforms and plugins

* **Permissions, the rest:** `[package.metadata.lazuli.permissions]` is written into AndroidManifest.xml and the iOS
  Info.plist (cli/README.md). Not yet: Dioxus's `[background]` modes, entitlements, a macOS bundle's Info.plist
  (`lazuli run --platform macos` runs the binary unbundled), and asking for a permission at runtime natively (plugins).
* **Deep links:** URL schemes and app-link hosts (Dioxus's `[deep_links]`) into the manifests, and an opened link into
  the router (`router/PORTING.md`, phase 4).
* **Plugins** for capabilities (Bluetooth, geolocation...): plain crates, a seam crate per capability with an
  implementation per platform, an optional Lazuli adapter (signals, `supports()` answers, permission keys collected by
  the CLI), and the platform's own API always reachable directly. A plugin must never force a pattern on an app.

## Mobile and native

* **Real devices** (iOS: signing with a team's identity and provisioning profile, `devicectl`; Android: the same adb
  steps, untested) and **store signing** (release builds are signed with debug keys today).
* **Blitz on Android:** taps don't reach the app (no window event arrives: winit's or android-activity's input path).
  **Blitz in the iOS simulator:** its GPU renderer needs what the simulator's Metal lacks; a device or a CPU renderer.
* **Android:** at targetSdk 35 and later, pages are drawn edge to edge and must handle the insets; apps calling a dev
  server over plain HTTP need a network security config or `adb reverse`.
* Per-app **icons and Info.plist settings** (permissions' descriptions, URL schemes).

## The CLI

* **Assets** through Dioxus's `manganis` (the 0.8 line, as a dependency): natively `manganis`, on the web
  `new URL("./asset", import.meta.url)`, which browsers and bundlers resolve. **Hot patching** through `subsecond`.
* Tailwind plugins other than daisyUI.

## Components

* **Kobalte, then a component library in the shadcn style** (begun: `ui/PORTING.md`). Kobalte 2.0, the headless
  layer (focus, keyboard, ARIA, dismissal, positioning), ported close to its source, its tests gating it; then a styled
  layer on it, shadcn-solid's Kobalte components the model; then charts, drawn as SVG so every renderer has them.
  They'd be the first crates on the site's Ecosystem page.
* **UI SDK** (vercel-labs/ui, which solid-ui now builds on) once Blitz can carry whole apps: its behaviors read the
  page synchronously inside handlers, which Blitz (the tree in-process) can answer and a webview can't.

## The reactive core

* **`lazuli-signals-native`:** the optimized crate, made of named patches on the mirror (`lazuli-signals`, which tracks
  Solid), from benchmarks: Solid's `tests/core/*.bench.ts`, Lazuli native, Solid on V8, and Leptos's reactive graph as a
  Rust baseline. A recurring optimization becomes a `limonite-port` type and its patch goes away.
* **Agents for it,** each a Claude Code session with its own brief (in `docs/agents/`, like Limonite's
  COMPILER-SIZE.md): a **parity** agent comparing the Rust with Solid's TypeScript and the generated JS with Solid's,
  function by function, keeping a ledger of necessary differences in `signals/PORTING.md`; and a **native** agent
  writing and retiring the patches above.
* Solid's own suite: 6,666 of 7,218 pass (2026-11-27); the failures are known (DESIGN.md, `signals/PORTING.md`,
  `harness/solid-suite/known-failures-*.txt`).

## The site

* Documentation beyond Get started: the guide in `examples/README.md` and the CLI's README, as pages.
