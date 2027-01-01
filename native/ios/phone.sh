#!/usr/bin/env bash
# Builds the iPhone app, signs it and installs it on an iPhone paired with this Mac:
#   TEAM=<Apple team id> DEVICE=<the iPhone's UDID> native/ios/phone.sh
# Xcode must know the Apple account. With a free account the app stops opening after 7 days;
# every run signs it afresh for another 7 and keeps its data. With --again it signs and installs
# the version of the last run, without building; renew.sh does that every fifth night.
set -euo pipefail

here=$(cd "$(dirname "$0")/.." && pwd)
target=${CARGO_TARGET_DIR:-$here/target}
out=$target/ios-phone
app=$out/Mandor.app
id=com.otezz.mandor
kept=~/Library/"Application Support"/mandor-iphone-trial
again=${1:-}
cd "$here"

if [ "$again" != --again ]; then
    # One version for the Rust and the C code alike, else they don't link.
    export IPHONEOS_DEPLOYMENT_TARGET=15.0
    MANDOR_BUILD_NUMBER=$(git rev-list --count HEAD) \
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
    case $(field "$profile" Entitlements.application-identifier) in
    "$TEAM.$id" | "$TEAM.$id.share") mv "$profile" "$old/" ;;
    esac
done
rm -rf "$out/profile"
xcodebuild build -quiet -project ios/profile/Profile.xcodeproj -scheme Profile \
    -destination "id=$DEVICE" -derivedDataPath "$out/profile" \
    -allowProvisioningUpdates DEVELOPMENT_TEAM="$TEAM" IPHONEOS_DEPLOYMENT_TARGET=17.0
made=$out/profile/Build/Products/Debug-iphoneos
expires=$(field "$made/Profile.app/embedded.mobileprovision" ExpirationDate)
trap - EXIT
rm -rf "$old"
identity=$(codesign -dvv "$made/Profile.app" 2>&1 | sed -n 's/^Authority=\(Apple Development.*\)/\1/p')

if [ "$again" = --again ]; then
    rm -rf "$app"
    cp -R "$kept/Mandor.app" "$app"
else
    ios/bundle.sh "$target/aarch64-apple-ios/release/mandor-ios" "$out" --target device --release
fi
# Signs $2 as Xcode signed $1.
sign() {
    codesign -d --entitlements - --xml "$1" > "$out/entitlements.plist" 2> /dev/null
    cp "$1/embedded.mobileprovision" "$2/"
    codesign --force --sign "$identity" --entitlements "$out/entitlements.plist" "$2"
}
# What is inside comes first, as the app's own signature covers it.
sign "$made/Share.appex" "$app/PlugIns/Share.appex"
sign "$made/Profile.app" "$app"
codesign --verify --strict --deep "$app"

xcrun devicectl device install app --device "$DEVICE" "$app"
mkdir -p "$kept"
rm -rf "$kept/Mandor.new"
cp -R "$app" "$kept/Mandor.new"
rm -rf "$kept/Mandor.app"
mv "$kept/Mandor.new" "$kept/Mandor.app"
touch "$kept/installed"
echo "It opens until $expires."
