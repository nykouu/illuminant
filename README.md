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

### Game Mode

On systems with Steam's Game Mode, Preferences has "Start in Game Mode". It adds
a service for your user that starts the lights with the session, without a
window. Set everything up in desktop mode; Game Mode uses the same settings.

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
- Steam's Game Mode on SteamOS, Bazzite and others: from gamescope's own video
  stream, without asking. Steam's recording and Remote Play use the same stream.
  If Illuminant is there first, they get the screen's full size. New, and not
  yet tried on such a system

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

Under Scenes, Games. While you play, all lights show what happens to you, and
then go back to what they did before. Everything stays on your computer.

| Game | The lights show | To do in the game |
| --- | --- | --- |
| Counter-Strike 2 | Health, hits, kills, flashbangs, fire, the bomb | Restart it |
| Dota 2 | Health, mana, hits, kills | Launch option `-gamestateintegration` |
| Team Fortress 2 | Kills, critical hits, deaths | Launch option `-condebug` |
| Rocket League | Goals, demolitions, last seconds, who is ahead | Restart it |
| Minecraft | Health, damage | Install the mod [HP Output](https://modrinth.com/mod/mc_mod-hp-output) |
| Forza Horizon and Motorsport | Revs, when to change gears | Data Out to `127.0.0.1`, port `27655` |
| F1 23 to 25 | Revs, when to change gears, flags | UDP Telemetry on, port `20777` |
| BeamNG.drive | Revs, indicators | OutGauge to `127.0.0.1`, port `4444` |
| DiRT Rally 1 and 2, DiRT 4 | Revs, when to change gears | Restart it |
| Assetto Corsa, Competizione, EVO and Rally, Le Mans Ultimate, Automobilista 2, Project CARS 2, RaceRoom | Revs, when to change gears, flags | Restart it |
| Euro and American Truck Simulator | Brake lights, indicators, driving too fast | Accept the SDK message |
| Elite Dangerous | Shields, danger, heat, jumps, docking | |
| War Thunder | Throttle, tight turns, the tank's crew | |
| osu! | Health, combos, misses | Run [tosu](https://github.com/tosuapp/tosu) alongside |

Counter-Strike 2, Dota 2 and Rocket League get a small settings file, DiRT a
changed line in its own, and the truck simulators a plugin (`kits/truck.c`),
when you switch them on. The racing simulators share what the car does only with
Windows programs, so they get a small service (`kits/race.c`) that Proton starts
along with the game. It passes that on and doesn't touch the game. EVO shares no
flags with it, and in Project CARS 2 and Automobilista 2 "Shared Memory" has to be
on in the system settings. The rest only needs listening. Rocket League tells others how much boost you have only
while you are watching, so that isn't shown.

### Lighting brands

Many Windows games come with lighting for Razer Chroma, Logitech, SteelSeries
GameSense or Alienware's AlienFX. "Look for Games" goes through your games from
Steam and Heroic and lists the ones that do. Switching one on puts stand-ins for
the brands' software into the Windows that Proton keeps for that game; switching
it off takes them away again. Keyboard effects are spread over your other lights.

- Only use it for games you play alone. Games that come with protection against
  cheating are left out, but Illuminant can't know about all of them.
- Newer Chroma games only accept a library signed by Razer, so they don't work.
- "Chroma Without Files" is for games that reach Razer's software through its
  local web interface.
- Corsair iCUE isn't supported: its games mostly send names of events, not colors.

The stand-ins are in `kits`, written from the public interfaces, and built by
`kits/build.sh`. CI checks that the files in `kits/bin` match their source.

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
