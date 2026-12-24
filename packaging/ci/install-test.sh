#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Install the package built for this system from DIR and check that it runs:
#   packaging/ci/install-test.sh DIR
# Run as root in a fresh container of the target system (the Packages
# workflow does this for each distribution). Both programs must find all of
# their libraries and answer --version, the app must open under a virtual
# display, and the command-line one must reach the OpenRGB that comes along.
set -eu
DIR=${1:?usage: $0 DIR}
. /etc/os-release
echo "== $PRETTY_NAME"
case " $ID ${ID_LIKE:-} " in
    *" arch "*)
        pacman -Syu --noconfirm
        pacman -U --noconfirm "$DIR"/*.pkg.tar.zst
        pacman -S --noconfirm --needed xorg-server-xvfb ;;
    *" debian "*|*" ubuntu "*)
        export DEBIAN_FRONTEND=noninteractive
        apt-get update
        apt-get install -y "$(realpath "$DIR"/*.deb)"
        apt-get install -y --no-install-recommends xvfb ;;
    *" fedora "*)
        dnf install -y "$DIR"/*.rpm
        # (what every Fedora desktop has; Fedora 43's container lacks it, and
        # GTK aborts without libGLESv2.so.2)
        dnf install -y xorg-x11-server-Xvfb libglvnd-gles mesa-dri-drivers ;;
    *" suse "*|*" opensuse "*)
        # openSUSE's download server often times out; it recovers in minutes.
        for try in 1 2 3 4 5 6; do
            zypper --non-interactive refresh && break
            echo "try $try failed; waiting"
            sleep 90
        done
        zypper --non-interactive --no-gpg-checks install --force-resolution --allow-unsigned-rpm "$DIR"/*.rpm
        zypper --non-interactive install xorg-x11-server-Xvfb ;;
    *) echo "no installer for $ID" >&2; exit 1 ;;
esac
openrgb=/usr/lib/illuminant/openrgb
for program in /usr/bin/illuminant /usr/bin/illuminant-cli "$openrgb"; do
    [ -x "$program" ] || { echo "$program: not installed" >&2; exit 1; }
    if ldd "$program" | grep "not found"; then
        echo "$program: libraries missing" >&2
        exit 1
    fi
done
illuminant --version
illuminant-cli --version
grep -q uaccess /usr/lib/udev/rules.d/60-illuminant.rules
grep -q i2c-dev /usr/lib/modules-load.d/illuminant.conf

# The OpenRGB that comes along answers the command-line program. (There are
# no devices in a container, so the list is empty.)
HOME=$(mktemp -d)
export HOME
"$openrgb" --server > openrgb.log 2>&1 &
server=$!
answered=0
for try in $(seq 30); do
    sleep 1
    if illuminant-cli list; then answered=1; break; fi
done
kill "$server"
[ "$answered" = 1 ] || { cat openrgb.log; echo "OpenRGB did not answer" >&2; exit 1; }

# Still running when the timeout stopped it (124) means it started.
Xvfb :99 -screen 0 1280x800x24 > /dev/null 2>&1 &
display=$!
sleep 2
code=0
DISPLAY=:99 timeout 20 illuminant > log 2>&1 || code=$?
kill "$display" 2>/dev/null || true
cat log
[ "$code" = 124 ] || { echo "it did not keep running ($code)" >&2; exit 1; }
echo "== installed and runs"
