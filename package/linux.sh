#!/usr/bin/env bash
# Builds Mandor and packs it: package/linux.sh [rpm] [deb]
# Needs rpmbuild or dpkg-deb, and what package/build.sh does. Ends with the names of the packages.
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
export MANDOR_BUILD=${MANDOR_BUILD:-$repo/target}
# Counts up, so that a newer build always replaces an older one.
release=$(git -C "$repo" rev-list --count HEAD)
MANDOR_BUILD_NUMBER=$release "$repo/package/build.sh"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$repo/backend/Cargo.toml" | head -1)
root=$MANDOR_BUILD/root
rm -rf "$root"
put() { install -Dm"$1" "$2" "$root/$3"; }
put 755 "$MANDOR_BUILD/bin/mandor" usr/bin/mandor
put 755 "$MANDOR_BUILD/bin/mandor-native" usr/bin/mandor-native
put 644 "$repo/package/linux/Mandor.desktop" usr/share/applications/Mandor.desktop
put 644 "$repo/package/linux/mandor.service" usr/lib/systemd/user/mandor.service
icons=$repo/package/icons
put 644 "$icons/32x32.png" usr/share/icons/hicolor/32x32/apps/mandor.png
put 644 "$icons/128x128.png" usr/share/icons/hicolor/128x128/apps/mandor.png
put 644 "$icons/128x128@2x.png" usr/share/icons/hicolor/256x256/apps/mandor.png

for kind in "${@:-rpm}"; do
    case $kind in
        rpm)
            rpmbuild -bb --quiet \
                --define "_topdir $MANDOR_BUILD/rpm" \
                --define "version_ $version" \
                --define "release_ $release" \
                --define "root_ $root" \
                "$repo/package/linux/mandor.spec"
            arch=$(uname -m)
            ls "$MANDOR_BUILD/rpm/RPMS/$arch/mandor-$version-$release.$arch.rpm"
            ;;
        deb)
            arch=$(dpkg --print-architecture)
            deb=$MANDOR_BUILD/mandor_$version-${release}_$arch.deb
            mkdir -p "$root/DEBIAN"
            sed -e "s/@version@/$version-$release/" -e "s/@arch@/$arch/" \
                "$repo/package/linux/control" > "$root/DEBIAN/control"
            dpkg-deb --root-owner-group --build "$root" "$deb" > /dev/null
            rm -r "$root/DEBIAN"
            ls "$deb"
            ;;
        *) echo "package/linux.sh doesn't know \"$kind\"" >&2; exit 2 ;;
    esac
done
