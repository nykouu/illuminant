#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Build the .deb (Debian, Ubuntu) from this checkout with cargo-deb (its
# settings are [package.metadata.deb] in crates/app/Cargo.toml):
#   packaging/deb/build.sh deps     install what the build needs (root)
#   packaging/deb/build.sh [DIR]    build into DIR (default: ./out)
# Build it on the oldest system it is for; it runs on newer ones too.
set -eu
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
cd "$ROOT"
if [ "${1:-}" = deps ]; then
    export DEBIAN_FRONTEND=noninteractive
    apt-get update
    apt-get install -y --no-install-recommends ca-certificates curl git build-essential pkg-config dpkg-dev python3 cmake \
        libgtk-4-dev libadwaita-1-dev libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev libssl-dev \
        libhidapi-dev libusb-1.0-0-dev desktop-file-utils appstream
    exit 0
fi
OUT=$(realpath -m "${1:-$ROOT/out}")
if ! command -v cargo >/dev/null; then
    [ -f "$HOME/.cargo/env" ] || curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal
    . "$HOME/.cargo/env"
fi
command -v cargo-deb >/dev/null || cargo install --locked cargo-deb
# Everything that goes in; cargo-deb only packs it.
cargo build --release --locked
openrgb/compile.sh target/openrgb
cargo deb --locked --no-build -p illuminant
deb=$(ls -t target/debian/*.deb | head -n1)
dpkg-deb -I "$deb"
mkdir -p "$OUT"
cp "$deb" "$OUT"/
ls "$OUT"
