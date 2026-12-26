#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Builds the files that go to games into kits/bin. They are kept in Git, since
# most places that build packages have no compiler for Windows. After changing
# them, run this on Ubuntu 24.04 with gcc and gcc-mingw-w64 (CI compares).
set -eu
cd "$(dirname "$0")"
bin="${1:-bin}"
mkdir -p "$bin"
flags="-Os -std=gnu99 -Wall -Wextra -fno-ident -ffile-prefix-map=$PWD=."
windows="-shared -s -static-libgcc -Wl,--no-insert-timestamp -Wl,--image-base,0x6A000000"
for kit in chroma logitech alienfx; do
    for cpu in x86_64 i686; do
        suffix=$([ $cpu = x86_64 ] && echo 64 || echo 32)
        # shellcheck disable=SC2086
        $cpu-w64-mingw32-gcc $flags $windows -Wno-cast-function-type -o "$bin/$kit$suffix.dll" "$kit.c" "$kit.def" -lws2_32 -lole32 -luser32
    done
done
# shellcheck disable=SC2086
x86_64-w64-mingw32-gcc $flags $windows -o "$bin/truck64.dll" truck.c -lws2_32
# shellcheck disable=SC2086
x86_64-w64-mingw32-gcc $flags ${windows#-shared} -mwindows -o "$bin/race64.exe" race.c -lws2_32 -ladvapi32
# shellcheck disable=SC2086
x86_64-linux-gnu-gcc $flags -shared -fPIC -fvisibility=hidden -s -Wl,--build-id=none -o "$bin/truck.so" truck.c
