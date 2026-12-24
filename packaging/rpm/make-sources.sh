#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Make the tarballs illuminant.spec builds from, in DIR (default: ~/rpmbuild/SOURCES):
#   illuminant-VERSION.tar.gz         the source tree at HEAD (git archive)
#   illuminant-VERSION-vendor.tar.xz  every crate dependency (cargo vendor), for offline builds
#   openrgb-COMMIT.tar.gz             the OpenRGB that Illuminant brings along
set -eu
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
OUT=${1:-$HOME/rpmbuild/SOURCES}
VERSION=$(sed -n 's/^Version: *//p' "$ROOT/packaging/rpm/illuminant.spec")
mkdir -p "$OUT"
OUT=$(realpath "$OUT")
OPENRGB=$(sed -n 's/^commit=//p' "$ROOT/openrgb/compile.sh")
cd "$ROOT"
git archive --format=tar.gz --prefix="illuminant-$VERSION/" -o "$OUT/illuminant-$VERSION.tar.gz" HEAD
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cargo vendor --quiet --locked --versioned-dirs "$tmp/vendor" >/dev/null
tar -C "$tmp" -cJf "$OUT/illuminant-$VERSION-vendor.tar.xz" vendor
openrgb/compile.sh --fetch "$OUT/openrgb-$OPENRGB.tar.gz"
echo "Wrote illuminant-$VERSION.tar.gz, illuminant-$VERSION-vendor.tar.xz and openrgb-$OPENRGB.tar.gz to $OUT"
