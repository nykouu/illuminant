#!/bin/sh
# Builds Illuminant's own OpenRGB and installs it for this user, next to the app.
# Not needed for the Flatpak, which brings it along.
set -eu
here="$(cd "$(dirname "$0")" && pwd)"
# Release 1.1. Git checks that what it downloads matches this ID.
commit=8e16de27858cf2be6af54a33ce003df74cb9fd3e
cache="${XDG_CACHE_HOME:-${HOME:?}/.cache}/illuminant/openrgb"
source="$cache/source"
build="$cache/cmake"
target="${HOME:?}/.local/lib/illuminant"

say() { printf '\n%s\n' "$*"; }

# Everything that's missing, in one go
missing=
need() { command -v "$1" > /dev/null || missing="$missing $1"; }
need git; need cmake; need make; need g++; need pkg-config
if command -v pkg-config > /dev/null; then
    pkg-config --exists libusb-1.0 || missing="$missing libusb"
    pkg-config --exists hidapi-hidraw || pkg-config --exists hidapi || missing="$missing hidapi"
fi
if [ -n "$missing" ]; then
    echo "Missing:$missing"
    echo "  Arch:   sudo pacman -S --needed base-devel cmake git hidapi libusb"
    echo "  Fedora: sudo dnf install cmake gcc-c++ make git hidapi-devel libusbx-devel"
    echo "  Debian: sudo apt install build-essential cmake git libhidapi-dev libusb-1.0-0-dev"
    exit 1
fi

# Fetched and patched again only when the version or the patch changes
stamp="$commit $(cksum < "$here/illuminant.patch")"
if [ "$(cat "$cache/stamp" 2> /dev/null || true)" != "$stamp" ]; then
    say "Downloading OpenRGB 1.1"
    mkdir -p "$source"
    git -C "$source" init -q
    git -C "$source" fetch -q --depth 1 https://github.com/CalcProgrammer1/OpenRGB.git "$commit" ||
        git -C "$source" fetch -q --depth 1 https://gitlab.com/CalcProgrammer1/OpenRGB.git "$commit"
    git -C "$source" checkout -q -f "$commit"
    git -C "$source" apply --whitespace=nowarn "$here/illuminant.patch"
    echo "$stamp" > "$cache/stamp"
fi

say "Building. This takes a few minutes."
cmake -S "$here" -B "$build" -DOPENRGB="$source" -DCMAKE_BUILD_TYPE=Release > "$cache/cmake.log" 2>&1 || { tail -20 "$cache/cmake.log"; exit 1; }
cmake --build "$build" -j"$(nproc)" > "$cache/build.log" 2>&1 || {
    grep -m 5 -A 3 'error' "$cache/build.log" || tail -20 "$cache/build.log"
    echo "The build failed. All of it is in $cache/build.log"
    exit 1
}

mkdir -p "$target"
# Under a new name first: the old one may be running.
install -m755 "$build/openrgb" "$target/openrgb.new"
strip "$target/openrgb.new" 2> /dev/null || true
mv -f "$target/openrgb.new" "$target/openrgb"
install -m644 "$source/LICENSE" "$target/openrgb.LICENSE"
say "Installed $target/openrgb"
say "Done. Quit Illuminant and open it again to use it. It asks for access to your devices if it needs to."
echo "The build files take up $(du -sh "$cache" | cut -f1) in $cache and can be deleted."
