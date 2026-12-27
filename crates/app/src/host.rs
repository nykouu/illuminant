//! What reaches beyond the app: the system around a Flatpak, and permission
//! to use the lighting devices.

use crate::state::own_openrgb;
use gtk::{gio, glib};
use illuminant_engine::installed::{registry, Entry};
use illuminant_engine::programs::{self, Program};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const RULES: &str = "/etc/udev/rules.d/60-illuminant.rules";
/// Where the packages for Arch, Debian, Fedora and openSUSE put theirs.
const PACKAGED: &str = "/usr/lib/udev/rules.d/60-illuminant.rules";
const MODULES: &str = "/etc/modules-load.d/illuminant.conf";

pub fn in_flatpak() -> bool {
    Path::new("/.flatpak-info").exists()
}

/// A command on the system itself, even from inside a Flatpak.
fn command(program: &str) -> Command {
    if !in_flatpak() {
        return Command::new(program);
    }
    let mut c = Command::new("flatpak-spawn");
    c.args(["--host", program]);
    c
}

fn quiet(mut c: Command) -> Option<Output> {
    c.stdin(Stdio::null()).stderr(Stdio::null()).output().ok().filter(|o| o.status.success())
}

/// All programs of this user. Slow enough to keep off the main thread.
pub fn running() -> Vec<Program> {
    if !in_flatpak() {
        return programs::running();
    }
    // The sandbox has a process list of its own.
    let mut c = command("sh");
    c.args(["-c", programs::PS]);
    quiet(c).map_or(vec![], |o| programs::from_ps(&String::from_utf8_lossy(&o.stdout)))
}

/// Whether the system lets this user reach lighting devices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Ready,
    Missing,
    /// Set up by an earlier version, which knew fewer devices.
    Outdated,
}

fn rules() -> Option<Vec<u8>> {
    let mut c = Command::new(own_openrgb()?);
    c.arg("--print-udev-rules");
    quiet(c).map(|o| o.stdout).filter(|r| r.windows(7).any(|w| w == b"uaccess"))
}

/// Only known for our own OpenRGB: a package brings its own permissions.
pub fn access() -> Access {
    let Some(wanted) = rules() else { return Access::Ready };
    // Only what's missing counts, not the order or the comments.
    let lines = |t: &[u8]| -> HashSet<String> {
        String::from_utf8_lossy(t).lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty() && !l.starts_with('#')).collect()
    };
    let wanted = lines(&wanted);
    let mut outdated = false;
    for file in [PACKAGED, RULES] {
        let mut cat = command("cat");
        cat.arg(file);
        let Some(have) = quiet(cat) else { continue };
        if wanted.is_subset(&lines(&have.stdout)) {
            return Access::Ready;
        }
        outdated = true;
    }
    if outdated {
        return Access::Outdated;
    }
    let mut find = command("sh");
    find.args(["-c", "ls /etc/udev/rules.d/60-openrgb.rules || ls /usr/lib/udev/rules.d/60-openrgb.rules || ls /run/current-system"]);
    if quiet(find).is_some() {
        Access::Ready
    } else {
        Access::Missing
    }
}

/// Asks for the administrator password and then sets up access. The error is
/// `None` when somebody only closed the question.
pub fn allow_access() -> Result<(), Option<String>> {
    use std::io::Write;
    let rules = rules().ok_or(Some("OpenRGB didn’t list its devices".to_string()))?;
    let script = format!(
        "set -e; umask 022; mkdir -p /etc/udev/rules.d /etc/modules-load.d; cat > {RULES}; echo i2c-dev > {MODULES}; \
         modprobe i2c-dev || true; udevadm control --reload-rules; udevadm trigger"
    );
    let mut child = command("pkexec")
        .args(["/bin/sh", "-c", &script])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Some(format!("Couldn’t ask for permission: {e}")))?;
    // Without the pipe closing, `cat` would wait forever.
    let sent = child.stdin.take().map(|mut i| i.write_all(&rules));
    let done = child.wait_with_output().map_err(|e| Some(e.to_string()))?;
    match done.status.code() {
        Some(0) if matches!(sent, Some(Ok(()))) => Ok(()),
        Some(126) => Err(None),
        Some(127) => Err(Some("Permission was refused, or no password prompt is running".into())),
        _ => Err(Some(String::from_utf8_lossy(&done.stderr).lines().last().unwrap_or("Something went wrong").to_string())),
    }
}

