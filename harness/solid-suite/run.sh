#!/bin/sh
# run.sh <work folder> [vitest arguments]: Solid's signals tests against Lazuli's JS build of lazuli-signals (built
# here first: signals-js, with Limonite: `LIMONITE`, or ../limonite beside this repository). Prints how many pass. With UNIVERSAL=1, the universal renderer's tests.
set -e
here=$(cd "$(dirname "$0")" && pwd); root=$(cd "$here/../.." && pwd); limonite=${LIMONITE:-$root/../limonite/bin/limonite.mjs}; work=$(cd "$1" && pwd); shift
(cd "$root/signals-js" && node "$limonite" build >/dev/null 2>&1) || { echo "run.sh: the limonite build of signals-js failed"; exit 1; }
cfg=vitest.config.mjs; [ -n "$UNIVERSAL" ] && cfg=vitest.universal.config.mjs
cd "$work" && SOLID_SRC=$(cat .solid-src) LAZULI="$root/signals-js/target/js/lazuli_signals_js.js" npx vitest run -c $cfg "$@" --reporter=json --outputFile=results.json >/dev/null 2>&1 || true
node -e 'const r=require(process.argv[1]); console.log(r.numPassedTests+" of "+r.numTotalTests+" pass")' "$work/results.json"
