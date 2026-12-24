#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Check that every file states the same version (and that it matches VERSION
# or the tag in $GITHUB_REF_NAME, if given).
set -eu
cd "$(dirname "$0")/.."
cargo=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)
spec=$(sed -n 's/^Version: *//p' packaging/rpm/illuminant.spec)
arch=$(sed -n 's/^pkgver=//p' packaging/arch/PKGBUILD)
meta=$(sed -n 's/.*<release version="\([^"]*\)".*/\1/p' data/io.github.nykouu.Illuminant.metainfo.xml | head -n1)
want=${1:-$cargo}
want=${want#v}
ok=1
for pair in "Cargo.toml:$cargo" "illuminant.spec:$spec" "PKGBUILD:$arch" "metainfo (newest release):$meta"; do
    if [ "${pair#*:}" != "$want" ]; then
        echo "version mismatch: ${pair%%:*} says ${pair#*:}, expected $want" >&2
        ok=0
    fi
done
# The OpenRGB that everything builds
commit=$(sed -n 's/^commit=//p' openrgb/compile.sh)
for file in openrgb/build.sh packaging/arch/PKGBUILD packaging/rpm/illuminant.spec packaging/flatpak/io.github.nykouu.Illuminant.yml; do
    grep -q "$commit" "$file" || { echo "$file: another OpenRGB than openrgb/compile.sh ($commit)" >&2; ok=0; }
done
[ "$ok" = 1 ] && echo "All files say version $want."
[ "$ok" = 1 ]
