#!/usr/bin/env bash
# Makes the unsigned app of a built program, with its part in the share sheet, for phone.sh and simulator.sh:
#   bundle.sh <program> <folder for Mandor.app> <options for Rune's ios-app>...
set -euo pipefail

cd "$(dirname "$0")/.."
program=$1
out=$2
shift 2

rev=$(sed -n 's/^rune = .*rev = "\([0-9a-f]\{7\}\).*/\1/p' Cargo.toml)
rune=$(ls -d ~/.cargo/git/checkouts/rune-*/"$rev" | head -1)
number=$(git rev-list --count HEAD)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' ../backend/Cargo.toml | head -1)
# The id is older than the name: with another one, phones would lose what the app keeps.
"$rune/scripts/ios-app" --manifest-path "$PWD/Cargo.toml" -p mandor-ios --name Mandor \
    --bundle-id com.otezz.mandor-native.trial --version "$version" \
    --build-number "$number" --icon ios/icon.png --no-sign \
    --binary "$program" --out "$out" "$@"

plist=$out/Mandor.app/Info.plist
plutil -insert NSLocalNetworkUsageDescription \
    -string "To reach Mandor on a computer in the same network." "$plist"
plutil -insert NSCameraUsageDescription \
    -string "To take pictures for a message, and to scan the code that mandor status shows." "$plist"
plutil -insert CFBundleURLTypes -json \
    '[{"CFBundleURLName": "com.otezz.mandor-native.trial", "CFBundleURLSchemes": ["mandor"]}]' "$plist"

case " $* " in
*" --target device "*) sdk=(iphoneos clang -target arm64-apple-ios15.0) ;;
*)
    # Without signing, a program has its entitlements in itself.
    sdk=(iphonesimulator clang -target arm64-apple-ios15.0-simulator
        -Wl,-sectcreate,__TEXT,__entitlements,ios/profile/Shared.entitlements)
    ;;
esac
share=$out/Mandor.app/PlugIns/Share.appex
mkdir -p "$share"
xcrun --sdk "${sdk[@]}" -fobjc-arc -fmodules -fapplication-extension -Os \
    -Wall -Werror -e _NSExtensionMain \
    -framework UIKit -framework ImageIO -framework UniformTypeIdentifiers \
    ios/share/share.m -o "$share/Share"
cp ios/share/Info.plist "$share/Info.plist"
plutil -insert CFBundleShortVersionString -string "$version" "$share/Info.plist"
plutil -insert CFBundleVersion -string "$number" "$share/Info.plist"
