# lazuli-cli

`lazuli`, the command that builds and serves a Lazuli app.

```
lazuli build [--release] [--static]   # the client, its #[wasm] functions, the server; --static: a static site
lazuli serve [--release] [--port N] [--open] [--watch]   # build, then run it on 127.0.0.1:N (8080)
lazuli run --platform macos|ios|android [--renderer webview|blitz] [--release]   # natively
lazuli css --platform P [--release]   # only the stylesheet a native build compiles in (native tests read it)
```

Install from this repository: `cargo install --path cli`. It builds the browser's side with the installed `limonite`
command (`cargo install limonite-cli`, of the series `LIMONITE_SERIES` in src/main.rs says; its first use installs the
pinned nightly and the prebuilt backend). `LIMONITE=<path>` uses a Limonite checkout's `bin/limonite.mjs` instead. Run
it in the app's folder.

## What it builds

An app is a package laid out as the examples are:

| | built with | output |
|---|---|---|
| the client: the package's binary (`src/main.rs` calling `lazuli::mount`), default features | limonite | `target/lazuli/public/<bin>.js`, `rt.js` |
| `#[wasm]` functions, when the package depends on `limonite-wasm` | limonite (a second, wasm32 build) | `target/lazuli/public/<crate>.wasm`, `limonite-wasm.js` |
| the service worker and its manifest (installing, below) | lazuli-cli | `target/lazuli/public/sw.js`, `lazuli.json` |
| the server, when a binary needs the feature `server` | `cargo +stable`, only that feature, its own target folder | `target/lazuli/server-build/<profile>/<bin>` |

The builds run at the same time, one bar each. A bar's progress is the units cargo has finished out of all the
build has (cargo's unit graph, `--unit-graph`, which needs nightly: limonite's pinned one). Warnings and errors print
above the bars. When the output is not a terminal (a pipe, CI) it prints plain lines instead, and `NO_COLOR` turns
the colours off.

An app with a server but whose client leaves out lazuli's `hydrate` feature gets a warning: its client would render
over the server's pages instead of adopting them.

## Platforms

The client and the server are both built for the `web` platform (`--cfg lazuli_set --cfg lazuli_platform="web"`, for
limonite through `LIMONITE_RUSTFLAGS`): lazuli's `platform="..."` and `#[platform(..)]` read it, and a server renders what the
browser shows.

## Native: `lazuli run`

`lazuli run --platform P` builds the app's client binary for P with cargo (`--cfg lazuli_platform="P"`) and starts it:

* `macos`: on this Mac, in the foreground;
* `ios`: in the iOS simulator (`src/platforms/ios.rs`: an `.app` bundle, signed ad hoc; `LAZULI_IOS_SIMULATOR` picks
  the device), with Simulator.app showing it;
* `android`: in the Android emulator (`src/platforms/android.rs`: the binary as `libmain.so` in an APK, built with the
  NDK and Gradle; `ANDROID_SERIAL` or `LAZULI_ANDROID_AVD` picks the device).

What the app prints follows in the terminal until it exits. The page is drawn by the platform's webview (wry:
WKWebView, Android's WebView), or by Blitz with `--renderer blitz` (`--cfg lazuli_renderer="blitz"`). Blitz does not
run in the iOS simulator (its GPU renderer needs what the simulator's Metal lacks), and on Android it draws (with GL
in the emulator) but does not get taps yet. Each platform and renderer has its own target folder under
`target/lazuli/`. Real devices and store signing are not done.

`LAZULI_WEBVIEW_TEST=<script>` checks an app without a screen: the webview runs the script once the app has rendered,
the script calls `__lazuliTestDone(text)`, and `lazuli-test: <text>` is printed. The window stays hidden; the iOS
simulator and the Android emulator start headless.

## Permissions

What the app may ask the user for goes in its Cargo.toml, with the keys and fields of Dioxus's `[permissions]`:

```toml
[package.metadata.lazuli.permissions]
camera = { description = "Scan a receipt" }
location = { precision = "coarse", description = "Find the stores near you" }   # precision: fine (default), coarse
photos = { access = "read", description = "Attach a photo" }    # access: read, write, read-write (default)
```

Keys: `location`, `camera`, `microphone`, `notifications`, `photos`, `bluetooth`, `background-location`, `contacts`,
`calendar`, `biometrics`, `nfc`, `motion`, `health`, `speech`, `media-library`, `siri`, `homekit`, `local-network`,
`nearby-wifi`. `photos`, `contacts`, `calendar` and `health` take `access`; `location` takes `precision`.

* `lazuli run --platform android` writes them into AndroidManifest.xml as `<uses-permission>` (`location` fine is
  `ACCESS_FINE_LOCATION` and `ACCESS_COARSE_LOCATION`, `bluetooth` is `BLUETOOTH_CONNECT` and `BLUETOOTH_SCAN`, ...),
  each once. A permission that newer Android versions split up comes with the one older versions use, capped with
  `maxSdkVersion` (the APK runs from Android 9): `READ_EXTERNAL_STORAGE` up to 32 for `photos` and `media-library`,
  `WRITE_EXTERNAL_STORAGE` up to 28 for writing photos, `BLUETOOTH`, `BLUETOOTH_ADMIN` and `ACCESS_FINE_LOCATION` up to
  30 for `bluetooth`.
