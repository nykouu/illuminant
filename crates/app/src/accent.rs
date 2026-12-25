//! The accent colour of whatever desktop this is.
//!
//! First comes the standard way, which GNOME, KDE, COSMIC, elementary and
//! others answer. After that, the places where desktops without it keep theirs.

use crate::host;
use crate::state::State;
use gtk::gio::prelude::*;
use gtk::{gio, glib};
use illuminant_client::Rgb;
use illuminant_engine::settings::set_accent;
use std::path::{Path, PathBuf};
use std::rc::Rc;

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const SETTINGS: &str = "org.freedesktop.portal.Settings";
const SPACE: &str = "org.freedesktop.appearance";
const KEY: &str = "accent-color";

pub fn follow(state: &Rc<State>) {
    let state = Rc::downgrade(state);
    glib::spawn_future_local(async move {
        let (tell, told) = async_channel::bounded::<()>(1);
        let bus = gio::bus_get_future(gio::BusType::Session).await.ok();
        // All of these only say that something changed. What it is now is
        // always looked up in the same order.
        let t = tell.clone();
        let _signal = bus.as_ref().map(|b| {
            b.subscribe_to_signal(Some(PORTAL), Some(SETTINGS), Some("SettingChanged"), Some(PATH), None, gio::DBusSignalFlags::NONE, move |_| {
                let _ = t.try_send(());
            })
        });
        let gnome = gnome();
        if let Some(g) = &gnome {
            let t = tell.clone();
            g.connect_changed(Some(KEY), move |_, _| {
                let _ = t.try_send(());
            });
        }
        let _files: Vec<_> = [kde_file()]
            .into_iter()
            .chain(styles().into_iter().take(2))
            .filter_map(|f| {
                let monitor = gio::File::for_path(f).monitor_file(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE).ok()?;
                let t = tell.clone();
                monitor.connect_changed(move |_, _, _, _| {
                    let _ = t.try_send(());
                });
                Some(monitor)
            })
            .collect();
        loop {
            let found = match &bus {
                Some(b) => standard(b).await,
                None => None,
            };
            let found = found.or_else(|| {
                let kde = || std::fs::read_to_string(kde_file()).ok().and_then(|t| from_kde(&t));
                let name = || from_gnome(&gnome.as_ref()?.user_value(KEY)?.get::<String>()?);
                let style = || styles().iter().find_map(|f| from_css(&std::fs::read_to_string(f).ok()?));
                // Settings of another desktop may be left over.
                let is_kde = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.to_uppercase().contains("KDE"));
                if is_kde { kde().or_else(name) } else { name().or_else(kde) }.or_else(style)
            });
            let Some(state) = state.upgrade() else { return };
            if found.is_some_and(set_accent) {
                state.recolor();
            }
            drop(state);
            if told.recv().await.is_err() {
                return;
            }
            // Changes come in bursts.
            glib::timeout_future(std::time::Duration::from_millis(100)).await;
        }
    });
}

async fn standard(bus: &gio::DBusConnection) -> Option<Rgb> {
    // "Read" is the older one, which wraps its answer once more.
    for method in ["ReadOne", "Read"] {
        let call = bus.call_future(Some(PORTAL), PATH, SETTINGS, method, Some(&(SPACE, KEY).to_variant()), None, gio::DBusCallFlags::NONE, 5000);
        if let Ok(answer) = call.await {
            return from_variant(answer.child_value(0));
        }
    }
    None
}

fn from_variant(mut v: glib::Variant) -> Option<Rgb> {
    while let Some(inner) = v.as_variant() {
        v = inner;
    }
    let (r, g, b) = v.get::<(f64, f64, f64)>()?;
    // Anything out of range means that there is none.
    let inside = [r, g, b].iter().all(|c| (0.0..=1.0).contains(c));
    let byte = |c: f64| (c * 255.0).round() as u8;
    inside.then(|| Rgb(byte(r), byte(g), byte(b)))
}

/// GNOME's own setting, which other shells use as well. A sandbox has its own.
fn gnome() -> Option<gio::Settings> {
    const ID: &str = "org.gnome.desktop.interface";
    let schema = gio::SettingsSchemaSource::default()?.lookup(ID, true)?;
    (!host::in_flatpak() && schema.has_key(KEY)).then(|| gio::Settings::new(ID))
}

