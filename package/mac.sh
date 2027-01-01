#!/usr/bin/env bash
# Builds Mandor.app: package/mac.sh [app|dmg] [rust target]...
# Without a target it is for this Mac; two targets make one app for both kinds of Mac.
# Signed as APPLE_SIGNING_IDENTITY, or ad hoc. Ends with the name of the app or the image.
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
export MANDOR_BUILD=${MANDOR_BUILD:-$repo/target}
kind=${1:-app}
[ $# -eq 0 ] || shift
case $kind in app | dmg) ;; *) echo "package/mac.sh doesn't know \"$kind\"" >&2; exit 2 ;; esac
export MACOSX_DEPLOYMENT_TARGET=13.0
number=$(git -C "$repo" rev-list --count HEAD)
MANDOR_BUILD_NUMBER=$number "$repo/package/build.sh" "$@"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$repo/backend/Cargo.toml" | head -1)
image=$MANDOR_BUILD/image
app=$image/Mandor.app
rm -rf "$image"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
install -m755 "$MANDOR_BUILD/bin/mandor" "$MANDOR_BUILD/bin/mandor-native" "$app/Contents/MacOS/"
install -m644 "$repo/package/icons/icon.icns" "$app/Contents/Resources/icon.icns"
sed -e "s/@version@/$version/" -e "s/@build@/$number/" \
    -e "s/@system@/$MACOSX_DEPLOYMENT_TARGET/" \
    "$repo/package/mac/Info.plist" > "$app/Contents/Info.plist"
plutil -lint -s "$app/Contents/Info.plist"

identity=${APPLE_SIGNING_IDENTITY:--}
sign=(codesign --force --sign "$identity")
[ "$identity" = - ] ||
    sign+=(--options runtime --entitlements "$repo/package/mac/Entitlements.plist")
# The backend can also run without the app: under the same name, macOS keeps one set of answers.
"${sign[@]}" --identifier com.otezz.mandor "$app/Contents/MacOS/mandor"
"${sign[@]}" "$app"
codesign --verify --deep --strict "$app"

if [ "$kind" = app ]; then
    echo "$app"
else
    dmg=$MANDOR_BUILD/Mandor_${version}_$([ $# -gt 1 ] && echo universal || uname -m).dmg
    ln -s /Applications "$image/Applications"
    hdiutil create -quiet -volname Mandor -srcfolder "$image" -format UDZO -ov "$dmg"
    echo "$dmg"
fi