* `--platform ios` writes the descriptions into Info.plist as usage descriptions (`NSCameraUsageDescription`, ...): what
  the user reads when iOS asks. `notifications` has none (iOS asks at runtime).
* `--platform macos` runs the binary unbundled, with no Info.plist: macOS asks on behalf of the terminal, and lazuli
  says so.
* An unknown key or field, or an empty description, is an error (Dioxus ignores the first two).

The names are the ones `lazuli::platform::Capability` uses (`supports(Capability::Bluetooth)`), so a permission and the
capability it's for read the same. `src/permissions.rs` has the whole mapping. `examples/install` asks for Bluetooth.

## Deep links

The links that open the app go in its Cargo.toml, with the keys of Dioxus's `[deep_links]`:

```toml
[package.metadata.lazuli.deep-links]
schemes = ["myapp"]            # myapp://todos/3 opens /todos/3
hosts = ["example.com"]        # https://example.com/.. (Android's app links)
paths = ["/todos/*"]           # which of the hosts' paths (a prefix with `*`); all of them otherwise
```

* `lazuli run --platform ios` writes the schemes into Info.plist (`CFBundleURLTypes`). Universal links (`hosts`) need
  the app signed with a team's provisioning profile, which it doesn't do yet: it says so.
* `lazuli run --platform android` writes an intent filter for the schemes, and a verified one (`autoVerify`) for the
  hosts and paths; Android verifies the hosts against the site's `/.well-known/assetlinks.json`.
* On macOS the binary runs unbundled, so its schemes aren't registered yet (`lazuli run` says so).

The app's router navigates to the path a link names: an app link's path, a scheme's host and path together
(`lazuli_router::app::deep_link_path`), whether the link starts the app or arrives while it runs. With the webview
renderer only, for now: Blitz's window reports no opened URLs. `LAZULI_OPENED_URL=myapp://todos/3` starts the app as
that link would, on any platform (a check's). The Android back button goes back in the app's history, and leaves the
app at its root.

## Styles: Tailwind CSS

An app asks for Tailwind in its Cargo.toml (or its workspace's, `[workspace.metadata.lazuli.css]`, for all its apps):

```toml
[package.metadata.lazuli.css]
tailwind = "4.3.5"                  # exact
entry = "app.css"                   # its CSS: `@import "tailwindcss";` and its own; without it, Tailwind's alone
# entry = { default = "app.css", ios = "ios.css" }   # a platform's own entry, which imports the shared one
plugins = { daisyui = "5.8.3" }     # Tailwind plugins lazuli fetches, exact versions: listed, included
```

* Tailwind is its standalone executable: no Node. `lazuli` downloads it once per machine into its cache
  (`~/Library/Caches/lazuli`, `~/.cache/lazuli`, `%LOCALAPPDATA%\lazuli`; `LAZULI_CACHE` overrides), checks it
  against the release's `sha256sums.txt`, and records its checksum in `lazuli.lock` beside `Cargo.lock`. Commit the
  lock: a download that differs from it is refused.
* Plugins: daisyUI, for now (another plugin is a file the CSS names, `@plugin "./my-plugin.mjs"`). Its release files
  (`daisyui.mjs`, `daisyui-theme.mjs`) are downloaded once into the cache, checked against the checksums GitHub lists
  for them, recorded in `lazuli.lock`, and laid out as a package Tailwind finds by name (`NODE_PATH`). So the app's
  CSS writes `@plugin "daisyui" { themes: .. }` and `@plugin "daisyui/theme" { name: ..; }` as daisyUI's docs do;
  when it doesn't name the plugin, lazuli adds `@plugin "daisyui";` (listed means wanted). A daisyUI theme of the
  app's own sets every variable, as daisyUI's do: what it leaves out comes from whichever theme applies further up.
* Where the classes are: every crate of the app's workspace (its `src`), and every crate it uses that says so, as a
  component library does: `[package.metadata.lazuli.css] sources = ["src"]`. Nothing to write in the app's CSS, and
  nothing generated in its folders: what Tailwind reads is in `target/lazuli/css/<platform>/input.css`. Tailwind makes
  only the classes it finds, so a crate's unused classes cost nothing; a class must appear whole (`"bg-red-500"`, not
  `format!("bg-{c}-500")`).
* Platforms: each platform name a build is for is a variant: `ios:pb-10`, `mobile:hidden`, `native:block`,
  `desktop:`, `web:`, and the app's own names (`[package.metadata.lazuli.platforms]`). The other platforms' variants
  are not defined in that build, so Tailwind makes nothing of them.
* Where it goes: the browser's build writes `<client>.css` beside `<client>.js`, which the generated page links (an
  app's own `index.html`, or a server's page, links `/<client>.css` itself). A native build compiles it in (lazuli's
  build.rs reads `LAZULI_CSS`): the webview has it in the page's head, Blitz as the document's stylesheet. A release
  build minifies it.
