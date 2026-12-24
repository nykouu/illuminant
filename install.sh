#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Put a built Illuminant in place, for packages:
#
#   ./install.sh --destdir DIR --prefix /usr [--without-openrgb]
#
# Builds nothing (cargo build --release and openrgb/compile.sh target/openrgb
# do). To install it just for yourself, use scripts/install-local.sh.
set -eu

ID=io.github.nykouu.Illuminant
HERE=$(cd "$(dirname "$0")" && pwd)
PREFIX=/usr/local
DESTDIR=""
OPENRGB=1

while [ $# -gt 0 ]; do
    case "$1" in
        --prefix) PREFIX=$2; shift ;;
        --destdir) DESTDIR=$2; shift ;;
        --without-openrgb) OPENRGB=0 ;;
        -h|--help) sed -n '3,8p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "install.sh: unknown option: $1 (try --help)" >&2; exit 1 ;;
    esac
    shift
done

BUILT="${CARGO_TARGET_DIR:-$HERE/target}/release"
for program in illuminant illuminant-cli; do
    [ -x "$BUILT/$program" ] || { echo "install.sh: build first: cargo build --release" >&2; exit 1; }
done
[ $OPENRGB = 0 ] || [ -x "$HERE/target/openrgb/openrgb" ] || { echo "install.sh: build first: openrgb/compile.sh target/openrgb" >&2; exit 1; }
SHARE="$DESTDIR$PREFIX/share"
LIB="$DESTDIR$PREFIX/lib"

install -D -m 0755 "$BUILT/illuminant" "$DESTDIR$PREFIX/bin/illuminant"
install -D -m 0755 "$BUILT/illuminant-cli" "$DESTDIR$PREFIX/bin/illuminant-cli"
install -D -m 0644 "$HERE/data/$ID.desktop" "$SHARE/applications/$ID.desktop"
install -D -m 0644 "$HERE/data/$ID.metainfo.xml" "$SHARE/metainfo/$ID.metainfo.xml"
install -D -m 0644 "$HERE/data/icons/$ID.svg" "$SHARE/icons/hicolor/scalable/apps/$ID.svg"
for size in 64 128 256 512; do
    install -D -m 0644 "$HERE/data/icons/hicolor/${size}x${size}/apps/$ID.png" "$SHARE/icons/hicolor/${size}x${size}/apps/$ID.png"
done
if [ $OPENRGB = 1 ]; then
    install -D -m 0755 "$HERE/target/openrgb/openrgb" "$LIB/illuminant/openrgb"
    install -D -m 0644 "$HERE/target/openrgb/openrgb.LICENSE" "$LIB/illuminant/openrgb.LICENSE"
    # Access to the lighting devices, for whoever sits at the computer
    install -D -m 0644 "$HERE/target/openrgb/60-illuminant.rules" "$LIB/udev/rules.d/60-illuminant.rules"
    install -D -m 0644 "$HERE/data/modules-load.conf" "$LIB/modules-load.d/illuminant.conf"
fi