/// What to type in a terminal to undo it. Nothing when a package set it up.
pub fn undo_access() -> Option<String> {
    let mut find = command("test");
    find.args(["-e", RULES]);
    quiet(find).map(|_| format!("sudo rm {RULES} {MODULES}"))
}

/// Writes a file on the system, or takes it away. The folder above it has to
/// be there already.
pub fn set_file(path: &Path, content: Option<&[u8]>) -> Result<(), String> {
    use std::io::Write;
    let mut c = command("sh");
    // Next to it first, so that it's never there by half.
    let write = "d=$(dirname \"$1\"); [ -d \"$(dirname \"$d\")\" ] && mkdir -p \"$d\" && cat > \"$1.new\" && mv -f \"$1.new\" \"$1\"";
    match content {
        Some(_) => c.args(["-c", write, "sh"]),
        None => c.args(["-c", "rm -f \"$1\"", "sh"]),
    };
    c.arg(path).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
    let mut child = c.spawn().map_err(|e| e.to_string())?;
    let sent = child.stdin.take().map(|mut i| i.write_all(content.unwrap_or_default()));
    let done = child.wait_with_output().map_err(|e| e.to_string())?;
    let written = content.is_none() || matches!(sent, Some(Ok(())));
    if done.status.success() && written {
        return Ok(());
    }
    Err(String::from_utf8_lossy(&done.stderr).lines().last().unwrap_or("its folder is missing").to_string())
}

/// The program to start later. An AppImage runs from a folder that is gone
/// after it quits.
pub fn own_program() -> std::io::Result<PathBuf> {
    match std::env::var_os("APPIMAGE") {
        Some(file) => Ok(PathBuf::from(file)),
        None => std::env::current_exe(),
    }
}

/// Runs a command on the system. False if it fails.
pub fn succeeds(program: &str, args: &[&std::ffi::OsStr]) -> bool {
    let mut c = command(program);
    c.args(args);
    quiet(c).is_some()
}

fn read_file(path: &Path) -> Option<Vec<u8>> {
    let mut c = command("cat");
    c.arg(path);
    quiet(c).map(|o| o.stdout)
}

fn is_folder(path: &Path) -> bool {
    let mut c = command("test");
    c.arg("-d").arg(path);
    quiet(c).is_some()
}

/// How our own files are recognized: they all have this in them.
const MARK: &[u8] = b"Illuminant stand-in";
const STEELSERIES: &str = "drive_c/ProgramData/SteelSeries/SteelSeries Engine 3";

/// Puts the stand-ins for the software of Razer, Logitech, SteelSeries and
/// Alienware into the Windows of a game, or takes them away. `address` is where
/// SteelSeries games find us.
pub fn set_kits(prefix: &Path, address: &str, on: bool) -> Result<(), String> {
    const RAZER: [&[u8]; 2] = [include_bytes!("../../../kits/bin/chroma64.dll"), include_bytes!("../../../kits/bin/chroma32.dll")];
    const LOGITECH: [&[u8]; 2] = [include_bytes!("../../../kits/bin/logitech64.dll"), include_bytes!("../../../kits/bin/logitech32.dll")];
    const ALIENWARE: [&[u8]; 2] = [include_bytes!("../../../kits/bin/alienfx64.dll"), include_bytes!("../../../kits/bin/alienfx32.dll")];
    let windows = prefix.join("drive_c/windows");
    let (main, small) = (windows.join("system32"), windows.join("syswow64"));
    let both = is_folder(&small);
    let mut files = if both {
        vec![
            (main.join("RzChromaSDK64.dll"), RAZER[0].to_vec()),
            (small.join("RzChromaSDK.dll"), RAZER[1].to_vec()),
            (main.join("LogitechLed.dll"), LOGITECH[0].to_vec()),
            (small.join("LogitechLed.dll"), LOGITECH[1].to_vec()),
            (main.join("LightFX.dll"), ALIENWARE[0].to_vec()),
            (small.join("LightFX.dll"), ALIENWARE[1].to_vec()),
        ]
    } else {
        vec![
            (main.join("RzChromaSDK.dll"), RAZER[1].to_vec()),
            (main.join("LogitechLed.dll"), LOGITECH[1].to_vec()),
            (main.join("LightFX.dll"), ALIENWARE[1].to_vec()),
        ]
    };
    let folder = prefix.join(STEELSERIES);
    let known = format!("{{\"address\": \"{address}\", \"from\": \"{}\"}}\n", String::from_utf8_lossy(MARK));
    files.push((folder.join("coreProps.json"), known.into_bytes()));
    if on && is_folder(&main) {
        let mut make = command("mkdir");
        make.arg("-p").arg(&folder);
        quiet(make).ok_or("a folder can’t be made there")?;
    }
    let done = put(prefix, Entry::Kits, both, files, on);
    if !on || done.is_err() {
        // Only goes if nothing else is in them.
        let mut remove = command("rmdir");
        remove.arg(&folder).arg(folder.parent().unwrap_or(&folder));
        quiet(remove);
    }
    done
}

