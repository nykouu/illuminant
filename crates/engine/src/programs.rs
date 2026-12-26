//! What is running right now, and which games Steam has installed.

use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::{fs, io};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Program {
    /// Everything it might be known as, in lower case. The best one is first.
    pub names: Vec<String>,
    /// The name as written.
    pub title: String,
    pub cgroup: String,
    /// Set on the process that Steam keeps for as long as a game runs.
    pub steam: Option<u32>,
    pub game: bool,
}

impl Program {
    /// Desktops name the control group of an app after its desktop file.
    pub fn belongs_to(&self, desktop: &str) -> bool {
        let id = desktop.replace('-', "\\x2d");
        let unit = self.cgroup.trim_end().rsplit('/').find(|u| u.starts_with("app-")).unwrap_or("");
        [format!("-{id}-"), format!("-{id}@"), format!("-{id}.")].iter().any(|i| unit.contains(i))
    }
}

/// Programs that run other programs: the first argument says more.
const RUNNERS: [&str; 9] = ["bash", "sh", "zsh", "python", "python3", "node", "perl", "env", "electron"];

fn base(path: &str) -> &str {
    // Windows games keep their Windows path.
    path.trim_end_matches(" (deleted)").rsplit(['/', '\\']).next().unwrap_or(path)
}

/// All programs of this user.
pub fn running() -> Vec<Program> {
    let Ok(me) = fs::metadata("/proc/self") else { return vec![] };
    scan(Path::new("/proc"), me.uid()).unwrap_or_default()
}

fn scan(root: &Path, uid: u32) -> io::Result<Vec<Program>> {
    let mut all = vec![];
    for entry in fs::read_dir(root)?.flatten() {
        let numeric = entry.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit());
        // Processes come and go while this runs.
        if numeric && entry.metadata().is_ok_and(|m| m.uid() == uid) {
            all.extend(read(&entry.path()));
        }
    }
    Ok(all)
}

fn read(dir: &Path) -> Option<Program> {
    let text = |name: &str| fs::read(dir.join(name)).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let line = text("cmdline");
    let args: Vec<&str> = line.split('\0').filter(|a| !a.is_empty()).collect();
    let first = base(args.first()?);
    let exe = fs::read_link(dir.join("exe")).unwrap_or_default();
    let exe = base(&exe.to_string_lossy()).to_string();
    let runner = RUNNERS.contains(&exe.as_str()) || exe.starts_with("python3.") || RUNNERS.contains(&first);
    let wine = first.to_lowercase().ends_with(".exe");
    let script = args.get(1).filter(|a| runner && !a.starts_with('-')).map(|a| base(a));

    let title = match script {
        Some(s) => s,
        None if wine || exe.is_empty() => first,
        None => &exe,
    }
    .to_string();
    let comm = text("comm");
    let mut names: Vec<String> = vec![];
    for n in [title.as_str(), &exe, first, comm.trim()] {
        let n = n.to_lowercase();
        // "bash" is not what somebody running a script means.
        if !n.is_empty() && !names.contains(&n) && (script.is_none() || !RUNNERS.contains(&n.as_str())) {
            names.push(n);
        }
    }

    let steam = args.iter().position(|a| *a == "SteamLaunch").and_then(|i| args[i..].iter().take(4).find_map(|a| a.strip_prefix("AppId=")?.parse().ok()));
    let launched = steam.is_some()
        || line.contains("lutris-wrapper")
        || line.contains("org.prismlauncher.EntryPoint")
        || text("environ").split('\0').any(|v| v.starts_with("HEROIC_APP_NAME="));
    Some(Program { names, title, cgroup: text("cgroup"), steam, game: launched })
}

/// For places that can't look into `/proc` themselves. Three lists, since
/// names and commands can contain spaces.
pub const PS: &str = "U=$(id -u); ps -ww -U $U -o pid= -o comm=; echo; ps -ww -U $U -o pid= -o cgroup=; echo; ps -ww -U $U -o pid= -o args=";

