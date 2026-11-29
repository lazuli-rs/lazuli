#!/bin/sh
# setup.sh <solid-router checkout> <work folder>: Solid Router's tests in a work folder outside this repository, with
# this folder's config. Solid Router's files are copied unchanged; they are its, not ours.
#   git clone https://github.com/solidjs/solid-router.git <checkout> && git -C <checkout> checkout 7347290   (2.0.1)
set -e
[ -d "$1/test" ] && [ -f "$1/package.json" ] && [ -n "$2" ] || { echo "usage: setup.sh <solid-router checkout> <work folder>"; exit 2; }
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$2"
(cd "$1" && tar --exclude=./.git --exclude=./node_modules -cf - .) | (cd "$2" && tar -xf -)
cp "$here/vitest.config.mts" "$2/vitest.lazuli.config.mts"
cp "$here/lazuli.setup.mts" "$2/lazuli.setup.mts"
# (--ignore-scripts: no install scripts run from the dependencies)
cd "$2" && npm install --no-package-lock --legacy-peer-deps --ignore-scripts >/dev/null
echo "ready: $2 (run.sh $2)"
