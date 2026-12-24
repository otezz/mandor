#!/usr/bin/env bash
# Installs the iPhone trial again every fifth night, before a free account's 7 days are over:
#   TEAM=<Apple team id> DEVICE=<the iPhone's UDID> native/ios/renew.sh on
#   native/ios/renew.sh off
# It does so between 2 and 4 at night, or at any hour of the last day if that didn't work.
# It installs the version phone.sh installed last. "on" copies the scripts, so run it again after
# changing them.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
kept=~/Library/"Application Support"/mandor-iphone-trial
label=com.otezz.mandor-iphone-trial
plist=~/Library/LaunchAgents/$label.plist

stop() {
    launchctl bootout "gui/$UID/$label" 2> /dev/null || true
    rm -f "$plist"
}

start() {
    : "${TEAM:?}" "${DEVICE:?}"
    if [ ! -d "$kept/Mandor.app" ]; then
        echo "Install the app with phone.sh first." >&2
        exit 1
    fi
    stop
    rm -rf "$kept/ios"
    mkdir -p "$kept/ios"
    cp -R "$here/phone.sh" "$here/renew.sh" "$here/profile" "$kept/ios/"
    cat > "$plist" << EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key><string>$label</string>
    <key>ProgramArguments</key>
    <array><string>/bin/bash</string><string>$kept/ios/renew.sh</string><string>check</string></array>
    <key>EnvironmentVariables</key>
    <dict><key>TEAM</key><string>$TEAM</string><key>DEVICE</key><string>$DEVICE</string></dict>
    <key>StartInterval</key><integer>1800</integer>
</dict>
</plist>
EOF
    launchctl bootstrap "gui/$UID" "$plist"
}

hours_old() {
    echo $((($(date +%s) - $(stat -f %m "$kept/installed")) / 3600))
}

# Asking whether it is locked needs an answer from the iPhone, so this fails while it is away.
renew() {
    date
    xcrun devicectl device info lockState --device "$DEVICE" --timeout 30 &&
        bash "$here/phone.sh" --again
}

check() {
    local age last_day=144
    age=$(hours_old)
    # Half a day short of 5 days, so that the fifth night counts whatever the hour of the last one.
    [ "$age" -ge 108 ] || return 0
    case $(date +%H) in
    02 | 03) ;;
    *) [ "$age" -ge $last_day ] || return 0 ;;
    esac
    renew > "$kept/renew.log" 2>&1 && return
    [ "$age" -ge $last_day ] || return 0
    osascript -e 'display notification "Unlock the iPhone near this Mac, on the same Wi-Fi. It tries again every half hour." with title "Mandor on the iPhone is about to stop opening"'
}

case ${1:-} in
on) start ;;
off) stop ;;
check) check ;;
*)
    echo "Use: renew.sh on|off" >&2
    exit 1
    ;;
esac