/// Reads what `PS` prints. It says less than `/proc`, but enough.
pub fn from_ps(text: &str) -> Vec<Program> {
    let mut lists = text
        .split("\n\n")
        .map(|part| part.lines().filter_map(|l| l.trim_start().split_once(' ')).map(|(pid, rest)| (pid, rest.trim())).collect::<BTreeMap<_, _>>());
    let (names, groups, commands) = (lists.next().unwrap_or_default(), lists.next().unwrap_or_default(), lists.next().unwrap_or_default());
    commands
        .into_iter()
        // Kernel threads have brackets around their name.
        .filter(|(_, line)| !line.starts_with('['))
        .map(|(pid, line)| {
            // Paths on Windows are full of spaces, but end in .exe.
            let first = match line.to_lowercase().find(".exe") {
                Some(end) if line.get(1..3) == Some(":\\") => &line[..end + 4],
                _ => line.split(' ').next().unwrap_or(line),
            };
            let mut words = line.split(' ').skip(1).filter(|w| !w.is_empty());
            let script = words.next().filter(|w| RUNNERS.contains(&base(first)) && !w.starts_with('-')).map(base);
            let comm = names.get(pid).copied().unwrap_or("");
            let title = script.unwrap_or(base(first)).trim_end_matches(':').to_string();
            let mut found: Vec<String> = vec![];
            for n in [title.as_str(), comm] {
                let n = n.to_lowercase();
                if !n.is_empty() && !found.contains(&n) && (script.is_none() || !RUNNERS.contains(&n.as_str())) {
                    found.push(n);
                }
            }
            let steam = line.split_once("SteamLaunch AppId=").and_then(|(_, r)| r.split(' ').next()?.parse().ok());
            // Heroic's helpers stay for as long as their game runs.
            let heroic = ["legendary", "gogdl", "nile"].iter().any(|h| line.contains(&format!("{h} launch ")));
            let game = steam.is_some() || heroic || line.contains("lutris-wrapper") || line.contains("org.prismlauncher.EntryPoint");
            Program { names: found, title, cgroup: groups.get(pid).copied().unwrap_or("").into(), steam, game }
        })
        .collect()
}

/// Where Steam keeps games.
fn steam_folders(home: &Path) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = vec![];
    for steam in [".local/share/Steam", ".steam/steam", ".var/app/com.valvesoftware.Steam/.local/share/Steam", "snap/steam/common/.local/share/Steam"] {
        let apps = home.join(steam).join("steamapps");
        let list = fs::read_to_string(apps.join("libraryfolders.vdf")).unwrap_or_default();
        folders.extend(values(&list, "path").map(|p| Path::new(&p).join("steamapps")));
        folders.push(apps);
    }
    folders
}

/// Installed Steam games: name, folder, and where Proton would keep its Windows.
pub fn steam_installed(home: &Path) -> Vec<(String, PathBuf, PathBuf)> {
    let mut all = vec![];
    for folder in steam_folders(home) {
        for file in fs::read_dir(&folder).into_iter().flatten().flatten() {
            let name = file.file_name().to_string_lossy().into_owned();
            let Some(id) = name.strip_prefix("appmanifest_").and_then(|n| n.strip_suffix(".acf")) else { continue };
            let text = fs::read_to_string(file.path()).unwrap_or_default();
            let get = |key| values(&text, key).next();
            let (Some(title), Some(dir)) = (get("name").filter(|t| !is_tool(t)), get("installdir").filter(|n| !n.contains('/'))) else { continue };
            all.push((title, folder.join("common").join(dir), folder.join("compatdata").join(id).join("pfx")));
        }
    }
    all
}

/// The name that whoever uses Steam here goes by.
pub fn steam_name(home: &Path) -> Option<String> {
    let folders = steam_folders(home).into_iter().filter_map(|f| fs::read_to_string(f.parent()?.join("config/loginusers.vdf")).ok());
    folders
        .flat_map(|text| text.split('}').map(String::from).collect::<Vec<_>>())
        .filter_map(|user| {
            let recent = values(&user, "MostRecent").next().as_deref() == Some("1");
            Some((recent, values(&user, "PersonaName").next()?))
        })
        .max_by_key(|u| u.0)
        .map(|u| u.1)
}

