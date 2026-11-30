# Kobalte's own tests, against Lazuli

Kobalte 2.0's tests (`packages/core/src/**/*.test.tsx`, vitest and @solidjs/testing-library in jsdom), run over
Lazuli's JS build (signals-js): `@solidjs/signals` is Lazuli's port, so solid-js, @solidjs/web and the testing
library run on Lazuli's reactive core; each of Kobalte's files the port has (`PORTED`) is the port's, its exports
`kobalte_<file>_<name>` (signals-js/src/kobalte.rs; their names per file in `vitest.config.mts`).

```
git clone https://github.com/kobaltedev/kobalte.git <checkout> && git -C <checkout> checkout e3b5697
harness/kobalte/setup.sh <checkout> <work folder>        # outside the repository; installs its pnpm workspace
PORTED=separator/index harness/kobalte/run.sh <work folder> src/separator/     # "N of M pass"
SOLID=1 harness/kobalte/run.sh <work folder> src/separator/                    # Solid's own signals and files
```

`check.mjs kobalte` runs the tests of each ported file (its list: `KOBALTE_TESTS`), setting the work folder up first
if it's empty; `check.mjs failing <work>/packages/core/results.json` lists a run's failing tests. On 2026-11-29:
`polymorphic.test` 2/2, `separator.test` 8/8, `button.test` 15/15 and `collapsible.test` 4/4 on the port, as on Solid. (`@kobalte/utils` and
`@kobalte/tests` are taken from their source, as Kobalte's own config takes utils: no workspace build first.)

Kobalte's files are its own: copied, never changed, never committed here.
