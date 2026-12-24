#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Builds Illuminant's own OpenRGB for a package (openrgb/build.sh is the one
# for yourself):
#   openrgb/compile.sh DIR [TARBALL]     build into DIR
#   openrgb/compile.sh --fetch TARBALL   only download the source
# Without a tarball it downloads one. DIR gets the program, its licence and
# the udev rules that let users reach their lighting devices.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
# Release 1.1
commit=8e16de27858cf2be6af54a33ce003df74cb9fd3e
sum=92839b6703e2ff1355adb374dfc92666489fcbe3ac2ed721fa6f0ef1e44845c1

fetch() {
    echo "$sum  $1" | sha256sum -c --status 2>/dev/null && return
    curl -fsSL --retry 5 -o "$1" "https://github.com/CalcProgrammer1/OpenRGB/archive/$commit.tar.gz"
    echo "$sum  $1" | sha256sum -c
}

if [ "${1:-}" = --fetch ]; then
    fetch "${2:?usage: $0 --fetch TARBALL}"
    exit 0
fi
out=$(realpath -m "${1:?usage: $0 DIR [TARBALL]}")
mkdir -p "$out"
tarball=${2:-$out/source.tar.gz}
fetch "$tarball"
tarball=$(realpath "$tarball")

work=$(mktemp -d)
trap 'rm -rf "${work:?}"' EXIT
mkdir "$work/source" "$work/home"
tar -xzf "$tarball" -C "$work/source" --strip-components=1
patch -s -d "$work/source" -p1 < "$here/illuminant.patch"
# The same build everywhere, whatever the system's own flags for packages are
unset CFLAGS CXXFLAGS CPPFLAGS LDFLAGS
cmake -S "$here" -B "$work/build" -DOPENRGB="$work/source" -DCMAKE_BUILD_TYPE=Release
cmake --build "$work/build" -j"$(nproc)"

install -m 0755 "$work/build/openrgb" "$out/openrgb"
strip "$out/openrgb"
install -m 0644 "$work/source/LICENSE" "$out/openrgb.LICENSE"
HOME="$work/home" "$out/openrgb" --print-udev-rules > "$out/60-illuminant.rules"
grep -q uaccess "$out/60-illuminant.rules"
echo "Built $out/openrgb"
