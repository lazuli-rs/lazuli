#!/bin/sh
# run.sh <work folder> [vitest arguments]: Solid Router's tests over Lazuli's JS build of lazuli-signals (built here
# first: signals-js, with Limonite: `LIMONITE`, else the installed `limonite`). Prints how many pass. With SOLID=1,
# over Solid's own signals (the baseline). PORTED=utils,..: those router files are Lazuli's port too (its tests then
# import them from the build: run only the tests that check them, `run.sh <work> test/utils.spec.ts`).
set -e
here=$(cd "$(dirname "$0")" && pwd); root=$(cd "$here/../.." && pwd); work=$(cd "$1" && pwd); shift
limonite=${LIMONITE:-$(limonite home)/bin/limonite.mjs}
# (the config is this repository's: a work folder set up earlier gets the current one)
cp "$here/vitest.config.mts" "$work/vitest.lazuli.config.mts"; cp "$here/lazuli.setup.mts" "$work/lazuli.setup.mts"
lz=
if [ -z "$SOLID" ]; then
  (cd "$root/signals-js" && node "$limonite" build >/dev/null 2>&1) || { echo "run.sh: the limonite build of signals-js failed"; exit 1; }
  lz="$root/signals-js/target/js/lazuli_signals_js.js"
fi
cd "$work" && NODE_ENV=production LAZULI=$lz PORTED=${PORTED:-} npx vitest run -c vitest.lazuli.config.mts "$@" --reporter=json --outputFile=results.json >/dev/null 2>&1 || true
node -e 'const r=require(process.argv[1]); console.log(r.numPassedTests+" of "+r.numTotalTests+" pass")' "$work/results.json"
