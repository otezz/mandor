#!/usr/bin/env bash
# Builds the iPhone trial, signs it and installs it on an iPhone paired with this Mac:
#   TEAM=<Apple team id> DEVICE=<the iPhone's UDID> native/ios/phone.sh
# Xcode must know the Apple account. With a free account the app stops opening after 7 days;
# run this again then, which keeps its data.
set -euo pipefail

here=$(cd "$(dirname "$0")/.." && pwd)
target=${CARGO_TARGET_DIR:-$here/target}
out=$target/ios-phone
id=com.otezz.mandor-native.trial
cd "$here"

# One version for the Rust and the C code alike, else they don't link.
export IPHONEOS_DEPLOYMENT_TARGET=15.0
cargo build -p mandor-ios --locked --release --target aarch64-apple-ios

xcodebuild build -quiet -project ios/profile/Profile.xcodeproj -scheme Profile \
    -destination "id=$DEVICE" -derivedDataPath "$out/profile" \
    -allowProvisioningUpdates DEVELOPMENT_TEAM="$TEAM" IPHONEOS_DEPLOYMENT_TARGET=17.0
signed=$out/profile/Build/Products/Debug-iphoneos/Profile.app
codesign -d --entitlements - --xml "$signed" > "$out/entitlements.plist" 2> /dev/null
identity=$(codesign -dvv "$signed" 2>&1 | sed -n 's/^Authority=\(Apple Development.*\)/\1/p')

rev=$(sed -n 's/^rune = .*rev = "\([0-9a-f]\{7\}\).*/\1/p' Cargo.toml)
rune=$(ls -d ~/.cargo/git/checkouts/rune-*/"$rev" | head -1)
"$rune/scripts/ios-app" --manifest-path "$here/Cargo.toml" -p mandor-ios --name Mandor \
    --display-name "Mandor Trial" --bundle-id $id --target device --release --no-sign \
    --binary "$target/aarch64-apple-ios/release/mandor-ios" --out "$out"
app=$out/Mandor.app
plutil -insert NSLocalNetworkUsageDescription \
    -string "To reach Mandor on a computer in the same network." "$app/Info.plist"
cp "$signed/embedded.mobileprovision" "$app/"
codesign --force --sign "$identity" --entitlements "$out/entitlements.plist" "$app"
codesign --verify --strict "$app"

xcrun devicectl device install app --device "$DEVICE" "$app"
