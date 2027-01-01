#!/usr/bin/env bash
# Builds what every package holds, `mandor` and `mandor-native`, into <build>/bin:
#   package/build.sh [rust target]...      several are joined into one (macOS only)
# <build> is MANDOR_BUILD, or target/ here. Needs what native/web/build.sh does, except with
# MANDOR_PAGE=ready: then native/web/dist holds the page already.
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
build=${MANDOR_BUILD:-$repo/target}
mkdir -p "$build/bin"
cd "$repo"
# The programs show it next to their version, and the packages are numbered by it.
export MANDOR_BUILD_NUMBER=${MANDOR_BUILD_NUMBER:-$(git rev-list --count HEAD)}

page() {
    [ "${MANDOR_PAGE:-}" != ready ] || return 0
    local out
    out=$(CARGO_TARGET_DIR=$build/web native/web/build.sh release | tail -1)
    bun native/web/pack.ts "$out"
}

for target in "${@:-}"; do
    to=()
    [ -z "$target" ] || to=(--target "$target")
    CARGO_TARGET_DIR=$build/window \
        cargo build --release --locked --manifest-path native/Cargo.toml -p mandor-native ${to[@]+"${to[@]}"} &
    window=$!
    page
    MANDOR_PAGE=ready
    CARGO_TARGET_DIR=$build/backend \
        cargo build --release --locked --manifest-path backend/Cargo.toml ${to[@]+"${to[@]}"}
    wait $window
done

join() { # <folder in build> <program>
    local files=()
    for target in "${@:3}"; do files+=("$build/$1/$target/release/$2"); done
    lipo -create "${files[@]}" -output "$build/bin/$2"
}
if [ $# -gt 1 ]; then
    join backend mandor "$@"
    join window mandor-native "$@"
else
    install -m755 "$build/backend/${1:-}/release/mandor" \
        "$build/window/${1:-}/release/mandor-native" "$build/bin/"
fi
