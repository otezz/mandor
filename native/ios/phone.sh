#!/usr/bin/env bash
# Builds the iPhone trial, signs it and installs it on an iPhone paired with this Mac:
#   TEAM=<Apple team id> DEVICE=<the iPhone's UDID> native/ios/phone.sh
# Xcode must know the Apple account. With a free account the app stops opening after 7 days;
# every run signs it afresh for another 7 and keeps its data. With --again it signs and installs
# the version of the last run, without building; renew.sh does that every fifth night.
set -euo pipefail

here=$(cd "$(dirname "$0")/.." && pwd)
target=${CARGO_TARGET_DIR:-$here/target}
out=$target/ios-phone
app=$out/Mandor.app
id=com.otezz.mandor-native.trial
kept=~/Library/"Application Support"/mandor-iphone-trial
again=${1:-}
cd "$here"

if [ "$again" != --again ]; then
    # One version for the Rust and the C code alike, else they don't link.
    export IPHONEOS_DEPLOYMENT_TARGET=15.0
    cargo build -p mandor-ios --locked --release --target aarch64-apple-ios
fi

# Xcode uses a saved profile for as long as it is valid, so a new one needs the old out of the way.
profiles=~/Library/Developer/Xcode/UserData/"Provisioning Profiles"
old=$(mktemp -d)
put_back() {
    find "$old" -name '*.mobileprovision' -exec mv -n {} "$profiles/" \;
    echo "The signing was not renewed; any old profile is back in place." >&2
}
trap put_back EXIT
field() {
    security cms -D -i "$1" 2> /dev/null | plutil -extract "$2" raw -
}
for profile in "$profiles"/*.mobileprovision; do
    [ -f "$profile" ] || continue
    if [ "$(field "$profile" Entitlements.application-identifier)" = "$TEAM.$id" ]; then
        mv "$profile" "$old/"
    fi
done
rm -rf "$out/profile"
xcodebuild build -quiet -project ios/profile/Profile.xcodeproj -scheme Profile \
    -destination "id=$DEVICE" -derivedDataPath "$out/profile" \
    -allowProvisioningUpdates DEVELOPMENT_TEAM="$TEAM" IPHONEOS_DEPLOYMENT_TARGET=17.0
signed=$out/profile/Build/Products/Debug-iphoneos/Profile.app
expires=$(field "$signed/embedded.mobileprovision" ExpirationDate)
trap - EXIT
rm -rf "$old"
codesign -d --entitlements - --xml "$signed" > "$out/entitlements.plist" 2> /dev/null
identity=$(codesign -dvv "$signed" 2>&1 | sed -n 's/^Authority=\(Apple Development.*\)/\1/p')

if [ "$again" = --again ]; then
    rm -rf "$app"
    cp -R "$kept/Mandor.app" "$app"
else
    rev=$(sed -n 's/^rune = .*rev = "\([0-9a-f]\{7\}\).*/\1/p' Cargo.toml)
    rune=$(ls -d ~/.cargo/git/checkouts/rune-*/"$rev" | head -1)
    "$rune/scripts/ios-app" --manifest-path "$here/Cargo.toml" -p mandor-ios --name Mandor \
        --display-name "Mandor Trial" --bundle-id $id --target device --release --no-sign \
        --binary "$target/aarch64-apple-ios/release/mandor-ios" --out "$out"
    plutil -insert NSLocalNetworkUsageDescription \
        -string "To reach Mandor on a computer in the same network." "$app/Info.plist"
fi
cp "$signed/embedded.mobileprovision" "$app/"
codesign --force --sign "$identity" --entitlements "$out/entitlements.plist" "$app"
codesign --verify --strict "$app"

xcrun devicectl device install app --device "$DEVICE" "$app"
mkdir -p "$kept"
rm -rf "$kept/Mandor.new"
cp -R "$app" "$kept/Mandor.new"
rm -rf "$kept/Mandor.app"
mv "$kept/Mandor.new" "$kept/Mandor.app"
touch "$kept/installed"
echo "It opens until $expires."
