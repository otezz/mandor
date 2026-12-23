#!/usr/bin/env bash
# Builds the native client and packs it as an .rpm. Needs rpmbuild.
set -euo pipefail

repo=$(cd "$(dirname "$0")/../.." && pwd)
target=${CARGO_TARGET_DIR:-$repo/native/target}
cd "$repo/native"

cargo build --release --locked
version=$(sed -n '/^\[workspace.package\]/,/^$/s/^version = "\(.*\)"/\1/p' Cargo.toml)
# Counts up, so that a newer build always replaces an older one.
release=$(git rev-list --count HEAD)

rpmbuild -bb --quiet \
    --define "_topdir $target/rpm" \
    --define "version_ $version" \
    --define "release_ $release" \
    --define "program $target/release/mandor-native" \
    --define "source $repo" \
    linux/mandor-native.spec
ls "$target/rpm/RPMS/$(uname -m)/mandor-native-$version-$release.$(uname -m).rpm"
