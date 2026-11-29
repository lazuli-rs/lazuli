#!/bin/sh
# run.sh <work folder> [vitest arguments]: Kobalte's tests over Lazuli's JS build (signals-js, built here first with
# Limonite: `LIMONITE`, else the installed `limonite`). Prints how many pass. With SOLID=1, over Solid's own signals
# and Kobalte's own files (the baseline). PORTED=separator/index,..: those of Kobalte's files are the port's (run only
# the tests that check them: `run.sh <work> src/separator`).
set -e
here=$(cd "$(dirname "$0")" && pwd); root=$(cd "$here/../.." && pwd); work=$(cd "$1" && pwd); shift
limonite=${LIMONITE:-$(limonite home)/bin/limonite.mjs}
cp "$here/vitest.config.mts" "$work/packages/core/vitest.lazuli.config.mts"
lz=
if [ -z "$SOLID" ]; then
  (cd "$root/signals-js" && node "$limonite" build >/dev/null 2>&1) || { echo "run.sh: the limonite build of signals-js failed"; exit 1; }
  lz="$root/signals-js/target/js/lazuli_signals_js.js"
fi
cd "$work/packages/core" && NODE_ENV=production LAZULI=$lz PORTED=${PORTED:-} npx vitest run -c vitest.lazuli.config.mts "$@" --reporter=json --outputFile=results.json >/dev/null 2>&1 || true
node -e 'const r=require(process.argv[1]); console.log(r.numPassedTests+" of "+r.numTotalTests+" pass")' "$work/packages/core/results.json"
