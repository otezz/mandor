#!/usr/bin/env bash
# Makes the unsigned app of a built program, for phone.sh and simulator.sh:
#   bundle.sh <program> <folder for Mandor.app> <options for Rune's ios-app>...
set -euo pipefail

cd "$(dirname "$0")/.."
program=$1
out=$2
shift 2

rev=$(sed -n 's/^rune = .*rev = "\([0-9a-f]\{7\}\).*/\1/p' Cargo.toml)
rune=$(ls -d ~/.cargo/git/checkouts/rune-*/"$rev" | head -1)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' ../backend/Cargo.toml | head -1)
# An iPhone's icon has no transparent parts.
icon=$out/icon.png
mkdir -p "$out"
sips -s format jpeg -s formatOptions best ../package/icons/icon.png --out "$out/icon.jpg" > /dev/null
sips -s format png -Z 800 -p 1024 1024 --padColor FFFFFF "$out/icon.jpg" --out "$icon" > /dev/null
# The id is older than the name: with another one, phones would lose what the app keeps.
"$rune/scripts/ios-app" --manifest-path "$PWD/Cargo.toml" -p mandor-ios --name Mandor \
    --bundle-id com.otezz.mandor-native.trial --version "$version" \
    --build-number "$(git rev-list --count HEAD)" --icon "$icon" --no-sign \
    --binary "$program" --out "$out" "$@"

plist=$out/Mandor.app/Info.plist
plutil -insert NSLocalNetworkUsageDescription \
    -string "To reach Mandor on a computer in the same network." "$plist"
plutil -insert NSCameraUsageDescription \
    -string "To scan the code that mandor status shows, instead of typing an address." "$plist"
