# SPDX-License-Identifier: GPL-3.0-or-later
# Fedora and openSUSE. Builds offline from the source tarball, a tarball of
# vendored crates and OpenRGB's; packaging/rpm/make-sources.sh gets all three.

# Everything is stripped already (Cargo.toml and openrgb/compile.sh).
%global debug_package %{nil}
%global openrgb 8e16de27858cf2be6af54a33ce003df74cb9fd3e

Name:           illuminant
Version:        0.3.0
Release:        1%{?dist}
Summary:        Control RGB lighting
# Illuminant is GPL-3.0-or-later and OpenRGB GPL-2.0-or-later; the vendored
# Rust crates are MIT/Apache-2.0/BSD/ISC/Zlib/Unicode/MPL-2.0.
License:        GPL-3.0-or-later AND GPL-2.0-or-later
URL:            https://github.com/nykouu/illuminant
Source0:        %{name}-%{version}.tar.gz
Source1:        %{name}-%{version}-vendor.tar.xz
Source2:        https://github.com/CalcProgrammer1/OpenRGB/archive/%{openrgb}.tar.gz#/openrgb-%{openrgb}.tar.gz

BuildRequires:  cargo >= 1.92
BuildRequires:  rust >= 1.92
BuildRequires:  gcc-c++
BuildRequires:  cmake
BuildRequires:  make
BuildRequires:  patch
BuildRequires:  pkgconfig(gtk4) >= 4.12
BuildRequires:  pkgconfig(libadwaita-1) >= 1.5
BuildRequires:  pkgconfig(gstreamer-1.0) >= 1.20
BuildRequires:  pkgconfig(gstreamer-app-1.0) >= 1.20
# (openSUSE answers pkgconfig(openssl) with LibreSSL, which can't do the
# pre-shared keys that Philips Hue needs)
%if 0%{?suse_version}
BuildRequires:  libopenssl-devel
%else
BuildRequires:  pkgconfig(openssl)
%endif
BuildRequires:  pkgconfig(hidapi-hidraw)
BuildRequires:  pkgconfig(libusb-1.0)
BuildRequires:  desktop-file-utils

Requires:       hicolor-icon-theme
%if 0%{?suse_version}
Requires:       gstreamer-plugins-base
Recommends:     gstreamer-plugins-good
Recommends:     gstreamer-plugins-libav
Recommends:     gstreamer-plugin-pipewire
%else
Requires:       gstreamer1-plugins-base
Requires:       libglvnd-egl
Recommends:     gstreamer1-plugins-good
Recommends:     gstreamer1-plugin-libav
Recommends:     pipewire-gstreamer
%endif

%description
Illuminant plays one lighting effect across everything that lights up: the
inside of the computer, mouse and keyboard, and WLED, Govee, Nanoleaf and
Philips Hue lights around the room. Effects can be videos, pictures and shaders
of your own, and profiles switch scenes for games, programs or times of day.
It brings its own copy of OpenRGB.

%prep
%autosetup -n %{name}-%{version} -a 1
mkdir -p .cargo
cat > .cargo/config.toml <<'CFG'
[source.crates-io]
replace-with = "vendored-sources"

[source.vendored-sources]
directory = "vendor"
CFG

%build
export RUSTFLAGS="%{?build_rustflags}"
cargo build --release --locked --offline
openrgb/compile.sh target/openrgb %{SOURCE2}

%install
./install.sh --prefix %{_prefix} --destdir %{buildroot}

%check
desktop-file-validate %{buildroot}%{_datadir}/applications/io.github.nykouu.Illuminant.desktop
%{buildroot}%{_bindir}/illuminant --version
%{buildroot}%{_bindir}/illuminant-cli --version

%post
# Lets the devices that are plugged in already follow the new rules.
modprobe i2c-dev 2>/dev/null || :
udevadm control --reload 2>/dev/null || :
udevadm trigger 2>/dev/null || :

%files
%license LICENSE
%doc README.md
%{_bindir}/illuminant
%{_bindir}/illuminant-cli
%dir %{_prefix}/lib/illuminant
%{_prefix}/lib/illuminant/openrgb
%license %{_prefix}/lib/illuminant/openrgb.LICENSE
%{_prefix}/lib/udev/rules.d/60-illuminant.rules
%{_prefix}/lib/modules-load.d/illuminant.conf
%{_datadir}/applications/io.github.nykouu.Illuminant.desktop
%{_datadir}/metainfo/io.github.nykouu.Illuminant.metainfo.xml
%{_datadir}/icons/hicolor/*/apps/io.github.nykouu.Illuminant.*

%changelog
* Sun Dec 27 2026 nykouu <nykouu@users.noreply.github.com> - 0.3.0-1
- Lights in Steam's Game Mode, with the Screen effect

* Fri Dec 25 2026 nykouu <nykouu@users.noreply.github.com> - 0.2.0-1
- First public release: effects, screen and music lights, network lights, games and Home Assistant

* Fri Dec 25 2026 nykouu <nykouu@users.noreply.github.com> - 0.1.0-1
- First release

* Thu Dec 24 2026 nykouu <nykouu@users.noreply.github.com> - 0.0.1-1
- First version