/// Comes along with games, but isn't one.
fn is_tool(title: &str) -> bool {
    ["Proton ", "Steam Linux Runtime", "Steamworks Common"].iter().any(|t| title.starts_with(t))
}

/// Installed Steam games by name.
pub fn steam_games(home: &Path) -> Vec<(String, u32)> {
    let folders = steam_folders(home);
    let mut games = BTreeMap::new();
    for file in folders.iter().filter_map(|f| fs::read_dir(f).ok()).flat_map(|d| d.flatten()) {
        let name = file.file_name().to_string_lossy().into_owned();
        if !name.starts_with("appmanifest_") || !name.ends_with(".acf") {
            continue;
        }
        let text = fs::read_to_string(file.path()).unwrap_or_default();
        let (Some(id), Some(title)) = (values(&text, "appid").next().and_then(|i| i.parse().ok()), values(&text, "name").next()) else {
            continue;
        };
        if !is_tool(&title) {
            games.insert(id, title);
        }
    }
    let mut games: Vec<(String, u32)> = games.into_iter().map(|(id, name)| (name, id)).collect();
    games.sort_by_key(|g| g.0.to_lowercase());
    games
}

/// Values of a key in Valve's `"key"  "value"` files.
fn values<'a>(text: &'a str, key: &'a str) -> impl Iterator<Item = String> + 'a {
    text.lines().filter_map(move |l| {
        let l = l.trim().strip_prefix('"')?.strip_prefix(key)?.strip_prefix('"')?;
        let value = l.trim().strip_prefix('"')?.strip_suffix('"')?;
        Some(value.replace("\\\\", "\\").replace("\\\"", "\""))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake(PathBuf);

    impl Fake {
        fn new(name: &str) -> Fake {
            let dir = std::env::temp_dir().join(format!("illuminant-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Fake(dir)
        }
        fn process(&self, pid: u32, exe: &str, args: &[&str], cgroup: &str, environ: &str) {
            let dir = self.0.join(pid.to_string());
            fs::create_dir(&dir).unwrap();
            std::os::unix::fs::symlink(exe, dir.join("exe")).unwrap();
            fs::write(dir.join("cmdline"), args.join("\0")).unwrap();
            fs::write(dir.join("comm"), format!("{:.15}\n", base(args.first().unwrap_or(&"")))).unwrap();
            fs::write(dir.join("cgroup"), cgroup).unwrap();
            fs::write(dir.join("environ"), environ).unwrap();
        }
    }
    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn recognises_programs_and_games() {
        let f = Fake::new("proc");
        f.process(1, "/usr/lib/firefox/firefox", &["/usr/lib/firefox/firefox"], "0::/user.slice/app.slice/app-gnome-firefox-12.scope\n", "");
        f.process(2, "/usr/bin/python3.13", &["python3", "/usr/bin/some-tool", "--x"], "", "");
        f.process(3, "/usr/bin/wine64-preloader", &["Z:\\games\\Hades\\Hades.exe"], "", "A=1\0HEROIC_APP_NAME=Hades");
        let reaper = "/home/a/.local/share/Steam/ubuntu12_32/reaper";
        f.process(4, reaper, &[reaper, "SteamLaunch", "AppId=440", "--", "hl2.sh"], "", "");
        f.process(5, "kernel", &[], "", "");
        f.process(6, "/usr/bin/chrome", &["chrome"], "0::/app.slice/app-google\\x2dchrome@ab.service\n", "");
        fs::create_dir(f.0.join("sys")).unwrap();
        let uid = fs::metadata(&f.0).unwrap().uid();
        let all = scan(&f.0, uid).unwrap();
        assert_eq!(all.len(), 5, "kernel threads have no command line");
        assert!(scan(&f.0, uid + 1).unwrap().is_empty());
        let named = |n: &str| all.iter().find(|p| p.names.contains(&n.to_string())).unwrap_or_else(|| panic!("{n} in {all:?}"));
        assert!(named("firefox").belongs_to("firefox") && !named("firefox").game);
        assert!(!named("firefox").belongs_to("fire"));
        assert_eq!(named("some-tool").title, "some-tool");
        assert!(!all.iter().any(|p| p.names.contains(&"python3".to_string())));
        assert!(named("hades.exe").game && named("hades.exe").title == "Hades.exe");
        assert_eq!((named("reaper").steam, named("reaper").game), (Some(440), true));
        assert!(named("chrome").belongs_to("google-chrome"));
    }

    #[test]
    fn reads_process_lists() {
        let text = "    1 systemd\n   22 firefox\n   30 reaper\n   31 Hades.exe\n   40 python3\n\n    1 0::/init.scope\n   22 0::/a/app-gnome-firefox-1.scope\n\n    1 /usr/lib/systemd/systemd --user\n   22 /usr/lib/firefox/firefox -p\n   30 /x/reaper SteamLaunch AppId=440 -- hl2.sh\n   31 Z:\\\\My Games\\\\Hades.exe -w\n   40 python3 /usr/bin/tool\n   50 [kworker]\n   60 /opt/heroic/legendary launch abc\n";
        let all = from_ps(&text.replace("\\\\", "\\"));
        assert_eq!(all.len(), 6);
        let find = |n: &str| all.iter().find(|p| p.names[0] == n).unwrap_or_else(|| panic!("{n} in {all:?}"));
        assert!(find("firefox").belongs_to("firefox"));
        assert_eq!((find("reaper").steam, find("reaper").game), (Some(440), true));
        assert_eq!(find("hades.exe").title, "Hades.exe");
        assert_eq!(find("tool").names, ["tool"]);
        assert!(find("legendary").game && !find("systemd").game);
        assert!(from_ps("").is_empty());
        // The real thing
        let out = std::process::Command::new("sh").args(["-c", PS]).output().unwrap();
        assert!(!from_ps(&String::from_utf8_lossy(&out.stdout)).is_empty());
    }

    #[test]
    fn finds_steam_games_in_all_libraries() {
        let f = Fake::new("steam");
        let (home, other) = (f.0.join("home"), f.0.join("disk"));
        let apps = home.join(".local/share/Steam/steamapps");
        fs::create_dir_all(&apps).unwrap();
        fs::create_dir_all(other.join("steamapps")).unwrap();
        fs::write(apps.join("libraryfolders.vdf"), format!("\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n", other.display())).unwrap();
        let game = |dir: &Path, id: u32, name: &str| {
            fs::write(dir.join(format!("appmanifest_{id}.acf")), format!("\"AppState\"\n{{\n\t\"appid\"\t\t\"{id}\"\n\t\"name\"\t\t\"{name}\"\n}}")).unwrap()
        };
        game(&apps, 440, "Team Fortress 2");
        game(&apps, 1493710, "Proton Experimental");
        game(&other.join("steamapps"), 1145360, "Hades");
        fs::create_dir_all(home.join(".local/share/Steam/config")).unwrap();
        let users = "\"users\"\n{\n\t\"1\"\n\t{\n\t\t\"PersonaName\"\t\t\"old\"\n\t\t\"MostRecent\"\t\t\"0\"\n\t}\n\t\"2\"\n\t{\n\t\t\"PersonaName\"\t\t\"nyk\"\n\t\t\"MostRecent\"\t\t\"1\"\n\t}\n}";
        fs::write(home.join(".local/share/Steam/config/loginusers.vdf"), users).unwrap();
        assert_eq!(steam_name(&home).as_deref(), Some("nyk"));
        let manifest = "\"name\"\t\t\"Portal\"\n\"installdir\"\t\t\"Portal\"\n";
        fs::write(other.join("steamapps/appmanifest_400.acf"), manifest).unwrap();
        let apps2 = other.join("steamapps");
        assert_eq!(steam_installed(&home), [("Portal".to_string(), apps2.join("common/Portal"), apps2.join("compatdata/400/pfx"))]);
        fs::remove_file(other.join("steamapps/appmanifest_400.acf")).unwrap();
        assert_eq!(steam_games(&home), [("Hades".to_string(), 1145360), ("Team Fortress 2".to_string(), 440)]);
    }
}