fn from_gnome(name: &str) -> Option<Rgb> {
    hex(match name {
        "blue" => "3584e4",
        "teal" => "2190a4",
        "green" => "3a944a",
        "yellow" => "c88800",
        "orange" => "ed5b00",
        "red" => "e62d42",
        "pink" => "d56199",
        "purple" => "9141ac",
        "slate" => "6f8396",
        _ => return None,
    })
}

fn config() -> PathBuf {
    // Not the app's own folder in a Flatpak, which has none of this.
    if host::in_flatpak() {
        glib::home_dir().join(".config")
    } else {
        glib::user_config_dir()
    }
}

fn kde_file() -> PathBuf {
    config().join("kdeglobals")
}

fn from_kde(text: &str) -> Option<Rgb> {
    let value = |section: &str, key: &str| {
        let mut inside = false;
        text.lines().find_map(|l| {
            if l.starts_with('[') {
                inside = l.trim() == section;
            }
            let (k, v) = l.split_once('=')?;
            (inside && k.trim() == key).then(|| v.trim().to_string())
        })
    };
    let found = value("[General]", "AccentColor").or_else(|| value("[Colors:Selection]", "BackgroundNormal"))?;
    let mut parts = found.split(',').map(|p| p.trim().parse::<u8>());
    Some(Rgb(parts.next()?.ok()?, parts.next()?.ok()?, parts.next()?.ok()?))
}

/// The user's own GTK styles, which colour tools write to, and then the theme.
fn styles() -> Vec<PathBuf> {
    let mut all = vec![config().join("gtk-4.0/gtk.css"), config().join("gtk-3.0/gtk.css")];
    let theme = gtk::Settings::default().and_then(|s| s.gtk_theme_name()).unwrap_or_default();
    if !theme.is_empty() && !theme.contains('/') {
        for dir in [glib::home_dir().join(".themes"), glib::user_data_dir().join("themes"), "/usr/share/themes".into()] {
            all.extend(["gtk-4.0/gtk.css", "gtk-3.0/gtk.css"].map(|f| Path::new(&dir).join(&theme).join(f)));
        }
    }
    all
}

fn from_css(text: &str) -> Option<Rgb> {
    ["accent_bg_color", "accent_color", "theme_selected_bg_color"].iter().find_map(|name| {
        text.split("@define-color").skip(1).find_map(|d| hex(d.trim_start().strip_prefix(name)?.split(';').next()?.trim().strip_prefix('#')?))
    })
}

fn hex(text: &str) -> Option<Rgb> {
    let v = u32::from_str_radix(text, 16).ok()?;
    match text.len() {
        6 => Some(Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)),
        3 => Some(Rgb((v >> 8 & 15) as u8 * 17, (v >> 4 & 15) as u8 * 17, (v & 15) as u8 * 17)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_desktops_say() {
        let answer = (1.0, 0.5, 0.0).to_variant();
        assert_eq!(from_variant(answer.clone()), Some(Rgb(255, 128, 0)));
        assert_eq!(from_variant(answer.to_variant().to_variant()), Some(Rgb(255, 128, 0)));
        assert_eq!(from_variant((-1.0, -1.0, -1.0).to_variant()), None);
        assert_eq!(from_gnome("teal"), Some(Rgb(0x21, 0x90, 0xa4)));
        let kde = "[Colors:Selection]\nBackgroundNormal=1,2,3\n\n[General]\nColorScheme=x\nAccentColor=61,174,233\n";
        assert_eq!(from_kde(kde), Some(Rgb(61, 174, 233)));
        assert_eq!(from_kde(&kde.replace("Accent", "Other")), Some(Rgb(1, 2, 3)));
        assert_eq!(from_kde("[Other]\nAccentColor=1,1,1"), None);
        assert_eq!(from_css("a{}\n@define-color window_bg #111111;\n@define-color accent_bg_color #ABCDEF;"), Some(Rgb(0xab, 0xcd, 0xef)));
        assert_eq!(from_css("@define-color accent_bg_color @blue_3;"), None);
    }
}
