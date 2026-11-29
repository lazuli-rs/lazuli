#!/bin/sh
# setup.sh <kobalte checkout> <work folder>: Kobalte's tests in a work folder outside this repository, with this
# folder's config. Kobalte's files are copied unchanged; they are its, not ours.
#   git clone https://github.com/kobaltedev/kobalte.git <checkout> && git -C <checkout> checkout e3b5697
set -e
[ -d "$1/packages/core/src" ] && [ -n "$2" ] || { echo "usage: setup.sh <kobalte checkout> <work folder>"; exit 2; }
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$2"
(cd "$1" && tar --exclude=./.git --exclude=./node_modules -cf - .) | (cd "$2" && tar -xf -)
cp "$here/vitest.config.mts" "$2/packages/core/vitest.lazuli.config.mts"
# (--ignore-scripts: no install scripts run from the dependencies; Kobalte's workspace is pnpm's)
cd "$2" && pnpm install --ignore-scripts --frozen-lockfile >/dev/null
echo "ready: $2 (run.sh $2)"
