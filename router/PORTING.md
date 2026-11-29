# Porting Solid Router 2.0 to Rust: the plan

Status (2026-11-28): **phase 1 done.** `utils.ts`, `routing.ts`'s route tables, `lifecycle.ts` and
`routers/history.ts` are ported (`src/utils.rs`, `routing.rs`, `lifecycle.rs`, `routers/history.rs`, with `types.rs`),
and Solid Router's own tests for them pass on the port: `utils.spec` 90, `route.spec` 30, `lifecycle.spec` 3,
`integration` 7, `browser-history` 5 (`node harness/check.mjs router`, in CI). **Phase 2a done:** `routing.ts`'s
core (contexts, hooks, `createLocation`, `createRouterContext` and navigation, `createRouteContext`) and `pending.ts`;
`router.spec` passes 28 of 28 on it. **Phase 2b done** but the typed `paths` proxy (with `routes!`, 2d):
`routers/factory.tsx`, `components.tsx`, lazy subtrees; with the router itself on the port, `router.spec` 28/28,
`navigate-commit` 15/15, `navigate-relative` 9/9, `routes-disposal` 2/2, `param-reuse` 1/1, `is-routing` 1/1 (all gated in
`check.mjs router`), `lazy-routes` 5/8 (its other two pass alone: the file's `usePreloadRoute` test, 2c's, halts reactivity
for the rest). **Phase 2c in progress:** `claims.ts` (`src/claims.rs`), `data/events.ts`'s link clicks
(`src/data/events.rs`), `preload.ts` (`src/preload.rs`) and `routers/scrollRestoration.ts`, over a renderer seam in
`lazuli-universal` (`claims`: `withClaims`, `ElementHost`, `RootEvents`) that `lazuli-web` and `lazuli-ssr` install.
Gated: `client-navigation` 6/6, `pending-opt-in` 6/6, `claims.spec` 33/36 (its `paths` test is 2d's; the other two
are in the ledger), `factory.spec`'s three strategy tests, `scroll-restoration` 12/12; the strategies natively in
`tests/preload.rs`. Blitz and the webview install the seam too (`blitz/tests/router.rs`: a click on a plain `<a href>`
navigates and `aria-current` follows; the webview checked the same way hidden, `LAZULI_WEBVIEW_TEST`). Left from 2c:
form submits' delegation, with phase 3's actions.

**Phase 2d done:** `paths.ts`'s runtime (`src/paths.rs`: a node per path, `Router.paths`, the `HREF` brand that
`navigate`, `useLinkState` and `Router.match` route by), `useBeforeLeave` (2a's, missed then), route `search`
schemas in `useSearchParams(path)`; gated: `claims.spec` 34/36, `factory.spec` 25/27 (Solid's own production build
passes 25 too), `paths-base` 4/4, `base-trailing-slash` 4/4, `hash-history` 5/5. Then `routes!` (decided with the
user: Solid's config tree, with typed `paths`; `macros/src/routes.rs`, `src/app.rs`), and every app on the port:
`examples/router`, `ssr`, `data`, `install` and the site, their checks passing in Chrome and Blitz. The old router
(`legacy.rs`) is gone.

**Phase 3a done (2026-11-29):** `data/query.ts` (`src/data/query.rs`: `query`, its cache and the sweep of old entries,
`revalidate`, `cacheKeyOp`, `hashKey`, the keys of `X-Revalidate`, hydration through a seam), with its JS edge.
Gated: `cached-error` 3/3, `gated-query` 1/1, `query-preload-adoption-rerun` 1/1, `navigation-pending` 28/30,
`preload-throw` 1/2, `full-path-base` 14/18 (the ones left out redirect from a query's `Response`: 3c's). The unit
specs (`data/query.spec`, `query-stale-write`) mock the routing module, which can't reach the port's: their tests are
`tests/query.rs`. Lazuli's typed queries are lazuli-server's (`query(name, load)`, `Query::get(args) -> Loaded<T>`),
and `resource` is one now; `examples/data` passes in Chrome on it.

**Phase 3b, the port done (2026-11-29):** `data/action.ts` (`src/data/action.rs`: `formAction`, `.with`, `onSubmit`,
`onSettled`, the registry, `aria-busy`, `useSubmissions`, `useAction`), the router's `submissions` (cleared by every
client navigation), form submits delegated through the renderer's root events (`RootEvent::submitter`,
`form_data`), and `query.ts`'s `applyServerResponse` (an action's default revalidation). Gated:
`submissions-clear-on-navigation` 3/3, `optimistic-action-atomic-commit` 4/4, `optimistic-action-settle` 3/5,
`action-commit-release` 14/16 (left out: a mutation's `Response`, its redirect or body, 3c's); `data/action.spec`'s
core natively in `tests/action.rs`. Lazuli's typed actions are lazuli-server's (`action(name, mutate)`: a form's
fields read with serde as the input, `call`, `submissions`, `<form action={add}>`); `examples/data`'s home page
adds a todo with one (Chrome: the form busy until it is done, the list loading again). Forms submit in Blitz and the
webview too: Blitz submits a form itself through its navigation provider, whose POST the host delivers as the
document's `submit` (`blitz/tests/form.rs`: the form busy, the action's result shown); the webview's page stops every
submit inside the app and sends its fields (checked hidden, `LAZULI_WEBVIEW_TEST`). **3b done.**

