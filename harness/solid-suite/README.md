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

`SOLID_WORK=<work folder> node harness/check.mjs suite` sets the work folder up (Solid cloned beside it) and runs both,
as CI does. Only the tests in `known-failures-signals.txt` and `known-failures-universal.txt` may fail; any other
failure fails the check, by name. A test in `timing.txt` has a time limit that the full suite's load can push it over:
when it fails, it runs once more on its own. The check also names known failures that now pass, to take out of the
list. `node harness/check.mjs failing <report>` lists a report's failing tests (`<file> > <test>`), as the lists have
them.
Solid's test files are its own: they are copied, never changed, and never committed here.
