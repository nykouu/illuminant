# Packaging Illuminant

Laid out like Blendhub's, Pictogram's and Transmogrify's `packaging/`, with the
same scripts and workflow jobs.

| System | Package | Built on | Tested on |
|---|---|---|---|
| Arch Linux and derivatives | `.pkg.tar.zst` | Arch | Arch |
| Debian 13+, Ubuntu 24.04+ | `.deb` | Ubuntu 24.04 | Ubuntu 24.04, Debian 13, newest Ubuntu |
| Fedora 43+ | `.fc43.rpm` | Fedora 43 | Fedora 43, newest Fedora |
| openSUSE Tumbleweed | `.suse.rpm` | Tumbleweed | Tumbleweed |
| Anything with Flatpak | `.flatpak` (x86_64, aarch64) | GNOME 51 runtime | builds only |
| Anything else with glibc | AppImage | Arch | starts on Ubuntu 22.04 |

"Tested" means installed on a fresh system, both programs asked for their
version, the bundled OpenRGB started and asked for its devices, and the app
opened under a virtual display (`ci/install-test.sh`). There are no lights in a
container, so nothing here tests lighting.

Every native package installs `/usr/bin/illuminant` (the app),
`/usr/bin/illuminant-cli`, OpenRGB in `/usr/lib/illuminant`, the udev rules and
the `i2c-dev` module setting that give access to lighting devices, the desktop
entry, AppStream metadata, the icon, the licences and the README. They don't get
in the way of an installed OpenRGB.

## Releasing

```sh
packaging/bump-version.sh 0.2.0 "One-line summary"
git commit -am "Release 0.2.0" && git push
```

Then publish a release with the new tag `v0.2.0` on GitHub's release page, or
push the tag. Either one runs `release.yml`: it checks that every file states
the same version, builds and tests every package, and adds them to the release
with `SHA256SUMS`. The release notes are `docs/releases/<version>.md` if it
exists, otherwise the one-line summary.

The jobs run in fresh containers through `ci/in-image.sh`, which tries several
registries for each system's image, because any of them refuses GitHub's
machines at times. Only the Flatpak job depends on a single one (ghcr.io).

To try a change without releasing, push it to a branch or run **Packages**
from the Actions tab. The packages are then on the run's page.

## Building one by hand

Each `build.sh` takes `deps` (installs what the build needs, as root) or an
output folder:

```sh
packaging/arch/build.sh deps && packaging/arch/build.sh out    # Arch
packaging/deb/build.sh deps && packaging/deb/build.sh out      # Debian, Ubuntu
packaging/rpm/build.sh deps && packaging/rpm/build.sh out      # Fedora, openSUSE
packaging/ci/install-test.sh out                               # install and try it (root)
packaging/flatpak/build.sh                                     # build and install the Flatpak
packaging/flatpak/build.sh --bundle                            # or write a file to share
```

## Notes

- **OpenRGB:** `openrgb/compile.sh` downloads OpenRGB 1.1's source, checks it,
  adds `openrgb/illuminant.patch` and builds it without windows. The Flatpak
  builds the same commit as a module. To move to another OpenRGB, change the
  commit in `openrgb/compile.sh` (with its checksum), `openrgb/build.sh`, the
  PKGBUILD (with its checksum), the RPM spec and the Flatpak manifest;
  `check-version.sh` tells when they differ.
- **`install.sh`** puts a built Illuminant in place for packages. It builds
  nothing. To install it just for yourself, use `scripts/install-local.sh`.
- **Flatpak:** it builds offline from `flatpak/cargo-sources.json`; after
  `Cargo.lock` changes, run `python3 packaging/flatpak/cargo-sources.py` (CI
  checks this). Permission to run commands on the system
  (`org.freedesktop.Flatpak`) and to every device is something Flathub's
  reviewers may question.
- **AppImage:** quick-sharun from pkgforge-dev's Anylinux-AppImages (pinned
  revision) in an Arch container. It bundles every library, glibc and its
  loader included, so it runs on older systems too.