**Phase 3c, responses on the client (2026-11-29):** a query's or a mutation's response (`ServerResponse`: a
`Response`, `respond()`'s envelope) is read as the TS reads it: its redirect navigates (the carrier, or a redirect
status's `Location`, resolved against the page), its `X-Revalidate` keys are swept, an envelope's value or a decoded
body is the data; the transport's side is a seam (`setResponses`, `setRedirectDecoder`), `@solidjs/web`'s on the
JS edge. Every test left out for it now passes: `query-redirect` 90/90, `redirect-retained` 6/6,
`navigation-pending` 30/30, `preload-throw` 2/2, `full-path-base` 18/18, `optimistic-action-settle` 5/5,
`action-commit-release` 16/16.

**Lazuli's server functions speak it** (decided with the user: a redirect is returned, revalidation called):
`return Err(redirect("/login"))` ends a server function, and its handler answers as Solid's transport does (200,
`X-Server-Function-Redirect: 302 /login`); `revalidate(["todos"])` inside one puts the keys in `X-Revalidate`
(anywhere else it revalidates the cache now). The client's transport reads both, and a typed query or action hands
the router a response (`ServerResponse`): a redirect navigates in the app, an action revalidates just the keys
named. A server rendering a page records a redirect (`app::redirect_of`) and answers with it. `examples/data`: the
add form's function revalidates `todos`; `/secret`'s data redirects home (Chrome: in the app; the server: 302).

