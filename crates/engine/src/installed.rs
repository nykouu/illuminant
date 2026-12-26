//! Installed games: where they are, what lighting they were made for, and
//! where Wine or Proton keeps a Windows for them.

use crate::programs;
use memchr::memmem::Finder;
use serde_json::Value;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub name: String,
    pub folder: PathBuf,
    /// The folder with `drive_c`. Nothing for games that run without Wine, or
    /// have never been started.
    pub prefix: Option<PathBuf>,
}

/// Games from Steam and Heroic.
pub fn games(home: &Path) -> Vec<Installed> {
    let mut all: Vec<Installed> = programs::steam_installed(home)
        .into_iter()
        .map(|(name, folder, prefix)| Installed { name, folder, prefix: Some(prefix).filter(|p| p.join("drive_c").is_dir()) })
        .collect();
    for heroic in [".config/heroic", ".var/app/com.heroicgameslauncher.hgl/config/heroic"].map(|h| home.join(h)) {
        all.extend(from_heroic(&heroic));
    }
    all.retain(|g| g.folder.is_dir());
    all.sort_by_key(|g| g.name.to_lowercase());
    all.dedup_by(|a, b| a.folder == b.folder);
    all
}

fn read_json(path: PathBuf) -> Value {
    fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null)
}

fn from_heroic(heroic: &Path) -> Vec<Installed> {
    let epic = read_json(heroic.join("legendaryConfig/legendary/installed.json"));
    let gog = read_json(heroic.join("gog_store/installed.json"));
    let epic = epic.as_object().into_iter().flatten().map(|(id, g)| (id.as_str(), g));
    let gog = gog["installed"].as_array().into_iter().flatten().filter_map(|g| Some((g["appName"].as_str()?, g)));
    epic.chain(gog)
        .filter_map(|(id, g)| {
            let folder = PathBuf::from(g["install_path"].as_str()?);
            let name = g["title"].as_str().map(String::from).or(folder.file_name().map(|n| n.to_string_lossy().into_owned()))?;
            let config = read_json(heroic.join("GamesConfig").join(format!("{id}.json")));
            let prefix = config[id]["winePrefix"].as_str().map(PathBuf::from);
            // Proton puts one more folder in between.
            let prefix = prefix.and_then(|p| [p.join("pfx"), p].into_iter().find(|p| p.join("drive_c").is_dir()));
            Some(Installed { name, folder, prefix })
        })
        .collect()
}

/// Lighting that a game was made for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Made {
    pub razer: bool,
    /// Only accepts a file that Razer signed.
    pub razer_signed: bool,
    /// Talks to Razer's web interface: works without a file.
    pub razer_web: bool,
    pub logitech: bool,
    /// Something that watches out for changed files, because of cheaters.
    pub guarded: bool,
}

impl Made {
    pub fn any(&self) -> bool {
        self.razer || self.razer_signed || self.razer_web || self.logitech
    }
}

const GUARDS: [&str; 7] = ["anticheat", "anti-cheat", "battleye", "gameguard", "punkbuster", "xigncode", "start_protected_game"];