* `lazuli css --platform P` writes only that stylesheet, `target/lazuli/css/P/app.css`, on any machine: native tests
  that style Blitz with it (`examples/styled`, `examples/daisy`) read it from there.
* Blitz drops a whole selector list when one selector in it has `:has(..)`, which daisyUI's themes use (for its
  CSS-only theme controller). lazuli-blitz takes those selectors out of their lists before Blitz reads the sheet, so
  the rules hold for the rest (`[data-theme=..]`); browsers and webviews get the sheet as it is.

`examples/styled` uses Tailwind; `examples/daisy`, daisyUI with a theme of its own.

## Debug builds: source maps

A debug build has a source map beside each module (`<module>.js.map`, through `LIMONITE_SOURCE_MAP=1`). The backend marks
where each Rust line starts in the generated code, and limonite turns the marks into a map, embedding the text of every
source file it finds (the app's, its crates' from paths). A release build has none; its modules are minified.

## Release builds

`--release` builds the server with cargo's release profile, and minifies the client: its script and the modules it
imports from its folder (`rt.js`, `limonite-wasm.js`) become one module, minified by [oxc](https://oxc.rs) (`src/minify.rs`).
One module, so the minifier leaves out the runtime's helpers the app doesn't use, as a bundler would. Chunks (code
splitting, `<app>.<function>.js`) stay files of their own, minified each; what they used of the runtime they import
from the app's module, which exports it. A top-level
name two of them declare is renamed in the dependency, at its declaration and every reference. What limonite never writes
(aliased imports, `export { .. }` lists) is refused rather than guessed. The counter is 37.3 KB brotli this way (against
45.5 KB minifying file by file, and 37.8 KB with esbuild bundling). oxc is pinned at 0.152, the newest that builds on
rustc 1.96; later releases need 1.97 or 1.98.

## Installing in the browser

Every build also writes `sw.js`, a service worker, and `lazuli.json`, the files the browser loads with their
sizes and a version made from their contents. Nothing registers the service worker until the app asks for it
(`lazuli::install::enable_install`). Then it caches every file and the app's page without content, and answers
navigations with that page from then on. The client renders the route; server functions go to the network as
before. A new deploy installs beside the running version and waits for the app to switch (`apply_update`).

For a navigation, the worker also asks the server for that URL's data only (`x-lazuli-data: <version>`), and puts
it in the page it has, so the client renders at once with it (lazuli's `render_data_async` gives the server that
text, the same a rendered page carries). A server that answers with plain text and the page's status takes part; one
that answers with HTML, no network, or no answer in 4 seconds gets the page without data, and the client loads it.
A server whose build is newer says so (`x-lazuli-version`), and the worker installs it, to switch to next.

A server answers a request with the header `x-lazuli-shell: 1` with its page, empty: no rendered content, the same
head and scripts. A server whose answer has rendered content makes installing fail, saying why, rather than have
the client adopt the wrong page. A static app's page is its `index.html`.

## A static site: `lazuli build --static`

For hosts that serve files as they are (GitHub Pages, a bucket, a CDN without rewrites): the app in
`target/lazuli/static/`, ready to upload as it is (`src/statics.rs`).

* **With a server** (server rendering), lazuli starts it and fetches the app's pages: `/`, every same-site page it
  links to, and so on, plus the ones the app lists for pages nothing links to:
  `[package.metadata.lazuli.static] routes = ["/press"]`. Each becomes `<path>/index.html`, so a typed URL gets its
  page with its content and a 200, and the client hydrates it. A link that answers otherwise is reported.
* **`404.html`** is the app's page with nothing rendered in it. A URL that wasn't rendered ahead starts the app,
  which renders it (a todo nothing links to, or the app's not-found view), with the host's 404 status.
* **Without a server**, `index.html` is also `404.html`: every URL starts the app. Search engines skip URLs that answer
  404, so a site that should be found renders on a server.
* `.nojekyll`, so GitHub Pages serves every file.

A static host doesn't answer server functions: what a page loads with `resource` is in the page, but what the client
asks for later has nowhere to go. A site at the host's root is assumed (`<org>.github.io`, a domain of its own);
under a path (`<user>.github.io/<repo>/`) is not done yet.

## What it serves

* **With a server:** runs it as `<server> --port N --assets target/lazuli/public`. The server renders pages and
  serves the client's files from that folder. It prints `listening on http://..` when ready, and exits when its
  standard input closes (`lazuli` keeps it open while it runs).
* **Without one:** serves `target/lazuli/public` itself. The page is the app's own `index.html` when the package has
  one, or a generated one that loads the script into `#app`. A path with no file extension gets the page, so the
  app's router can handle it (deep links).

## The look

The stone's colours: lapis lazuli blue (`#26619C`) for the bars and the name, and the gold of its pyrite flecks
(`#D9B44A`) for the spinner. Green and red appear only for done and failed. Terminals without 24-bit colour
(`COLORTERM`) get the nearest of the 256 colours. Drawn with [ratatui](https://ratatui.rs) in an inline viewport,
as Dioxus's `dx` does.

## Not yet

Assets (manganis), plugins other than daisyUI, real devices and store signing.