**Forms without a script** (Solid's convention): `server_action::<api::add_todo>()` binds a form to the server
function itself (its `action` the function's path, its fields the function's arguments by name). With the app's
script the router submits it; without one the browser posts the fields to the function, which answers `303` back with
the outcome in a one-shot flash cookie; the next page's render seeds the router's submissions from it
(`app::set_request_flash`, Solid's `initSubmissions`), carries it to the client in the page's data (the hydration
starts with the same), and clears it. `examples/data`: its server test posts the form as a browser would; its browser
check posts it, loads `/`, and the page hydrates showing the submission. **Phase 3 done** but single flight and
data-only requests (decided with the user: later, ROADMAP) and `liveQuery`.

**Phase 4 begun:** links out of the app open in the system browser natively (`blitz/tests/links.rs`; the webview
checked hidden). Deep links and Android's back button: `[package.metadata.lazuli.deep-links]` (Dioxus's keys)
into Info.plist and AndroidManifest.xml; a host reports a URL the app was opened with, and the back button, through
`lazuli_universal::claims` (`app_opened`, `app_back`), and Lazuli's runtime (`app.rs`) navigates its in-app history
(`deep_link_path`: `myapp://todos/3` is `/todos/3`). Checked on macOS hidden (`LAZULI_OPENED_URL`: opened at the
link's page, back goes home, back at the root leaves); in the iOS simulator the scheme is registered (iOS asks "Open
in …?" for it, which a headless run can't answer); on the Android emulator end to end: a link while the app runs
opens its page, back goes back and at the root leaves the app, a link that starts the app opens at its page. (Android
needed every `thread_local!` to be port's, one key for all of them: its libc allows 128.)

Lazuli's router was its own (about 200 lines, in Solid Router 0.8's shape: `<Routes>`, `<Route>`, `<A>`). This plan
replaced it with a port of **`@solidjs/router` 2.0.1** (github.com/solidjs/solid-router at
`7347290`, 2026-11-19), the router made for Solid 2.0, kept close to its source the way `lazuli-signals` keeps to
`@solidjs/signals`. `signals/PORTING.md`'s conventions apply as they are: Solid's names and structure, `R<T>` for
what can throw, `limonite-port`'s types rather than std's, and what must differ per target behind an indirection.

Why port it rather than extend our own:

* Navigation in Solid Router 2.0 is a signal write: Solid 2's async holds the old page until the new one's data is
  ready, and the URL is committed when it settles. That rests on the reactive core Lazuli already matches test for
  test; a router of our own would have to rebuild it.
* It answers most of what's missing here: nested routes and pathless layouts, base paths, typed paths, history
  adapters (browser, hash, memory, any other), lazy route subtrees, and matching a URL without rendering.
* It's small enough (about 7,150 lines of TypeScript) and has about 410 tests to check the port against.

## The source

| Part | Files (lines) | What happens to it |
|---|---|---|
| Core | `routing.ts` (1252), `types.ts` (581), `utils.ts` (327), `paths.ts` (278), `routers/factory.tsx` (594), `routers/components.tsx` (215), `routers/history.ts` (233), `pending.ts` (82), `lifecycle.ts` (89), `preloadRoute.ts` (124), `index.tsx` (88) | Ported. The routing core touches the browser once (`window.location.href` for a link outside the base). |
| Browser glue | `claims.ts` (263, links and forms the compiler claims), `preload.ts` (215, preloading on hover, tap, viewport), `routers/scrollRestoration.ts` (180), `data/events.ts` (177, form and link delegation) | Ported, behind per-target seams (below). |
| Data | `data/query.ts` (610), `data/action.ts` (649), `data/liveQuery.ts` (442), `data/deprecated.ts`, `data/serverForms.ts` | Ported, onto Lazuli's server functions (an open question below). |
| Server | `server.ts` (225) | Adapted to `lazuli-server`. |
| Skipped | `fs.ts`, `fsServer.ts`, `fsFlags.d.ts` (file routes: a Vite plugin), `serverRouteComponent.ts`, `serverRouteShared.ts` (server components, flight data) | Not ported (about 490 lines). |

## What it needs

**From `solid-js`.** Lazuli's port has almost all of it: `createSignal`, `createMemo`, `createRenderEffect`,
`createRoot`, `createContext`, `getOwner`, `runWithOwner`, `untrack`, `onCleanup`, `onSettled`, `isPending`,
`latest`, `action`, `NotReadyError`, `$TRACK`, `getObserver`; `Show` and `lazy` in the facade, `createComponent` in
the universal renderer. Missing:

* `useContext`: Solid's thin wrapper over `getContext`; added to `lazuli-signals` as Solid has it.
* `DEV` and `OBSERVE`: the development tier, which the signals port leaves out too. Their branches are left out the
  same way.
* `isHydrating`, `isHydratable`: Lazuli's hydration answers them (the facade's `hydrate`); an indirection.

**From `@solidjs/web`.** Lazuli has its own equivalents; each becomes a mapping:

| Solid | Lazuli |
|---|---|
| `isServer` | the build (`cfg`, platforms) |
| `registerElementClaim`, `setLinkClaim`, `hasServerLinkState` (the compiler claims `<a href>` and `<form action>`) | `view!` claims them (`lazuli-macros`), on every renderer |
| `delegateEvents`, `dispatchAsInteraction` | the universal renderer's event delegation |
| `getRequestEvent`, `provideRequestEvent`, redirects and `respond`, flash cookies, the revalidate and redirect headers, server-function metadata and RPC, response envelopes | `lazuli-server`'s request context and server functions (phase 3) |
| `getHydrationWriter`, `takeHydrationValue` | Lazuli's page data (`resource`), serialized into the page |
| `dynamicComponent`, `JSX` types | `view!`, `Value` |

**From JavaScript, through `limonite-port`.** It has `Proxy`, `Reflect` (on `Object`), `WeakMap`, `Map`, `Set`,
`Promise`, timers, `queueMicrotask`, `Symbol`, JSON, and `fetch` with `Request`, `Response` and `Headers`. Missing,
and Limonite's to add (`port/` is Limonite's):

