# Working on Lazuli

Lazuli is a Rust UI framework based on Solid 2.0: one app for the browser (compiled to JavaScript by Limonite), the
desktop and mobile (Blitz, or the platform's webview). Read `README.md` first, then `docs/DESIGN.md`; `ROADMAP.md` has
what's planned. Limonite is a separate repository (often checked out beside this one as `../limonite`). Lazuli uses
its releases: the crates depend on `limonite-port` from crates.io, and the CLI and the checks use the installed
`limonite` command (`cargo install limonite-cli`; its first use installs the pinned nightly and the prebuilt backend).
To try Lazuli against an unreleased Limonite: `LIMONITE=../limonite/bin/limonite.mjs`, and port by a `[patch.crates-io]`
in an uncommitted `.cargo/config.toml`, never in the manifests.

## Checks

Run what a change could affect before calling it done, and say what you ran. `node harness/check.mjs` runs the
crates', the examples' and the site's checks in one go (`crates`, `examples`, `site` or `suite` for one part; CI runs it
on Linux, `.github/workflows/check.yml`):

* `cargo test` in the crates you changed (`signals/`, `universal/`, `facade/`, `router/`, `server/`, `blitz/`...). Lazuli
  builds on stable Rust; only Limonite uses its pinned nightly, which it picks itself;
* every example's browser check: `node web-check.mjs` in `examples/<name>` (most need `limonite build` first;
  `install`, `data`, `styled` and `daisy` build themselves),
  and its native tests (`cargo test`; `styled` and `daisy` read the stylesheet `lazuli css --platform macos` writes);
* the CLI: `cargo build` and `cargo test` in `cli/`. `lazuli run --platform macos|ios|android` with
  `LAZULI_WEBVIEW_TEST` checks an app natively without a screen (cli/README.md);
* Solid's own suite, for changes to the reactive core: `harness/solid-suite/README.md`, or
  `SOLID_WORK=<folder outside the repository> node harness/check.mjs suite` (6,666 of 7,218 on 2026-11-27): only the
  tests in `harness/solid-suite/known-failures-*.txt` may fail. A test that starts passing comes out of that list; one
  is never added to it to make a check pass;
* the router's port (`router/PORTING.md`): `ROUTER_WORK=<folder outside the repository> node harness/check.mjs router`
  runs Solid Router's own tests for the files ported so far, which must all pass;
* the UI library's port (`ui/PORTING.md`): `KOBALTE_WORK=<folder outside the repository> node harness/check.mjs kobalte`
  runs Kobalte's own tests for the files ported so far, which must all pass;
* the site: `lazuli build --static` in `site/`, then open its pages.

## Rules

* **Stay close to Solid.** The port keeps Solid's names and structure (`signals/PORTING.md`), built on
  `limonite-port`'s types rather than std's, so it compiles to lean JS on the web and plain Rust natively. Code that
  must differ per target goes behind an indirection, not duplicated across the codebase.
* **No unstable features:** no `specialization` or `min_specialization`, here or in `port/`.
* **`port/` and the compiler are Limonite's.** When Lazuli needs a change there, make it in `../limonite` as its own
  change (with Limonite's checks), or ask for it; don't patch around it here. Lazuli gets it with Limonite's next
  release (limonite-port's version here, `LIMONITE_SERIES` in cli/src/main.rs).
* Fail fast: a platform feature that can't work says so clearly where it's used, rather than doing something else.
* Programs with a window (Blitz, the webview) run only after a successful build, under a watchdog
  (`perl -e 'alarm 60; exec @ARGV' ...`), headless where possible: Blitz renders offscreen to PNG in tests, the
  webview runs `LAZULI_WEBVIEW_TEST` in a hidden window, simulators boot headless. Never capture the screen.
* Temporary files go outside the repository.

## Commits and publishing

* Commit at checkpoints, with a message that says what changed and why. End each with
  `Co-Authored-By: Claude <noreply@anthropic.com>` (or the model's attribution line).
* **Ask before anything leaves the machine:** pushing, deploying the site, opening or closing pull requests, creating
  issues or labels, changing repository settings, publishing crates. `main` is protected against force pushes and
  deletion.
* The site (lazuli-rs.github.io, both projects' pages) is `site/`: `lazuli build --static --release` there, then its
  `target/lazuli/static/` is copied into the `lazuli-rs.github.io` repository, committed and pushed.
