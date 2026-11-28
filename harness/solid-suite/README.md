# Solid's own tests, against Lazuli

Solid 2.0.4's signals tests (`packages/signals/tests`, about 7,200) and its universal renderer's, run with vitest
against Lazuli's JS build of `lazuli-signals` instead of Solid's source. The configs alias Solid's `src/` imports
to the build (`LAZULI=<module>`).

```
git clone https://github.com/solidjs/solid.git <checkout> && git -C <checkout> checkout 5420b4a
harness/solid-suite/setup.sh <checkout> <work folder>     # outside the repository
harness/solid-suite/run.sh <work folder>                  # builds signals-js, prints "N of M pass"
UNIVERSAL=1 harness/solid-suite/run.sh <work folder>      # the universal renderer's tests
```

Without `LAZULI`, `npx vitest run` in the work folder runs the tests against Solid's own source (the baseline).

On 2026-11-27, 6666 of 7218 pass, and 55 of 63 of the universal renderer's. The failures are known: docs/DESIGN.md and the port's notes explain them.
Solid's test files are its own: they are copied, never changed, and never committed here.