/// Looks through a game's programs. Reads a lot: keep it off the main thread.
pub fn look_into(folder: &Path) -> Made {
    let mut made = Made::default();
    let wide = |s: &str| s.bytes().flat_map(|b| [b, 0]).collect::<Vec<u8>>();
    let find = |s: &str| [Finder::new(s.as_bytes()).into_owned(), Finder::new(&wide(s)).into_owned()];
    let id = "a6519e67-7632-4375-afdf-caa889744403";
    let words = [find("RzChromaSDK"), find("RzChromatic"), find("/razer/chromasdk"), find(id), find(&id.to_uppercase()), find("WinVerifyTrust")];
    let mut left = 6000;
    let mut folders = vec![(folder.to_path_buf(), 0)];
    while let Some((dir, depth)) = folders.pop() {
        for file in fs::read_dir(dir).into_iter().flatten().flatten() {
            let (path, name) = (file.path(), file.file_name().to_string_lossy().to_lowercase());
            made.guarded |= GUARDS.iter().any(|g| name.contains(g));
            // (Links aren't followed, so this ends.)
            let Ok(kind) = file.file_type() else { continue };
            if kind.is_dir() && depth < 9 {
                folders.push((path, depth + 1));
                continue;
            }
            let program = name.ends_with(".exe") || name.ends_with(".dll") || name == "global-metadata.dat";
            if !kind.is_file() || !program || left == 0 {
                continue;
            }
            left -= 1;
            let has = search(&path, &words).unwrap_or_default();
            // Razer's own helper from 2022 on checks who signed the file.
            let checks = has[1] || (has[0] && has[5] && name.starts_with("cchromaeditor"));
            made.razer_signed |= checks;
            made.razer |= has[0] && !checks;
            made.razer_web |= has[2];
            made.logitech |= has[3] || has[4];
        }
    }
    made.razer_signed &= !made.razer;
    made
}

fn search<const N: usize>(path: &Path, words: &[[Finder; 2]; N]) -> std::io::Result<[bool; 6]> {
    const OVERLAP: usize = 128;
    let mut file = fs::File::open(path)?;
    let mut found = [false; 6];
    let mut buffer = vec![0u8; 1 << 20];
    let mut have = 0;
    loop {
        let n = file.read(&mut buffer[have..])?;
        if n == 0 {
            return Ok(found);
        }
        let end = have + n;
        for (f, w) in found.iter_mut().zip(words) {
            *f = *f || w.iter().any(|w| w.find(&buffer[..end]).is_some());
        }
        // A word may lie across two pieces.
        have = end.min(OVERLAP);
        buffer.copy_within(end - have..end, 0);
    }
}

/// One entry in the registry of Wine: its path, and lines as Wine writes them.
pub struct Key {
    pub path: &'static str,
    pub lines: &'static str,
}

const LOGITECH: Key = Key {
    path: "CLSID\\\\{a6519e67-7632-4375-afdf-caa889744403}\\\\ServerBinary",
    // A 32-bit program finds its own version there.
    lines: "@=\"C:\\\\windows\\\\system32\\\\LogitechLed.dll\"\n",
};
const RAZER: Key = Key {
    path: "Razer Chroma SDK",
    lines: "\"Enable\"=dword:00000001\n\"Illuminant\"=dword:00000001\n\"MajorVersion\"=dword:00000003\n\"MinorVersion\"=dword:00000000\n\"RevisionNumber\"=dword:00000000\n",
};

/// `system.reg` with these two set or taken away. None if it isn't one, or if
/// software from Razer or Logitech is there already.
pub fn registry(text: &str, razer: bool, logitech: bool, both: bool) -> Option<String> {
    if !text.starts_with("WINE REGISTRY") {
        return None;
    }
    let mut out = text.to_string();
    for (key, on, class) in [(LOGITECH, logitech, true), (RAZER, razer, false)] {
        let paths: Vec<String> = [Some(""), both.then_some("Wow6432Node\\\\")]
            .into_iter()
            .flatten()
            .map(|w| if class { format!("[Software\\\\Classes\\\\{w}{}]", key.path) } else { format!("[Software\\\\{w}{}]", key.path) })
            .collect();
        for path in paths {
            if let Some((start, end)) = section(&out, &path) {
                let old = &out[start..end];
                if !old.contains("LogitechLed.dll\"") && !old.contains("\"Illuminant\"") || old.contains("Program Files") {
                    if on {
                        return None;
                    }
                    continue;
                }
                out.replace_range(start..end, "");
            }
            if on {
                let gap = if out.ends_with("\n\n") { "" } else { "\n" };
                out += &format!("{gap}{path} 1700000000\n{}\n", key.lines);
            }
        }
    }
    Some(out)
}

