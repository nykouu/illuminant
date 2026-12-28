#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Build Illuminant-VERSION-ARCH.AppImage with quick-sharun (pkgforge-dev's
# Anylinux-AppImages). It bundles every library Illuminant uses, glibc and its
# dynamic loader included, so the AppImage doesn't depend on the host's C
# library and runs on old and new distributions alike.
#
#   packaging/appimage/build.sh [OUTDIR]
#
# Run it as root in an Arch Linux container with the build dependencies
# installed (see the appimage job in .github/workflows/packages.yml): it
# installs Illuminant into /usr first, because quick-sharun collects files
# from the system. The AppImage starts the app and brings its OpenRGB; the
# command-line program and the udev rules are in the native packages (the app
# sets up the rules itself where they are missing).
set -eu
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
OUT=${1:-$ROOT/target/appimage}
ARCH=$(uname -m)
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -n1)
WORK="$ROOT/target/appimage-work"
ID=io.github.nykouu.Illuminant
# A pinned revision; quick-sharun pins the tools it downloads by checksum.
QS_REV=1a5594c7f47ec5cb46ce70f6e11b5c5781f17f5f

(cd "$ROOT" && cargo build --release --locked && openrgb/compile.sh target/openrgb)
"$ROOT/install.sh" --prefix /usr

rm -rf "$WORK"
mkdir -p "$WORK" "$OUT"
cd "$WORK"
TOOLS="https://raw.githubusercontent.com/pkgforge-dev/Anylinux-AppImages/$QS_REV/useful-tools"
# GitHub sometimes answers with an error for a moment: try again, and say what
# went wrong if it stays that way.
fetch() { curl -fsSL --retry 6 --retry-delay 5 --retry-all-errors -o "$1" "$2"; }
fetch quick-sharun "$TOOLS/quick-sharun.sh"
fetch get-debloated-pkgs "$TOOLS/get-debloated-pkgs.sh"
chmod +x quick-sharun get-debloated-pkgs
# Slimmed-down Mesa (no 165 MB LLVM), ICU and GTK from the same project.
./get-debloated-pkgs --add-common --prefer-nano ffmpeg-mini

export ICON=/usr/share/icons/hicolor/256x256/apps/$ID.png
export DESKTOP=/usr/share/applications/$ID.desktop
export OUTPATH="$OUT"
export OUTNAME="Illuminant-$VERSION-$ARCH.AppImage"
# Videos (GStreamer), shaders (OpenGL) and the screen (PipeWire) are loaded
# while running.
export DEPLOY_GSTREAMER=1 DEPLOY_OPENGL=1 DEPLOY_PIPEWIRE=1
./quick-sharun /usr/bin/illuminant /usr/lib/illuminant/openrgb
echo 'ILLUMINANT_OPENRGB=${SHARUN_DIR}/bin/openrgb' >> AppDir/.env
./AppDir/bin/openrgb --version
./quick-sharun --make-appimage
# Starts it under a virtual display and fails the build if it crashes.
./quick-sharun --test "$OUT/$OUTNAME"
echo "Built $OUT/$OUTNAME"
