#!/usr/bin/env bash
# Builds the iPhone trial and starts it in a simulator of its own, without opening a window.
# On a Mac with Xcode and the Rust target aarch64-apple-ios-sim. Prints where the picture is.
set -euo pipefail

here=$(cd "$(dirname "$0")/.." && pwd)
target=${CARGO_TARGET_DIR:-$here/target}
out=${OUT:-$target/ios-trial}
id=com.otezz.mandor-native.trial
cd "$here"

# Without an identity of its own the app gets no keychain, and forgets its connections.
cargo rustc -p mandor-ios --locked --target aarch64-apple-ios-sim -- \
    -C "link-arg=-Wl,-sectcreate,__TEXT,__entitlements,$here/ios/simulator.entitlements"
rev=$(sed -n 's/^rune = .*rev = "\([0-9a-f]\{7\}\).*/\1/p' Cargo.toml)
rune=$(ls -d ~/.cargo/git/checkouts/rune-*/"$rev" | head -1)
"$rune/scripts/ios-app" --manifest-path "$here/Cargo.toml" -p mandor-ios --name Mandor \
    --bundle-id $id --target sim --debug \
    --binary "$target/aarch64-apple-ios-sim/debug/mandor-ios" --out "$out"

device=$(xcrun simctl list devices | grep "mandor-trial (" | grep -oE "[0-9A-F-]{36}" | head -1 || true)
[ -n "$device" ] || device=$(xcrun simctl create mandor-trial "iPhone 18 Pro")
xcrun simctl boot "$device" 2>/dev/null || true
xcrun simctl bootstatus "$device" > /dev/null
xcrun simctl install "$device" "$out/Mandor.app"
xcrun simctl launch --terminate-running-process "$device" $id
sleep 5
xcrun simctl io "$device" screenshot "$out/screen.png"