/// From its header to the next one.
fn section(text: &str, header: &str) -> Option<(usize, usize)> {
    // Names are the same in capitals and small letters.
    let (lower, header) = (text.to_ascii_lowercase(), header.to_ascii_lowercase());
    let start = lower.find(&format!("\n{header}"))? + 1;
    let end = lower[start..].find("\n[").map_or(text.len(), |n| start + n + 1);
    Some((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_games_were_made_for() {
        let dir = std::env::temp_dir().join(format!("illuminant-made-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("bin/x64")).unwrap();
        let put = |name: &str, words: &[u8]| {
            // Across the border between two pieces
            let mut b = vec![7u8; (1 << 20) - 5];
            b.extend(words);
            fs::write(dir.join(name), b).unwrap();
        };
        assert!(!look_into(&dir).any());
        put("readme.txt", b"RzChromaSDK64.dll");
        assert!(!look_into(&dir).any());
        put("bin/x64/Game.exe", &"RzChromaSDK64.dll".bytes().flat_map(|b| [b, 0]).collect::<Vec<_>>());
        assert_eq!(look_into(&dir), Made { razer: true, ..Made::default() });
        put("bin/x64/Game.exe", b"{a6519e67-7632-4375-afdf-caa889744403}");
        put("CChromaEditorLibrary64.dll", b"RzChromaSDK64.dll WinVerifyTrust");
        fs::create_dir(dir.join("EasyAntiCheat")).unwrap();
        assert_eq!(look_into(&dir), Made { razer_signed: true, logitech: true, guarded: true, ..Made::default() });
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn changes_the_registry_and_back() {
        let old = "WINE REGISTRY Version 2\n;; All keys relative to REGISTRY\\\\Machine\n\n#arch=win64\n\n[Software\\\\A] 1\n#time=1\n@=\"x\"\n\n[Software\\\\Z] 2\n\"b\"=\"[c]\"\n";
        let new = registry(old, true, true, true).unwrap();
        assert_eq!(new.matches("LogitechLed.dll").count(), 2);
        assert!(new.contains("\n[Software\\\\Classes\\\\Wow6432Node\\\\CLSID\\\\{a6519e67-7632-4375-afdf-caa889744403}\\\\ServerBinary] "));
        assert_eq!(registry(&new, true, true, true).unwrap(), new, "twice is the same as once");
        assert_eq!(registry(&new, false, false, true).unwrap().trim_end(), old.trim_end());
        // Wine sorts it and writes times.
        let sorted = old.replace(
            "[Software\\\\Z]",
            "[Software\\\\razer chroma sdk] 5\n#time=1d\n\"Enable\"=dword:00000001\n\"Illuminant\"=dword:00000001\n\n[Software\\\\Z]",
        );
        assert_eq!(registry(&sorted, false, false, true).unwrap(), old);
        let real = format!("{old}\n[Software\\\\Razer Chroma SDK] 5\n\"Enable\"=dword:00000001\n");
        assert!(registry(&real, true, false, false).is_none(), "Razer's own software stays");
        assert_eq!(registry(&real, false, false, false).unwrap(), real);
        assert!(registry("", true, true, true).is_none());
    }

    #[test]
    fn reads_heroic() {
        let dir = std::env::temp_dir().join(format!("illuminant-heroic-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (heroic, game, prefix) = (dir.join(".config/heroic"), dir.join("RL"), dir.join("Prefix"));
        for d in [heroic.join("legendaryConfig/legendary"), heroic.join("GamesConfig"), game.clone(), prefix.join("pfx/drive_c")] {
            fs::create_dir_all(d).unwrap();
        }
        let list = serde_json::json!({"Sugar": {"title": "Rocket League®", "install_path": game}});
        fs::write(heroic.join("legendaryConfig/legendary/installed.json"), list.to_string()).unwrap();
        let config = serde_json::json!({"Sugar": {"winePrefix": prefix}, "version": "v0"});
        fs::write(heroic.join("GamesConfig/Sugar.json"), config.to_string()).unwrap();
        assert_eq!(games(&dir), [Installed { name: "Rocket League®".into(), folder: game, prefix: Some(prefix.join("pfx")) }]);
        fs::remove_dir_all(&dir).unwrap();
    }
}