* `URL` (29 uses: resolving paths and links), `URLSearchParams` (8: search params, form encoding);
* `RegExp` (10: path patterns, `matchFilters`);
* `FormData` (9: actions).

Generators (`function*`, 9 uses in the data layer) map as `lazuli-signals` maps Solid's `action`: the body is a
step type resumed with `next`/`throw` (`signals/src/core/action.rs`, `ActionGenerator`).

**Browser-only APIs**, each behind a seam: `window.history` and `location` (`routers/history.ts`), `sessionStorage`
and scrolling (`scrollRestoration.ts`), `IntersectionObserver` and `document` (`preload.ts`), `document` and
`addEventListener` (`data/events.ts`, `claims.ts`). On the web they are those calls. Natively, history is a
platform adapter (below), scroll restoration is the renderer's, and a feature a renderer can't do says so where it's
used (preloading by viewport, until a renderer reports what's visible).

## What Lazuli adds

Each in a module of its own, through the router's own extension points, so the port stays Solid's:

1. **Typed paths in Rust.** Solid infers `paths` and typed params from the route tree with TypeScript's types; Rust
   needs a macro. `routes!` reads the tree once and gives Solid's route objects and a `paths` module (a constructor
   per route, its params typed from the pattern, `matchFilters` like `int` typing them as numbers). Strings still
   work. It does only that: Dioxus's route macro is 30–40% of their docs site's binary. A necessary difference, in
   this file's ledger.
