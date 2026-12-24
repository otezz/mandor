#!/usr/bin/env bash
# Builds the page for a browser: native/web/build.sh [release|dev]
# Needs the wasm32-unknown-unknown target and the wasm-bindgen of Cargo.lock's version.
# The last line it prints is the folder to serve, see serve.ts.
set -euo pipefail

native=$(cd "$(dirname "$0")/.." && pwd)
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$native/target}
out=$CARGO_TARGET_DIR/web
cd "$native"
rev=$(sed -n 's/^rune = .*rev = "\([0-9a-f]\{7\}\).*/\1/p' Cargo.toml)
rune=$(ls -d ~/.cargo/git/checkouts/rune-*/"$rev" | head -1)
flags=()
[ "${1:-release}" = release ] || flags+=(--dev)
"$rune/scripts/web-build.sh" mandor-web --out "$out" "${flags[@]}"
# Dark from the first moment, and the token doesn't stay in the address.
sed -i \
    -e 's|<title>.*|<title>Mandor</title>\n<link rel="icon" href="/favicon.png">|' \
    -e 's|<style>|<style>html{background:#080808;color:#a0a0a0}|' \
    -e 's|^<script type="module">|&\nhistory.replaceState(null, "", location.pathname + location.hash);|' "$out/index.html"
echo "$out"
