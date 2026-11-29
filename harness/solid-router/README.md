# Solid Router's own tests, against Lazuli

Solid Router 2.0.1's tests (`test/`, about 760, most of them JSX), run with vitest over Lazuli's JS build of
`lazuli-signals` instead of Solid's `@solidjs/signals`. `solid-js`, `@solidjs/web` and the router itself are Solid's,
in their production builds (Lazuli's port has no dev or observe tier, which their development builds assume). Today
this checks Lazuli's reactive core under Solid's stack; when the router is ported (`router/PORTING.md`), its build
takes the place of the router's `src/`.

```
git clone https://github.com/solidjs/solid-router.git <checkout> && git -C <checkout> checkout 7347290
harness/solid-router/setup.sh <checkout> <work folder>     # outside the repository
harness/solid-router/run.sh <work folder>                  # builds signals-js, prints "N of M pass"
SOLID=1 harness/solid-router/run.sh <work folder>          # over Solid's own signals (the baseline)
```

`node harness/check.mjs failing <work folder>/results.json` lists the failing tests.

On 2026-11-28 Solid's own signals pass 740 of 758 in production builds (the other 18 expect development builds), and
Lazuli's 741 with Limonite 0.1.1 (437 with 0.1.0, which gave every context made without a name the same id). What
still fails: `observe-navigation` (12, the observe tier Lazuli doesn't port), `factory.spec` (2), `fs.spec`,
`data/query` and `data/live-query` (1 each).

`check.mjs router` runs the files whose router code is ported, with `PORTED` naming them; `lazuli.setup.mts` hands
the port's JS edge `@solidjs/web`, so the claims it registers there reach the port.

Solid Router's files are its own: they are copied, never changed, and never committed here.