2. **Platform history adapters.** Solid's adapter is four parts: `get`, `set`, `init` (listen for outside changes),
   `utils`. Natively: a memory history, plus on Android the back button (`go(-1)`, leaving the app at the root), and
   on iOS and Android deep links (`init`'s `notify`), with the schemes from the app's Cargo.toml, as permissions are.
3. **Server and static builds.** A 404 status from the match (no route, or the app's not-found route); Solid has
   none, Lazuli's router has `status()` today. Parameters to prerender (Leptos's `StaticRoute::prerender_params`) in
   a route's `info`, for `lazuli build --static`, and the page data saved beside each page (ROADMAP).
4. **Routes per platform.** `routes!` entries with `platform="..."` are in the builds that platform expression
   names, as routes are today.

## Tests

* **Solid Router's own tests against Lazuli's JS build,** as `harness/solid-suite` does for the signals: a crate
  (as `signals-js` is) that `limonite build` turns into one module, and a vitest config that aliases `../src/*` to
  it. Known failures listed as there.
* The `.ts` tests (12 files: matching, paths, utils, history) need no rendering: phase 1's gate.
* The `.tsx` tests (32 files) are JSX that Solid's compiler turns into `@solidjs/web` calls. They run with Solid's
  own `solid-js` and `@solidjs/web` over Lazuli's build of `@solidjs/signals`, in production builds:
  `harness/solid-router` (checked 2026-11-28: of the 740 tests that pass on Solid's own stack there, 437 pass on
  Lazuli's, and 693 once a Limonite bug that gives every unnamed context the same id is fixed; reported to Limonite).
  So today they check Lazuli's core under Solid's router; when the router is ported, its build replaces `src/`.
* The type tests (`types.spec.ts`, `paths-types`, `route-info-types`, `exact-optional-types`,
  `server-routes-types`) check TypeScript's types; Rust compile tests for `routes!` (trybuild) stand for them.
* Natively: Rust tests for the adapters; `examples/router` in Blitz and the webview.

## Phases

1. **Matching and navigation, no rendering:** `utils`, `paths`, `routing` (matching, location, navigate),
   `types`, the browser and memory history adapters. Gate: the `.ts` tests. First, ask Limonite for `URL`,
   `URLSearchParams`, `RegExp`.
2. **Rendering:** `routers/factory`, `routers/components`, `pending`, `lifecycle`, `preloadRoute`, then `claims`
   (`view!` claiming `<a>` and `<form>`), `data/events`, scroll restoration, `preload`. Gate: the `.tsx` tests where
   they run; `examples/router` in Chrome, Blitz and the webview; the site moved over (`in_limonite()` goes).
3. **Data:** `query`, `action`, `liveQuery`, `server.ts`, on Lazuli's server functions. Gate: the data tests;
   `examples/data`, `examples/ssr`, `examples/install`.
4. **Lazuli's additions:** `routes!` and typed paths, the platform adapters (Android's back button, deep links),
   404 and prerendered parameters in the static export.

Then the old router goes, and the apps that use it move over: `examples/router`, `ssr`, `data`, `install`, and the
site.

### Phase 2, in steps (decided 2026-11-28)

* **2a, `routing.ts`'s core:** the contexts and hooks (`useRouter`, `useRoute`, `useNavigate`, `useLocation`,
  `useParams`, `useSearchParams`, `useMatch`, `useRouteMatches`, `useHref`, `useResolvedPath`, `useLinkState`),
  `createLocation`, `createRouterContext` and navigation, `createRouteContext`, `pending.ts` (`useIsRouting`),
  `useBeforeLeave`. The flash cookie and submissions are the data layer's (phase 3).
* **2b, `routers/factory.tsx` and `components.tsx`:** `createRouter`, rendering the route tree, the history a platform
  starts with. Gate: Solid Router's router, factory and navigation tests where they run.
* **2c, links and forms:** `claims.ts` (`view!` claims `<a href>` and `<form action>`), `data/events.ts`, `preload.ts`,
  scroll restoration.
* **2d, the apps:** `routes!` (pulled forward from phase 4, so apps move once: the route tree and typed `paths`), then
  `examples/router`, `ssr`, `data`, `install` and the site; `legacy.rs` goes.

Decided with the user (2026-11-28), for 2c: **claims are a renderer hook.** The universal renderer calls the registered
claim handlers whenever an `<a>` gets an `href` or a `<form>` an `action` (at creation and on later writes), so `view!`,
dynamic children and every renderer are covered; clicks and submits are delegated at each renderer's root (a DOM
listener on the web, Blitz's bubbling host events, the webview's event bridge).

Decided with the user (2026-11-28): **links are plain `<a href>`**, claimed by `view!` as Solid 2.0's compiler claims
them (`aria-current`, `data-active`); `<A>` goes. **`routes!` comes with phase 2**, not phase 4.

### Phase 3, in steps (decided with the user, 2026-11-29)

**Port Solid Router's `query` and `action`, and build Lazuli's `resource` on `query`**, rather than map Solid's onto
`resource`: navigation waits on data only through `query`, the preload strategies warm it, and its tests check the
port.

* **3a, `query`:** the cache, revalidation, hydration from the page; lazuli-server's typed queries, `resource` on them.
* **3b, `action`:** submissions and forms (`<form action>` submits through the renderers' root events, 2c's leftover).
* **3c, the server's side** in lazuli-server: a query's or action's response (redirects, `X-Revalidate`, cookies,
  `respond()`), the flash cookie, single flight, data-only requests. Then `liveQuery`, which needs a streaming
  transport.

