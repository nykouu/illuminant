#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Builds Illuminant and installs it for the current user (into ~/.local):
#
#   scripts/install-local.sh            # build and install
#   scripts/install-local.sh --remove   # uninstall
set -eu
cd "$(dirname "$0")/.."
id=io.github.nykouu.Illuminant
bin="${HOME:?}/.local/bin"
share="${XDG_DATA_HOME:-$HOME/.local/share}"
config="${XDG_CONFIG_HOME:-$HOME/.config}"
apps="$share/applications"
icons="$share/icons/hicolor/scalable/apps"

if [ "${1:-}" = --remove ]; then
    # :? stops the script instead of removing anything if a path is empty.
    rm -f "${bin:?}/illuminant" "${bin:?}/illuminant-cli"
    rm -f "${HOME:?}/.local/lib/illuminant/openrgb" "${HOME:?}/.local/lib/illuminant/openrgb.LICENSE"
    rm -f "${apps:?}/${id:?}.desktop" "${icons:?}/${id:?}.svg"
    rm -f "${config:?}/autostart/${id:?}.desktop"
    echo "Removed. Settings are still in $config/illuminant"
    if [ -e /etc/udev/rules.d/60-illuminant.rules ]; then
        echo "Device access is still set up. To remove that too:"
        echo "  sudo rm /etc/udev/rules.d/60-illuminant.rules /etc/modules-load.d/illuminant.conf"
    fi
    exit 0
fi

cargo build --release
install -Dm755 target/release/illuminant "$bin/illuminant"
install -Dm755 target/release/illuminant-cli "$bin/illuminant-cli"
install -Dm644 "data/icons/$id.svg" "$icons/$id.svg"
mkdir -p "$apps"
# The menu may not have ~/.local/bin on its path.
sed "s|^Exec=.*|Exec=\"$bin/illuminant\"|" "data/$id.desktop" > "$apps/$id.desktop"
update-desktop-database "$apps" 2>/dev/null || true
gtk-update-icon-cache -q "$share/icons/hicolor" 2>/dev/null || true
echo "Installed. Illuminant is in the app menu now."
if [ ! -x "$HOME/.local/lib/illuminant/openrgb" ] && ! command -v openrgb > /dev/null; then
    echo "It still needs OpenRGB. To build its own copy: openrgb/build.sh"
fi
