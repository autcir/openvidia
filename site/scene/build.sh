#!/usr/bin/env bash
# Bundles the switchboard into one classic script. The bundle is committed, so the site needs no 3D package:
# THREE_MODULES points at any node_modules folder that holds three 0.188 (MIT).
set -euo pipefail
cd "$(dirname "$0")"
MODULES="${THREE_MODULES:?a node_modules folder with three 0.188}"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
cp -r src "$work/src"
ln -s "$(realpath "$MODULES")" "$work/node_modules"
(cd "$work" && bun build src/main.js --outfile switchboard.js --minify --format=iife --target=browser --define createImageBitmap=undefined)
{ echo '/*! three.js, Copyright 2010-2026 three.js authors, MIT license: https://github.com/mrdoob/three.js/blob/dev/LICENSE */'; cat "$work/switchboard.js"; } > ../public/scene/switchboard.js