## Necessary differences (the ledger)

As `signals/PORTING.md`'s: what differs from the TypeScript, and why.

* **Unions are enums**, converted at the JS edge: `MatchFilter` (a string, a list, a `RegExp`, a function),
  `RoutePath`, `RouteChildren`, `SearchValue`, `SetSearchValue` (a value already as `String(v)`), `NavigateTo`
  (a path or a number of steps), `HistoryValue` (`string | LocationChange`).
* **Records are `port::Map`s** (`Params`, `SearchParams`, `MatchFilters`), in insertion order, as objects iterate.
* **`throw` is `R<T>`**: a matcher (an app's filter function can throw), `createRoutes`, `createBranches`, the leave
  listeners, the history adapters.
* **`isServer`** is `utils::isServer()`, false until a server says otherwise (`set_server`): only a shortcut depends
  on it (`comparablePath` skipping `URL` for a plain path).
* **The browser** (`browserHistory`, `hashHistory`, `hashParser`'s in-page anchors) is small inline JS on the web;
  natively each says there is no browser and points at `memoryHistory`. Scrolling to a `#hash` natively is the
  renderer's, through `set_scroller`: until one installs it, a native app has no page to scroll.
* **`createBranches` writes `def.path = ""`** to a definition with no path: the port reads `None` as `""`, and the JS
  edge writes it back to the JS object.
* **Not ported:** `setFunctionName` (it names a JS function for devtools; Rust has no runtime name to set).
* **Until phase 2:** lazy subtrees are refused where they are met (`children: () => import(..)`);
  `BeforeLeaveListener::location` is a `Value` (the `Location` type comes with `createLocation`); the JS edge's
  `utils.beforeLeave` is a plain slot.
* **The JS edge lives in `signals-js`** (feature `router`, the default), not a crate of its own: one module with
  `@solidjs/signals`' exports, so the tests and the router share one reactive core. (A second crate re-exporting
  signals-js made rustc crash: `module_children` of its `web` module.)
* **Typed props, not getter objects:** natively `port::Object` has no getters, so a route component gets
  `RouteSectionProps` (and a preload `RoutePreloadArgs`) as Rust structs, and `Location` is a struct of reactive reads.
  A component or preload that is a value from elsewhere (`RouteComponent::Value`: on the web, a JS function) gets the
  TS's JS objects, which the JS edge builds (`set_js_conversions`); without the edge it is refused.
* **A server render's redirect** is written through `set_server_redirect` (lazuli-server's); a navigation while
  rendering with none installed says so. **A path outside the base** natively says a native app has no browser.
