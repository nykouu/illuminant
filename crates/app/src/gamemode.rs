//! Steam's Game Mode on SteamOS, Bazzite and others: gamescope shows nothing
//! but games there, and the desktop's autostart doesn't run. A service of the
//! session starts Illuminant instead, without a window.

use crate::host;
use crate::APP_ID;
use gtk::{gio, glib};
use std::path::PathBuf;

const UNIT: &str = "illuminant-game-mode.service";

/// Whether Illuminant runs in it right now.
pub fn is_here() -> bool {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    std::env::var_os("ILLUMINANT_GAME_MODE").is_some() || desktop.split(':').any(|d| d == "gamescope")
}

/// Whether this system has a Game Mode.
pub fn is_installed() -> bool {
    let root = if host::in_flatpak() { "/run/host" } else { "" };
    let sessions = std::fs::read_dir(format!("{root}/usr/share/wayland-sessions"));
    sessions.into_iter().flatten().flatten().any(|f| f.file_name().to_string_lossy().starts_with("gamescope"))
}

fn unit() -> PathBuf {
    glib::home_dir().join(".config/systemd/user").join(UNIT)
}
fn script() -> PathBuf {
    glib::home_dir().join(".local/share/illuminant/game-mode.sh")
}

/// The service also starts on desktops, where the script doesn't find a Game
/// Mode and gives up.
fn unit_text() -> String {
    format!(
        "# Written by Illuminant: Preferences, Start in Game Mode\n\
         [Unit]\nDescription=Illuminant in Game Mode\nPartOf=graphical-session.target\nAfter=graphical-session.target\n\n\
         [Service]\nExecStart=/bin/sh \"%h/.local/share/illuminant/game-mode.sh\"\n{}Restart=on-failure\nRestartSec=5\n\
         # Lets it put the lights back before its OpenRGB is closed\nKillMode=mixed\nTimeoutStopSec=8\n\n\
         [Install]\nWantedBy=graphical-session.target\n",
        // Otherwise only the sandbox around it is told.
        if host::in_flatpak() { format!("ExecStop=-/bin/sh -c 'gapplication action {APP_ID} quit; sleep 2'\n") } else { String::new() }
    )
}

/// The session keeps its display to itself, but Steam was told.
fn script_text(command: &str) -> String {
    format!(
        r#"#!/bin/sh
# Written by Illuminant: Preferences, Start in Game Mode
tries=0
while [ $tries -lt 60 ]; do
    for env in $(grep -lzx 'XDG_CURRENT_DESKTOP=gamescope' /proc/[0-9]*/environ 2>/dev/null); do
        grep -qz '^GAMESCOPE_WAYLAND_DISPLAY=' "$env" 2>/dev/null || continue
        display=$(tr '\0' '\n' < "$env" 2>/dev/null | sed -n 's/^DISPLAY=//p')
        [ -n "$display" ] || continue
        unset WAYLAND_DISPLAY XAUTHORITY
        export DISPLAY="$display" GDK_BACKEND=x11 ILLUMINANT_GAME_MODE=1
        exec {command} --background
    done
    tries=$((tries + 1))
    sleep 2
done
"#
    )
}

fn set(on: bool) -> Result<(), String> {
    let systemctl = |args: &[&str]| {
        let all: Vec<&std::ffi::OsStr> = ["--user"].iter().chain(args).map(|a| a.as_ref()).collect();
        host::succeeds("systemctl", &all)
    };
    if !on {
        systemctl(&["disable", UNIT]);
        host::set_file(&unit(), None)?;
        host::set_file(&script(), None)?;
        systemctl(&["daemon-reload"]);
        return Ok(());
    }
    let command = if host::in_flatpak() {
        format!("flatpak run --socket=x11 --nosocket=wayland --env=GDK_BACKEND=x11 --env=ILLUMINANT_GAME_MODE=1 {APP_ID}")
    } else {
        let exe = host::own_program().map_err(|e| e.to_string())?;
        format!("'{}'", exe.to_string_lossy().replace('\'', r"'\''"))
    };
    for (file, text) in [(script(), script_text(&command)), (unit(), unit_text())] {
        let folder = file.parent().map(|f| f.as_os_str().to_os_string()).unwrap_or_default();
        host::succeeds("mkdir", &["-p".as_ref(), &folder]);
        host::set_file(&file, Some(text.as_bytes()))?;
    }
    if !(systemctl(&["daemon-reload"]) && systemctl(&["enable", UNIT])) {
        let _ = set(false);
        return Err("systemd didn’t accept it".into());
    }
    Ok(())
}

/// The switch in Preferences.
pub fn row() -> adw::SwitchRow {
    let words = "Turns the lights on in Steam’s Game Mode too, with the same settings";
    let on = host::succeeds("test", &["-e".as_ref(), unit().as_os_str()]);
    let row = adw::SwitchRow::builder().title("Start in Game Mode").subtitle(words).active(on).build();
    crate::games::slow_switch(&row, |on| async move { gio::spawn_blocking(move || set(on)).await.unwrap_or(Err("something went wrong".into())) });
    row
}
