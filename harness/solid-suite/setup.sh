#!/bin/sh
# setup.sh <solid checkout> <work folder>: Solid's signals tests (and its universal renderer's) in a work folder
# outside this repository, with this folder's configs. Solid's files are copied unchanged; they are its, not ours.
#   git clone https://github.com/solidjs/solid.git <checkout> && git -C <checkout> checkout 5420b4a   (Solid 2.0.4)
set -e
[ -d "$1/packages/signals/tests" ] && [ -n "$2" ] || { echo "usage: setup.sh <solid checkout> <work folder>"; exit 2; }
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$2"
cp -R "$1/packages/signals/src" "$1/packages/signals/tests" "$2/"
rm -rf "$2/universal" && cp -R "$1/packages/universal/test" "$2/universal"
cp "$here/vitest.config.mjs" "$here/vitest.universal.config.mjs" "$here/tsconfig.json" "$here/package.json" "$2/"
echo "$(cd "$1/packages" && pwd)" > "$2/.solid-src"
cd "$2" && npm install --no-package-lock --legacy-peer-deps >/dev/null && npm install --no-save --no-package-lock --legacy-peer-deps jsdom >/dev/null
echo "ready: $2 (run.sh $2)"