* **Left for phase 3:** the flash cookie and `submissions` (the data layer's), and the submissions clear on every
  location write.
* **Claims are the renderer's** (decided with the user): Solid's compiler emits a claim call for each `<a href>` and
  `<form action>`; Lazuli's universal renderer makes it (`withClaims` wraps `createElement` and `setProperty`), so
  `view!`, dynamic children and every renderer are covered with no compiler change. An element is a `Value` the
  renderer's `ElementHost` answers questions about (tag, attributes, connected, svg, base URI). Link clicks are root
  events (`RootEvents`: a `document` listener on the web); a renderer with none says so where the router sets up.
* **`setupLinkClaims` takes a `RouterContext`**, a Rust struct: `claims.spec`'s two hydration-id tests hand it a partial
  router built in JS, which the port can't take. Whether the port's setup takes no hydration id is still to be
  checked another way (a Rust test, with SSR hydration in 2d).
* **The JS edge forwards `@solidjs/web`'s claims** (`registerElementClaim` there) to the port's registry, so Solid
  Router's tests, which render with `@solidjs/web`, reach the port's claim handlers; `pendingLinks` crosses as a
  marker the edge maps to the port's plugin.
* **Link preload strategies ask the renderer** what the TS asks the page: `RootEvents` listens for `focusin`,
  `touchstart`, `mousemove`, `pointerdown` and answers `viewport_observer` (the `IntersectionObserver`), `loaded`,
  `on_load`, `when_idle`, `save_data`. A renderer that can't tell when an element is in view says so where
  `viewportPreload` runs (the web without `IntersectionObserver` preloads nothing, as the TS). `viewportPreload` asks
  for its observer when it sets up rather than at the first anchor, which is what lets that refusal come at once. A
  strategy crosses the JS edge as a marked function; one written in JS is refused (the port's context is Rust).
  `data/events.spec` mocks `document`, `URL` and the `preloadRoute` module around a router built in JS, which the port
  can't take; `tests/preload.rs` checks the strategies natively over a fake renderer instead.
* **Native documents have no address:** Blitz's and the webview's elements resolve links against
  `http://localhost/`, so the router manages the app's own paths and another origin is an external link. Blitz gains
  document listeners (after bubbling) and `preventDefault`. The webview's document listeners hear an event after the
  page's is over (its elements' listeners wait for the app, since 2026-11-29: lazuli-webview's lib.rs), so (decided
  with the user) its page stops every link click inside the app and the router decides here. A link out
  of the app (another origin, `mailto:`, `tel:`, `sms:`: `lazuli_universal::claims::outside_link`) opens with the
  system, in Blitz and the webview alike (the `webbrowser` crate; a test replaces the opener, `set_link_opener`); one
  of the app's own paths that nothing takes, or a `download`, says it can't open. Neither has a
  viewport observer or idle callback yet: `viewportPreload` says so there.
* **The non-`Proxy` wrappers** (`utils.paramsWrapper`, `utils.queryWrapper`, for JS engines without `Proxy`) are
  ported, but the JS edge doesn't pass a JS history's yet (they take the branches as JS objects): `factory.spec`'s
  test of them is left out of the gate.
* **A route keeps its `search` schema** (`RouteDescription::search`): the TS reads it off `route.key`, the definition.
  On the JS edge a JS Standard Schema validates synchronously, as `validateSearch` requires.
* **Scroll restoration is the browser's:** on the web it is the TS's (inline JS for `history.scrollRestoration`,
  `sessionStorage`, `scrollY`, the page events, under the same storage keys); natively it says a native build has no
  browser. On by default only where the history is the browser's default one (natively the default is the in-app
  `memoryHistory`). `isHydrating()` is the facade's (`lazuli::view`), solid-js's analogue.
* **The query cache's hydration is a seam** (`setHydration`): the TS imports `takeHydrationValue`,
  `getHydrationWriter` and `isHydrating` from `@solidjs/web` and `solid-js`. In an app it is lazuli's page data (JSON
  text by key, which lazuli-server's typed queries install: the cache adopts what the page carried); on the JS edge
  it is Solid's own, which the harness hands over (`lazuli.setup.mts`).
* **A server's request cache** is made per request (`setRequestCache`, which `app::set_request_url` calls): the TS
  keeps it on the request event (`getRequestEvent().router.cache`).