/// The same for the service that reads racing simulators.
pub fn set_race(prefix: &Path, on: bool) -> Result<(), String> {
    let main = prefix.join("drive_c/windows/system32");
    if on && is_folder(&main) && !is_folder(&prefix.join("drive_c/windows/syswow64")) {
        return Err("its Windows is a 32-bit one".into());
    }
    put(prefix, Entry::Race, true, vec![(main.join("illuminant-race.exe"), include_bytes!("../../../kits/bin/race64.exe").to_vec())], on)
}

fn put(prefix: &Path, entry: Entry, both: bool, files: Vec<(PathBuf, Vec<u8>)>, on: bool) -> Result<(), String> {
    if !is_folder(&prefix.join("drive_c/windows/system32")) {
        return if on { Err("start the game once first".into()) } else { Ok(()) };
    }
    let ours = |b: &[u8]| b.windows(MARK.len()).any(|w| w == MARK);
    let taken = "other software for lighting is installed there";
    let mut change = vec![];
    for (path, file) in files {
        match read_file(&path) {
            Some(old) if !ours(&old) && on => return Err(taken.into()),
            Some(old) if ours(&old) && !on => change.push((path, None)),
            Some(old) if on && old != file => change.push((path, Some(file))),
            None if on => change.push((path, Some(file))),
            _ => (),
        }
    }
    let place = prefix.join("system.reg");
    let old = read_file(&place).and_then(|b| String::from_utf8(b).ok()).ok_or("its registry can’t be read")?;
    let new = registry(&old, entry, on, both).ok_or(taken)?;
    if new == old && change.is_empty() {
        return Ok(());
    }
    // Wine writes its registry back when it closes, over whatever is there.
    let mut busy = command("sh");
    busy.args(["-c", "ps -U \"$(id -u)\" -o comm= | grep -q '^wineserver'"]);
    if quiet(busy).is_some() {
        return Err("close all Windows games and their launchers first".into());
    }
    if new != old {
        set_file(&place, Some(new.as_bytes()))?;
    }
    for (path, file) in change {
        set_file(&path, file.as_deref())?;
    }
    Ok(())
}

/// Menu entries of the system, which a Flatpak has to read by itself.
pub struct MenuEntry {
    pub id: String,
    pub name: String,
    pub line: String,
    pub icon: Option<gio::Icon>,
}

pub fn menu_entries() -> Vec<MenuEntry> {
    let home = glib::home_dir().join(".local/share");
    let dirs = [
        home.clone(),
        home.join("flatpak/exports/share"),
        "/var/lib/flatpak/exports/share".into(),
        "/run/host/usr/local/share".into(),
        "/run/host/usr/share".into(),
    ];
    let mut all: Vec<MenuEntry> = vec![];
    for file in dirs.iter().filter_map(|d| std::fs::read_dir(d.join("applications")).ok()).flat_map(|d| d.flatten()) {
        let name = file.file_name().to_string_lossy().into_owned();
        let Some(id) = name.strip_suffix(".desktop") else { continue };
        // The first folder wins, even if it only hides the entry.
        if all.iter().any(|e| e.id == id) {
            continue;
        }
        let entry = menu_entry(id, &file.path());
        all.push(entry.unwrap_or(MenuEntry { id: id.into(), name: String::new(), line: String::new(), icon: None }));
    }
    all.retain(|e| !e.name.is_empty());
    all
}

