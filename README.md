# Illuminant

One lighting effect across all your RGB devices. Built on
[OpenRGB](https://openrgb.org), with a GTK 4 and libadwaita interface.

Early version: Effects (including your own videos, pictures and shaders),
Screen and music effects, Layout, Devices, network lights, Scenes, profiles,
games, Home Assistant and the tray icon work.

## Install

Each release on https://github.com/nykouu/illuminant/releases has packages for
Arch, Debian and Ubuntu, Fedora, openSUSE, a Flatpak and an AppImage. All of
them bring OpenRGB along.

The native packages also set up access to the lighting devices in your
computer. The Flatpak and the AppImage ask for your password once, on the first
start, to do that.

The Flatpak takes over the settings of an Illuminant or OpenRGB outside of
Flatpak. It can run commands on the system, which it uses for the password
prompt and to notice running games and programs that a sandbox can't see.

### From the source code

Needs Rust, GTK 4.12, libadwaita 1.5, OpenSSL and GStreamer 1.20 with its base
libraries. For videos also GStreamer's good and libav plugins, or `ffmpeg`.

```bash
openrgb/build.sh                      # Illuminant's OpenRGB, to ~/.local/lib/illuminant
scripts/install-local.sh              # the app, to ~/.local
scripts/install-local.sh --remove
cargo run --release -p illuminant     # or run it from here
packaging/flatpak/build.sh            # or build and install the Flatpak
```

[`packaging/README.md`](packaging/README.md) says how the packages are made and
released.

`illuminant --background` starts the lights without a window. Settings are in
`~/.config/illuminant/settings.json`.

## OpenRGB

`openrgb/` builds OpenRGB 1.1 as a plain server, without its windows and Qt.
`illuminant.patch` changes two things:

- Lian Li Uni Hub SL Infinity: shorter packets, and only for what changed. The
  Fast Updates switch on the hub's page goes back to the original behaviour
- Frames that arrive while a device's queue falls asleep are no longer held up

Illuminant uses its own copy if there is one, otherwise the installed OpenRGB.
OpenRGB is started in the background when it isn't running, and stopped again
on quit. An OpenRGB that is already open is used as it is, so its SDK server
has to be on. Preferences has a switch for this.

## Network lights

Under Devices. They don't go through OpenRGB.

| | How it connects | Updates |
|---|---|---|
| WLED | DDP. Strips and matrices | 40 a second |
| Govee | LAN Control, to be switched on in the Govee app. Single segments on models that support it | 25, or 8 without segments |
| Nanoleaf | After holding the power button. Panels keep their real places | 10 |
| Philips Hue | After pressing the bridge's button. Entertainment areas, or all lights one by one | 25, or 10 lights a second |

All of them go back to what they showed before when Illuminant quits. Keys for
Nanoleaf and Hue are in the settings file, which only you can read.

## Screen

The lights take on the colors of your screen. Speed says how quickly they
follow. How Illuminant sees the screen depends on the desktop:

- pleamar, Hyprland, Sway and others with `wlr-screencopy`: directly, without
  asking. With several monitors, choose one in the sidebar
- GNOME, KDE and the rest: through the desktop's screen sharing, which asks
  once and then remembers. It shows its sharing indicator meanwhile. Needs
  GStreamer's PipeWire plugin, which the Flatpak and AppImage have

Only a 48 by 36 pixel version of the picture is kept, in memory, and nothing is
saved or sent anywhere except as colors to your lights. Nothing is looked at
while another effect plays or the lights are off.

## Music

Spectrum, Beat, Echo and Level follow what your computer plays, at any volume.
They listen to the speakers' output, never to a microphone, and only while one
of them plays. PipeWire and PulseAudio both work.

## One effect per device

**Change** at the top of the sidebar picks a device, or a single fan if the fans
are separated on the Layout page. An effect, colors or brightness chosen then
belong to it alone, until **Follow the Other Devices**. Scenes remember it.

## Accent color

The marked circle under Colors uses your desktop's accent color and changes
along with it. It asks the way that works on every desktop (the XDG settings
portal). Where nothing answers, it looks at GNOME's setting, KDE's `kdeglobals`,
`accent_bg_color` in your own `gtk.css`, and the GTK theme.

## Games

Under Scenes. While you are in a match, all lights show it: your health in your
team's color, turning red when it gets low, hits, kills, flashbangs, fire and
the bomb in Counter-Strike 2, and health, mana, hits and kills in Dota 2.
Switching a game on puts a small file into its settings folder, which makes it
report to Illuminant on your computer (Valve's Game State Integration). Nothing
reads or changes the game itself.

- Counter-Strike 2: restart it afterwards
- Dota 2: also add `-gamestateintegration` to its launch options on Steam

## Home Assistant

In the Preferences. Illuminant shows up as a light with brightness, color, and
your scenes and all effects as its effects. This needs Home Assistant's MQTT
integration and a broker, like its Mosquitto add-on. Enter the broker's address
and, usually, the name and password of a Home Assistant user.

## Custom effects

Use the Custom tile on the Effects page, or drop files onto the page.

- Videos and pictures are cropped to fill the canvas and stored as tiny films
  (48 by 36 pixels, up to 3 minutes), so the original can move or go away
- Shaders can be Shadertoy's single-pass kind (`mainImage`) or plain GLSL with
  `time`/`u_time` and `resolution`/`u_resolution`. All `iChannel` inputs are
  noise. `uniform vec3 iColors[3]` is there already and holds the colors picked
  in the app

They are kept in `~/.local/share/illuminant/effects`.

## Profiles

Under Scenes. A profile turns on a scene, or the lights off, while a game or
program runs or at a time of day, then goes back to the lighting from before.
Anything changed by hand in the meantime stays. Games and programs go before
times, otherwise the first profile in the list wins.

Programs are found in `/proc`, every 3 seconds and only while a profile needs
it. "Any game" means started by Steam, Heroic, Lutris or Prism Launcher.

## A device updates slowly

`illuminant-cli timing DEVICE` measures how long one update takes, with
`illuminant-cli list` for the device numbers. Close Illuminant first, but have
an OpenRGB server running (`~/.local/lib/illuminant/openrgb --server`).

## Layout of the code

- `crates/client`: OpenRGB SDK client (protocol 6), with hotplug and acknowledgements
- `crates/engine`: effects, device shapes, per-device pacing, settings. No GTK
- `crates/network`: WLED, Govee, Nanoleaf, Hue and MQTT. No GTK
- `crates/app`: the app
- `crates/cli`: `illuminant-cli`, for testing effects and mapping LEDs
- `openrgb`: what turns OpenRGB into the copy Illuminant brings along
- `packaging`: packages and releases

Effects are streamed and never saved to a device's memory. Devices without a
"Direct" or "Custom" per-LED mode are skipped. On quit, the lighting from
before comes back. Before the computer sleeps the lights go off, as memory and some
other devices stay powered, and they go on again when it wakes up.

```bash
cargo test --workspace
cargo test -p illuminant-engine -- --ignored   # changes the lights for a moment
```