* **A query's function is the port's** (`QueryFn`: JS's arguments as `Value`s): server functions are lazuli-server's,
  so the TS's `GET` declaration of a server function handed to `query` isn't made (`query.spec`'s three tests of it).
  A typed query's arguments are its key's JSON, and its value crosses the cache as JSON text.
* **A response a query or a mutation returns** is a `ServerResponse` (status, headers, an envelope's value, whether
  it has a body, and the response itself, returned whole when nothing decodes it): a Rust app's is that value; on the
  JS edge the transport's seam recognizes `@solidjs/web`'s `Response` and envelope and decodes with its codec. A
  redirect resolves against `window.location.href` on the web (the TS's), natively the renderer's base. A server
  read's forwarded headers (cookies once per entry and document) are the seam's `forward`, lazuli-server's; a
  server's data-only request (`dataOnly`) is still to come.
* **`"then" in v`** throws on a primitive in the TS; a value that isn't a thenable settles as a value here.
* **`hashKey`'s replacer** is applied as JSON is written: a plain object inside an array or a plain object has its
  keys sorted, as the TS's; one inside a value that isn't plain (a class instance's field) is written as
  `JSON.stringify` writes it.
* **Not ported:** the observe tier's flight stamps (`OBSERVE`, `query-flight-stamp.spec`), and the dev tier's names
  (`query:${key}` is the version signal's name all the same).
* **The query unit specs** (`data/query.spec`, `query-stale-write`, `query-flight-consumption`) replace the routing
  module with mocks (`vi.mock("../../src/routing.js")`), which can't reach the port's module: `tests/query.rs` ports
  `query.spec`'s and `query-stale-write`'s tests natively; `query-flight-consumption` (freshness windows, by moving
  the system clock) is still to port.
* **An action's mutation is the port's** (`Mutation`, as a query's function): the JS edge wraps a JS function, and a
  form's fields reach it as `FormDataValue` or `SearchParamsValue` (the browser's `FormData` or `URLSearchParams`
  on the edge). The body is lazuli-signals' `action` over an `ActionGenerator` (the TS's `async function*`).
* **An unnamed client action** is named by a hash of its source in the TS (`fn.toString()`); a Rust function has no
  source text, so a Rust action is named (`ActionOptions`), and the JS edge hashes the JS function's source as the TS.
* **`deprecated.ts`'s `action`** (`formAction`'s old name) isn't exported by the JS edge: its module is
  `@solidjs/signals` too, whose `action` is the core primitive.
* **A throwing `onSettled` hook** is rethrown on its own microtask, as the TS (`utils::rethrowLater`: on the web a JS
  throw there; natively the port's uncaught, a panic).
* **Forms need the renderer to read their fields** (`RootEvent::form_data`): the DOM's `new FormData(form,
  submitter)` on the web; in Blitz the fields Blitz read for its own submission (its navigation provider's POST), the
  form the one the event's target is in; in the webview the page's `FormData`, sent with the submit (decided as for
  links: the page stops every submit inside the app, and the host decides). A file field fails fast in both.
* **A form posted to a server function with no action in the graph** (`createServerFormAction`, `submitServerForm`,
  the TS's lazy server-forms fallback) is 3c's; so is a mutation's response (`readResponse`'s `Response` and
  envelope: here a value is the data). `data/action.spec`'s tests of them are left out of `tests/action.rs`.
* **`busyForms` and `ownedBusy`** are `port::Map`/`port::Set` keyed by `Value` (a URL's text, else the element), as
  the TS's `Map` and `WeakSet` are keyed: on the web by the JS object.
* **A submission's identity** is an id (`Submission::id`): `clear` removes that record (the TS compares objects).
* **A form's server function** is a type named as the function (its `#[post]` generates one, for a non-GET function
  whose arguments are all its body's, implementing `FormFunction`: its path, its input struct, a call), which
  `server_action::<f>()` takes: Rust has no function value carrying its URL, as a Solid server function reference
  does.
* **Lazuli apps' `actionBase` is `/`** (`app::instance`): their server functions are at the app's own paths
  (`/api/..`), not under Solid's `/_server`; a POST form whose URL is a registered action is the router's.
* **The flash cookie isn't encrypted** (Solid encrypts its own with WebCrypto): it is the user's own submission in
  their own browser, `HttpOnly`, `SameSite=Lax`, a minute long. An outcome too large for a cookie drops its input
  (`truncated`), as Solid's does.
* **A server's flash reaches the client in the page's data** (`lazuli-router:flash`): Solid's client seeds its
  submissions empty, and Lazuli's hydration refuses a page that doesn't match, so the client starts with what the
  server rendered.
* Expected later: `routes!` in place of TypeScript's inference (phase 2d); generators as step types (phase 3).
