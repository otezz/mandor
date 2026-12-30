#!/usr/bin/env bash
# Touches the iPhone trial in its simulator, where `simulator.sh` started it. The steps come from
# standard input, one a line; names are the keys in the code, or the words on the screen:
#   tap NAME | hold NAME | at X Y | hold-at X Y | type TEXT | type-file PATH | up | down | back |
#   drag X Y X Y | hold-drag X Y X Y, which picks up what is there first
#   answer BUTTON, on a question of the phone itself |
#   wait NAME | gone NAME | sleep SECONDS | home | open | shot PATH.png | tree |
#   app ID, for the steps after it, as com.apple.mobileslideshow
# Nothing is kept of a run, as what is typed would be in it.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cat > "$work/steps"
export TEST_RUNNER_STEPS=$work/steps TEST_RUNNER_APP=com.otezz.mandor
device=$(xcrun simctl list devices | grep "mandor-trial (" | grep -oE "[0-9A-F-]{36}" | head -1)

build=${TOUCH_BUILD:-${TMPDIR:-/tmp}/mandor-touch}
if [ ! -e "$build/built" ] || [ -n "$(find "$here" -newer "$build/built" -type f)" ]; then
    xcodebuild build-for-testing -quiet -project "$here/Touch.xcodeproj" -scheme Touch \
        -destination "id=$device" -derivedDataPath "$build" >&2
    touch "$build/built"
fi

done=0
xcodebuild test-without-building -destination "id=$device" \
    -xctestrun "$(ls "$build"/Build/Products/*.xctestrun | head -1)" \
    -resultBundlePath "$work/result.xcresult" > "$work/log" 2>&1 || done=$?
# xcodebuild tells what it types; the steps are told by their own lines instead.
grep -vE "Type |t = +[0-9.]+s" "$work/log" | grep -E "^STEP|error:|^ +[A-Z][A-Za-z]+, 0x|TEST (SUCC|FAIL)" || true
exit $done
