#!/usr/bin/env bash
# Builds the Android app without Gradle, signed with this computer's debug key:
#   native/android/build.sh [x86_64|arm64-v8a|armeabi-v7a] [debug|release]
# x86_64 is for the emulator, arm64-v8a for phones, armeabi-v7a for devices with 32-bit Android.
# The last one needs a Rune without the size check in rune-staging/src/owned.rs, which can't hold
# on 32-bit; the pinned one still has it.
# Needs an Android SDK with an NDK, and kotlinc or a Kotlin compiler that Gradle has downloaded
# before. The last line it prints is the APK.
set -euo pipefail

abi=${1:-x86_64}
profile=${2:-debug}
case $abi in
    x86_64) triple=x86_64-linux-android ;;
    arm64-v8a) triple=aarch64-linux-android ;;
    armeabi-v7a) triple=armv7-linux-androideabi ;;
    *) echo "unknown: $abi" >&2; exit 2 ;;
esac

native=$(cd "$(dirname "$0")/.." && pwd)
target=${CARGO_TARGET_DIR:-$native/target}
sdk=${ANDROID_HOME:-$HOME/Android/Sdk}
newest() { printf '%s\n' "$@" | sort -V | tail -1; }
ndk=$(newest "$sdk"/ndk/*)/toolchains/llvm/prebuilt/linux-x86_64/bin
tools=$(newest "$sdk"/build-tools/*)
android=$(newest "$sdk"/platforms/android-*)/android.jar
min=26
# The NDK names the 32-bit one differently from Rust.
clang=$ndk/${triple/#armv7-/armv7a-}$min-clang
cd "$native"

upper=$(tr 'a-z-' 'A-Z_' <<< "$triple")
export "CC_${triple//-/_}=$clang" "AR_${triple//-/_}=$ndk/llvm-ar"
export "CARGO_TARGET_${upper}_LINKER=$clang"
# Rust leaves NEON off for 32-bit ARM, though nearly every device with Android 8 has it, and
# scrolling drops about three times as many frames without.
[ "$abi" != armeabi-v7a ] || export "CARGO_TARGET_${upper}_RUSTFLAGS=-C target-feature=+neon"
flags=(--locked -p mandor-android --target "$triple")
[ "$profile" = debug ] || flags+=(--release)
cargo build "${flags[@]}"
so=$target/$triple/$profile/libmandor_android.so

rev=$(sed -n 's/^rune = .*rev = "\([0-9a-f]\{7\}\).*/\1/p' Cargo.toml)
rune=$(newest ~/.cargo/git/checkouts/rune-*/"$rev")
python3 "$rune/scripts/check_android_so.py" --so "$so" --clang "$clang" \
    --nm "$ndk/llvm-nm" --readelf "$ndk/llvm-readelf" --require-symbol JNI_OnLoad --max-tls-keys 24

out=$target/android/$abi-$profile
rm -rf "$out"
mkdir -p "$out/apk/lib/$abi" "$out/res"

# Rune's side in Kotlin, and ours.
jars=~/.gradle/caches/modules-2/files-2.1
found() { find "$jars/$1" -name "$2" ! -name '*-sources.jar' 2> /dev/null | sort -V | tail -1; }
if command -v kotlinc > /dev/null; then
    stdlib=$(dirname "$(dirname "$(readlink -f "$(command -v kotlinc)")")")/lib/kotlin-stdlib.jar
    kotlin=(kotlinc)
else
    compiler=$(found org.jetbrains.kotlin/kotlin-compiler-embeddable 'kotlin-compiler-embeddable-*.jar')
    version=${compiler##*-embeddable-}
    [ -n "$compiler" ] || { echo "no Kotlin compiler" >&2; exit 1; }
    stdlib=$(found org.jetbrains.kotlin/kotlin-stdlib "kotlin-stdlib-$version")
    classes=$compiler:$stdlib
    classes+=:$(found org.jetbrains.kotlin/kotlin-script-runtime "kotlin-script-runtime-$version")
    classes+=:$(found org.jetbrains.kotlinx/kotlinx-coroutines-core-jvm '*.jar')
    classes+=:$(found org.jetbrains/annotations '*.jar')
    kotlin=(java -cp "$classes" org.jetbrains.kotlin.cli.jvm.K2JVMCompiler -no-stdlib -no-reflect)
fi
"${kotlin[@]}" -nowarn -cp "$android:$stdlib" -jvm-target 11 -d "$out/rune.jar" \
    "$rune"/crates/rune/android/src/main/java/dev/rune/*.kt android/java/com/otezz/mandornative/*.kt 2> "$out/kotlin.log" ||
    { cat "$out/kotlin.log" >&2; exit 1; }
"$tools/d8" --lib "$android" --min-api $min --output "$out/apk" "$out/rune.jar" "$stdlib"

cp -r android/res/. "$out/res"
"$tools/aapt2" compile --dir "$out/res" -o "$out/res.zip"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' ../backend/Cargo.toml | head -1)
"$tools/aapt2" link -I "$android" --version-name "$version" \
    --version-code "$(git rev-list --count HEAD)" --manifest android/AndroidManifest.xml -o "$out/raw.apk" "$out/res.zip"
"$ndk/llvm-strip" --strip-debug -o "$out/apk/lib/$abi/libmandor_android.so" "$so"
# Not compressed, so that Android runs the library from where it is.
(cd "$out/apk" && zip -q "$out/raw.apk" classes*.dex && zip -q0 "$out/raw.apk" lib/*/*.so)
"$tools/zipalign" -f -P 16 4 "$out/raw.apk" "$out/aligned.apk"

key=~/.android/debug.keystore
[ -e $key ] || keytool -genkeypair -keystore $key -storepass android -keypass android \
    -alias androiddebugkey -keyalg RSA -validity 10000 -dname "CN=Android Debug,O=Android,C=US"
apk=$out/mandor.apk
"$tools/apksigner" sign --ks $key --ks-pass pass:android --out "$apk" "$out/aligned.apk"
echo "$apk"