fn menu_entry(id: &str, path: &Path) -> Option<MenuEntry> {
    const GROUP: &str = "Desktop Entry";
    let file = glib::KeyFile::new();
    file.load_from_file(path, glib::KeyFileFlags::NONE).ok()?;
    let is = |key: &str| file.boolean(GROUP, key).unwrap_or(false);
    if is("NoDisplay") || is("Hidden") || file.string(GROUP, "Type").ok()? != "Application" {
        return None;
    }
    let icon = file.string(GROUP, "Icon").ok().map(|i| -> gio::Icon {
        if i.starts_with('/') {
            gio::FileIcon::new(&gio::File::for_path(i)).into()
        } else {
            gio::ThemedIcon::new(&i).into()
        }
    });
    let name = file.locale_string(GROUP, "Name", None).ok()?.into();
    Some(MenuEntry { id: id.into(), name, line: file.string(GROUP, "Exec").ok()?.into(), icon })
}

/// The first start as a Flatpak takes over what an installed Illuminant and
/// OpenRGB remember, like the layout and the number of fans.
pub fn take_over_settings() {
    if !in_flatpak() {
        return;
    }
    let (home, config, data) = (glib::home_dir(), glib::user_config_dir(), glib::user_data_dir());
    for (from, to) in [
        (home.join(".config/illuminant"), config.join("illuminant")),
        (home.join(".config/OpenRGB"), config.join("OpenRGB")),
        (home.join(".local/share/illuminant/effects"), data.join("illuminant/effects")),
    ] {
        if !to.exists() && from != to {
            let _ = copy(&from, &to);
        }
    }
}

fn copy(from: &PathBuf, to: &PathBuf) -> std::io::Result<()> {
    let files = std::fs::read_dir(from)?;
    std::fs::create_dir_all(to)?;
    for f in files.flatten().filter(|f| f.file_type().is_ok_and(|t| t.is_file())) {
        std::fs::copy(f.path(), to.join(f.file_name()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sets_and_removes_kits() {
        let prefix = std::env::temp_dir().join(format!("illuminant-kits-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&prefix);
        assert!(set_kits(&prefix, "x:1", true).is_err() && set_kits(&prefix, "x:1", false).is_ok());
        let windows = prefix.join("drive_c/windows");
        let count = || ["system32", "syswow64"].iter().map(|d| std::fs::read_dir(windows.join(d)).unwrap().count()).sum::<usize>();
        for d in ["system32", "syswow64"] {
            std::fs::create_dir_all(windows.join(d)).unwrap();
        }
        let old = "WINE REGISTRY Version 2\n\n#arch=win64\n\n[Software\\\\A] 1\n@=\"x\"\n";
        std::fs::write(prefix.join("system.reg"), old).unwrap();
        // (Somebody may be running Wine while this is tested.)
        if set_kits(&prefix, "x:1", true).is_ok() {
            assert_eq!(count(), 6);
            assert!(prefix.join(STEELSERIES).join("coreProps.json").is_file());
            set_race(&prefix, true).unwrap();
            assert_eq!(count(), 7);
            set_race(&prefix, false).unwrap();
            set_kits(&prefix, "x:1", true).unwrap();
            set_kits(&prefix, "x:1", false).unwrap();
            assert_eq!(count(), 0);
            assert!(!prefix.join("drive_c/ProgramData/SteelSeries").exists());
            assert_eq!(std::fs::read_to_string(prefix.join("system.reg")).unwrap().trim_end(), old.trim_end());
            // Razer's own file stays, and nothing else changes.
            std::fs::write(windows.join("system32/RzChromaSDK64.dll"), "Razer").unwrap();
            assert!(set_kits(&prefix, "x:1", true).is_err() && set_kits(&prefix, "x:1", false).is_ok());
            assert_eq!(count(), 1);
        }
        std::fs::remove_dir_all(&prefix).unwrap();
    }
}
