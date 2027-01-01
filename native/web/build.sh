#!/usr/bin/env bash
# Builds the page for a browser: native/web/build.sh [release|dev]
# Needs the wasm32-unknown-unknown target and the wasm-bindgen of Cargo.lock's version.
# The last line it prints is the folder to serve, see serve.ts.
set -euo pipefail

native=$(cd "$(dirname "$0")/.." && pwd)
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$native/target}
out=$CARGO_TARGET_DIR/web
cd "$native"
# The page shows it next to its version.
export MANDOR_BUILD_NUMBER=${MANDOR_BUILD_NUMBER:-$(git rev-list --count HEAD)}
# Link-time optimisation, which keeps the page small, can't be combined with it.
export CARGO_PROFILE_RELEASE_INCREMENTAL=false
rev=$(sed -n 's/^rune = .*rev = "\([0-9a-f]\{7\}\).*/\1/p' Cargo.toml)
rune=$(ls -d ~/.cargo/git/checkouts/rune-*/"$rev" | head -1)
flags=()
[ "${1:-release}" = release ] || flags+=(--dev)
"$rune/scripts/web-build.sh" mandor-web --out "$out" ${flags[@]+"${flags[@]}"}
# The page is at `/` and its files at `/app/`. Dark from the first moment. The token doesn't stay in
# the address, except where a page put on the home screen starts from it, without this one's cookies.
HEAD_HTML=$native/web/head.html perl -0pi -e '
    BEGIN { local $/; open my $f, "<", $ENV{HEAD_HTML} or die $!; $head = <$f>; }
    s|<meta charset="utf-8">|$&\n<base href="/app/">|;
    s|(<meta name="viewport" content=")[^"]*|$1width=device-width, initial-scale=1, maximum-scale=1, viewport-fit=cover|;
    s|^.*<title>.*\n|$head|m;
    s|<style>|<style>html{background:#080808;color:#a0a0a0}|;
    s|^<script type="module">|$&\nif (!("standalone" in navigator)) history.replaceState(null, "", location.pathname + location.hash);|m;
' "$out/index.html"
grep -q 'rel="manifest"' "$out/index.html"
echo "$out"
