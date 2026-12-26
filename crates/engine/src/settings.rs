//! What the app remembers between runs, stored as one JSON file.

use crate::effect::{around, Direction, Effect, Look, Palette};
use crate::game::Game;
use crate::layout::Placement;
use crate::media::Source;
use crate::music::{Heard, Music, Tune};
use crate::profiles::{Lighting, Profile};
use illuminant_client::Rgb;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::Arc;
use std::{fs, io};

/// A built-in effect, or one the user added. Written as plain text, like
/// "lava", "screen" or "custom:3".
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Choice {
    Built(Effect),
    /// The colours on the user's screen.
    Screen,
    /// Follows what the computer plays.
    Music(Music),
    Custom(String),
}

impl From<String> for Choice {
    fn from(s: String) -> Choice {
        match s.strip_prefix("custom:") {
            Some(id) => Choice::Custom(id.into()),
            None if s == "screen" => Choice::Screen,
            None if s.starts_with("music-") => Choice::Music(Music::from_id(&s).unwrap_or(Music::Spectrum)),
            None => Choice::Built(Effect::from_id(&s).unwrap_or(Effect::Rainbow)),
        }
    }
}

impl From<Choice> for String {
    fn from(c: Choice) -> String {
        match c {
            Choice::Built(e) => e.id().into(),
            Choice::Screen => "screen".into(),
            Choice::Music(m) => m.id().into(),
            Choice::Custom(id) => format!("custom:{id}"),
        }
    }
}

impl From<Effect> for Choice {
    fn from(e: Effect) -> Choice {
        Choice::Built(e)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CustomKind {
    /// A video or picture, converted to `<id>.film`.
    Film,
    /// GLSL source in `<id>.glsl`.
    Shader,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Custom {
    pub id: String,
    pub name: String,
    pub kind: CustomKind,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tuning {
    /// Hex colours; `None` uses the effect's own.
    pub colors: Option<[String; 3]>,
    /// Use the desktop's accent colour instead.
    pub accent: bool,
    /// 0 to 100, where 50 is normal.
    pub speed: f64,
    pub direction: Direction,
}

impl Default for Tuning {
    fn default() -> Self {
        Tuning { colors: None, accent: false, speed: 50.0, direction: Direction::Right }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceSettings {
    pub on: bool,
    /// 0 to 100.
    pub level: f64,
    pub placement: Option<Placement>,
    /// Fans or zones are placed one by one.
    pub separate: bool,
    /// By `layout::Piece::key`.
    pub pieces: BTreeMap<String, Placement>,
}

impl Default for DeviceSettings {
    fn default() -> Self {
        DeviceSettings { on: true, level: 100.0, placement: None, separate: false, pieces: BTreeMap::new() }
    }
}

/// What a device plays when it doesn't follow the others.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Own {
    pub effect: Choice,
    #[serde(default)]
    pub tuning: Tuning,
    /// 0 to 100, on top of the brightness of everything.
    #[serde(default = "full")]
    pub brightness: f64,
}

fn full() -> f64 {
    100.0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scene {
    /// Never used twice, so profiles can rely on it.
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub effect: Choice,
    pub tuning: Tuning,
    pub brightness: f64,
    pub lights: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub own: BTreeMap<String, Own>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    #[default]
    Wled,
    Govee,
    Nanoleaf,
    Hue,
}

/// A light on the local network that is used without OpenRGB.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NetLight {
    pub id: String,
    pub protocol: Protocol,
    pub address: String,
    pub name: String,
    pub serial: String,
    /// Given out by Nanoleaf and Hue when they are paired.
    pub token: String,
    /// Hue's key for streaming.
    pub key: String,
    /// The Hue entertainment area.
    pub area: String,
    /// Number of Govee segments, 0 to go by the model.
    pub leds: u32,
}

/// Which screen the Screen effect follows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScreenSettings {
    /// Connector, like "DP-1". Empty for the first one.
    pub monitor: String,
    /// Lets the desktop skip its question the next time.
    pub token: String,
}

/// Shows up in Home Assistant, by way of its MQTT broker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HomeSettings {
    pub on: bool,
    /// Host name or address, with a port if it isn't the usual one.
    pub address: String,
    pub user: String,
    pub password: String,
    pub encrypted: bool,
    /// Tells several computers apart.
    pub id: String,
}

impl Default for HomeSettings {
    fn default() -> Self {
        let empty = String::new;
        HomeSettings { on: false, address: "homeassistant.local".into(), user: empty(), password: empty(), encrypted: false, id: empty() }
    }
}

/// A Windows, kept by Wine or Proton for a game, with our files in it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KitGame {
    pub name: String,
    pub prefix: PathBuf,
}

/// Which games may change the lights.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GameSettings {
    pub on: Vec<Game>,
    /// Games made for Razer or Logitech lighting that got a stand-in.
    pub kits: Vec<KitGame>,
    /// Answer games that look for Razer's web interface.
    pub web: bool,
    /// Known to the games, so that nothing else can pretend to be one.
    pub token: String,
}

/// A profile that is active, and what to go back to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Active {
    pub profile: String,
    pub lighting: Lighting,
    /// What the profile set, to notice when somebody changed it since.
    pub scene: Scene,
    pub before: Scene,
}

const VERSION: u32 = 2;

fn first_version() -> u32 {
    1
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    #[serde(default = "first_version")]
    pub version: u32,
    pub effect: Choice,
    pub tuning: BTreeMap<Choice, Tuning>,
    /// Effects the user added, in the order they are shown.
    pub custom: Vec<Custom>,
    /// 0 to 100.
    pub brightness: f64,
    pub lights: bool,
    /// Devices with an effect of their own, by the ID of what's placed on the
    /// canvas: a device, or one of its pieces.
    pub own: BTreeMap<String, Own>,
    /// By `layout::keys`.
    pub devices: BTreeMap<String, DeviceSettings>,
    pub network: Vec<NetLight>,
    pub screen: ScreenSettings,
    pub home: HomeSettings,
    pub games: GameSettings,
    pub scenes: Vec<Scene>,
    pub profiles: Vec<Profile>,
    pub active_profile: Option<Active>,
    /// The last ID given to a scene or profile.
    pub last_id: u32,
    /// Show an icon in the system tray.
    pub tray: bool,
    /// Keep the lights going after the window is closed.
    pub background: bool,
    /// Start OpenRGB when nothing answers.
    pub start_openrgb: bool,
    /// Use the quicker way to talk to Lian Li hubs, which only our own
    /// OpenRGB has.
    pub fast_hub: bool,
    /// Whether the "still running" note was shown once.
    pub background_explained: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            version: VERSION,
            effect: Effect::Rainbow.into(),
            tuning: BTreeMap::new(),
            custom: vec![],
            brightness: 100.0,
            lights: true,
            own: BTreeMap::new(),
            devices: BTreeMap::new(),
            network: vec![],
            screen: ScreenSettings::default(),
            home: HomeSettings::default(),
            games: GameSettings::default(),
            scenes: vec![],
            profiles: vec![],
            active_profile: None,
            last_id: 0,
            tray: false,
            background: true,
            start_openrgb: true,
            fast_hub: true,
            background_explained: false,
        }
    }
}

impl Settings {
    /// A missing file gives the defaults. An unreadable one is set aside
    /// rather than overwritten.
    pub fn load(path: &Path) -> Settings {
        let Ok(text) = fs::read_to_string(path) else { return Settings::default() };
        let read = serde_json::from_str(&text).map(Settings::updated);
        read.unwrap_or_else(|e| {
            eprintln!("Couldn't read {}: {e}. Keeping it as .bak and starting fresh.", path.display());
            let _ = fs::rename(path, path.with_extension("json.bak"));
            Settings::default()
        })
    }

    /// Brings settings of earlier versions up to date.
    fn updated(mut self) -> Settings {
        if self.version < 2 {
            // The first version came with example scenes. Untouched ones go.
            let example = |name: &str, effect: Effect, brightness, lights| Scene {
                id: String::new(),
                name: name.into(),
                effect: effect.into(),
                tuning: Tuning::default(),
                brightness,
                lights,
                own: BTreeMap::new(),
            };
            let examples = [
                example("Evening", Effect::Embers, 70.0, true),
                example("Focus", Effect::Starlight, 50.0, true),
                example("Party", Effect::Plasma, 100.0, true),
                example("Lights Out", Effect::Solid, 100.0, false),
            ];
            self.scenes.retain(|s| !examples.contains(s));
        }
        self.version = VERSION;
        for i in 0..self.scenes.len() {
            if self.scenes[i].id.is_empty() {
                self.scenes[i].id = self.new_id();
            }
        }
        self
    }

    /// For scenes and profiles.
    pub fn new_id(&mut self) -> String {
        self.last_id += 1;
        self.last_id.to_string()
    }

    /// Adds the current lighting to the scenes and returns its ID.
    pub fn add_scene(&mut self, name: &str) -> String {
        let id = self.new_id();
        let scene = Scene { id: id.clone(), ..self.as_scene(name) };
        self.scenes.push(scene);
        id
    }

    pub fn scene(&self, id: &str) -> Option<&Scene> {
        self.scenes.iter().find(|s| s.id == id)
    }

    /// Whether a profile still has something to show.
    pub fn is_usable(&self, p: &Profile) -> bool {
        match &p.lighting {
            Lighting::Off => true,
            Lighting::Scene(id) => self.scene(id).is_some(),
        }
    }

    /// Moves on to another profile, or back to the lighting from before.
    /// Whatever the user changed by hand in the meantime stays.
    pub fn switch_profile(&mut self, id: Option<&str>) {
        let next = id.and_then(|id| self.profiles.iter().find(|p| p.id == id)).cloned();
        let old = self.active_profile.take();
        if let (Some(a), Some(n)) = (&old, &next) {
            if a.profile == n.id && a.lighting == n.lighting {
                self.active_profile = old;
                return;
            }
        }
        let kept = old.filter(|a| self.is_active(&a.scene)).map(|a| a.before);
        let Some(next) = next else {
            if let Some(before) = kept {
                self.restore(&before);
            }
            return;
        };
        let scene = match &next.lighting {
            Lighting::Off => Scene { lights: false, ..self.as_scene("") },
            Lighting::Scene(id) => match self.scene(id) {
                Some(s) => s.clone(),
                None => return,
            },
        };
        let before = kept.unwrap_or_else(|| self.as_scene(""));
        self.apply(&scene);
        self.active_profile = Some(Active { profile: next.id, lighting: next.lighting, scene, before });
    }

    fn restore(&mut self, scene: &Scene) {
        let exists = match &scene.effect {
            Choice::Built(_) | Choice::Screen | Choice::Music(_) => true,
            Choice::Custom(id) => self.custom(id).is_some(),
        };
        if exists {
            self.apply(&Scene { lights: true, ..scene.clone() });
        }
        self.lights = scene.lights;
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        // Written beside the old file first, so a crash can't leave half a file.
        let temp = path.with_extension("json.new");
        // It holds keys for network lights, which are nobody else's business.
        let mut file = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&temp)?;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        file.write_all(&serde_json::to_vec_pretty(self)?)?;
        drop(file);
        fs::rename(temp, path)
    }

    pub fn tuning(&self) -> Tuning {
        self.tuning.get(&self.effect).cloned().unwrap_or_default()
    }

    pub fn tune(&mut self) -> &mut Tuning {
        self.tuning.entry(self.effect.clone()).or_default()
    }

    /// What a device has of its own. A piece without anything follows its device.
    pub fn own(&self, unit: &str) -> Option<&Own> {
        self.own.get(unit).or_else(|| self.own.get(unit.rsplit_once('#')?.0))
    }

    /// Gives a device its own effect, which starts as what it plays now.
    pub fn own_mut(&mut self, unit: &str) -> &mut Own {
        let now = self.own(unit).cloned().unwrap_or_else(|| Own { effect: self.effect.clone(), tuning: self.tuning(), brightness: 100.0 });
        self.own.entry(unit.to_string()).or_insert(now)
    }

    /// Effect, its settings and the brightness: of one device, or of all that
    /// don't have their own.
    pub fn looks(&self, unit: Option<&str>) -> (Choice, Tuning, f64) {
        match unit.and_then(|u| self.own(u)) {
            Some(o) => (o.effect.clone(), o.tuning.clone(), o.brightness),
            None => (self.effect.clone(), self.tuning(), if unit.is_some() { 100.0 } else { self.brightness }),
        }
    }

    pub fn choose(&mut self, unit: Option<&str>, effect: Choice) {
        self.lights = true;
        match unit {
            Some(u) => {
                let tuning = self.tuning.get(&effect).cloned().unwrap_or_default();
                let own = self.own_mut(u);
                if own.effect != effect {
                    (own.effect, own.tuning) = (effect, tuning);
                }
            }
            None => self.effect = effect,
        }
    }

    pub fn tune_for(&mut self, unit: Option<&str>) -> &mut Tuning {
        match unit {
            Some(u) => &mut self.own_mut(u).tuning,
            None => self.tune(),
        }
    }

    /// Settings of an effect, wherever it plays.
    pub fn tuning_of(&self, effect: &Choice) -> Tuning {
        let own = || self.own.values().find(|o| o.effect == *effect).map(|o| o.tuning.clone());
        if self.effect == *effect {
            self.tuning()
        } else {
            own().unwrap_or_default()
        }
    }

    /// Whether anything plays an effect like this right now.
    pub fn plays(&self, wanted: impl Fn(&Choice) -> bool) -> bool {
        self.lights && (wanted(&self.effect) || self.own.values().any(|o| wanted(&o.effect)))
    }

    pub fn custom(&self, id: &str) -> Option<&Custom> {
        self.custom.iter().find(|c| c.id == id)
    }

    /// Name to show for an effect.
    pub fn effect_name(&self, effect: &Choice) -> String {
        match effect {
            Choice::Built(e) => e.name(),
            Choice::Screen => "Screen".into(),
            Choice::Music(m) => m.name().into(),
            Choice::Custom(id) => self.custom(id).map_or("Missing Effect".into(), |c| c.name.clone()),
        }
    }

    /// An ID no custom effect has or recently had.
    pub fn new_custom_id(&self) -> String {
        let used = |c: &Custom| c.id.parse::<u32>().unwrap_or(0);
        (self.custom.iter().map(used).max().unwrap_or(0) + 1).to_string()
    }

    /// Takes a custom effect out, along with everything that used it.
    pub fn forget_custom(&mut self, id: &str) {
        let gone = Choice::Custom(id.into());
        self.custom.retain(|c| c.id != id);
        self.tuning.remove(&gone);
        self.scenes.retain(|s| s.effect != gone);
        self.scenes.iter_mut().for_each(|s| s.own.retain(|_, o| o.effect != gone));
        self.own.retain(|_, o| o.effect != gone);
        if self.effect == gone {
            self.effect = Effect::Rainbow.into();
        }
    }

    pub fn device(&self, key: &str) -> DeviceSettings {
        self.devices.get(key).cloned().unwrap_or_default()
    }

    pub fn device_mut(&mut self, key: &str) -> &mut DeviceSettings {
        self.devices.entry(key.to_string()).or_default()
    }

    /// The current lighting as a scene.
    pub fn as_scene(&self, name: &str) -> Scene {
        Scene {
            id: String::new(),
            name: name.into(),
            effect: self.effect.clone(),
            tuning: self.tuning(),
            brightness: self.brightness,
            lights: self.lights,
            own: self.own.clone(),
        }
    }

    pub fn apply(&mut self, scene: &Scene) {
        self.lights = scene.lights;
        // "Off" scenes leave the effect alone, so turning on goes back to it.
        if scene.lights {
            self.effect = scene.effect.clone();
            self.tuning.insert(scene.effect.clone(), scene.tuning.clone());
            self.brightness = scene.brightness;
            self.own = scene.own.clone();
        }
    }

    pub fn is_active(&self, scene: &Scene) -> bool {
        match scene.lights {
            true => Scene { id: scene.id.clone(), ..self.as_scene(&scene.name) } == *scene,
            false => !self.lights,
        }
    }
}

impl Tuning {
    pub fn look(&self, effect: Effect) -> Look {
        let own = Look::new(effect);
        Look { palette: self.palette().unwrap_or(own.palette), direction: self.direction, ..own }
    }

    pub fn source(&self, effect: Effect) -> Source {
        self.look(effect).into()
    }

    pub fn music(&self, music: Music, heard: Option<Arc<Heard>>) -> Source {
        let palette = self.palette().unwrap_or(music.default_palette());
        Source::Music(Tune { music, palette, direction: self.direction }, heard)
    }

    pub fn palette(&self) -> Option<Palette> {
        if self.accent {
            return Some(around(accent()));
        }
        let c = self.colors.as_ref()?;
        Some([parse(&c[0])?, parse(&c[1])?, parse(&c[2])?])
    }

    pub fn set_palette(&mut self, p: Palette) {
        self.accent = false;
        self.colors = Some(p.map(|c| format!("#{:02x}{:02x}{:02x}", c.0, c.1, c.2)));
    }

    /// A multiplier from a quarter to four times normal speed.
    pub fn rate(&self) -> f32 {
        4f32.powf((self.speed.clamp(0.0, 100.0) as f32 - 50.0) / 50.0)
    }
}

/// GNOME's blue until the desktop says something else.
static ACCENT: AtomicU32 = AtomicU32::new(0x3584e4);

pub fn accent() -> Rgb {
    let v = ACCENT.load(Relaxed);
    Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// True if it is a new one.
pub fn set_accent(c: Rgb) -> bool {
    let v = (c.0 as u32) << 16 | (c.1 as u32) << 8 | c.2 as u32;
    ACCENT.swap(v, Relaxed) != v
}

fn parse(hex: &str) -> Option<Rgb> {
    let v = u32::from_str_radix(hex.strip_prefix('#').filter(|h| h.len() == 6)?, 16).ok()?;
    Some(Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_saving_and_loading() {
        let dir = std::env::temp_dir().join(format!("illuminant-test-{}", std::process::id()));
        let path = dir.join("settings.json");
        assert_eq!(Settings::load(&path), Settings::default());

        let mut s = Settings { effect: Effect::ColorCycle.into(), ..Default::default() };
        s.tune().set_palette([Rgb(1, 2, 255), Rgb(0, 0, 0), Rgb(9, 9, 9)]);
        s.device_mut("Mouse||1").placement = Some(Placement::new(3.0, 4.5));
        s.custom.push(Custom { id: s.new_custom_id(), name: "Clip".into(), kind: CustomKind::Film });
        s.effect = Choice::Custom("1".into());
        s.tune().speed = 20.0;
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path), s);
        assert_eq!(Choice::from(String::from(Choice::Screen)), Choice::Screen);
        assert_eq!(s.new_custom_id(), "2");
        s.forget_custom("1");
        assert_eq!((s.effect, s.tuning.len()), (Effect::Rainbow.into(), 1));

        // Written by the first version.
        let old = r#"{"effect":"cycle","tuning":{"lava":{"speed":70.0}},"devices":{"a":{"on":true,"level":9.0,"placement":{"x":1.0,"y":2.0,"size":1.0,"rotation":0.0,"placed":true}}}}"#;
        fs::write(&path, old).unwrap();
        let s = Settings::load(&path);
        assert_eq!((s.effect, s.tuning[&Effect::Lava.into()].speed), (Effect::ColorCycle.into(), 70.0));
        assert_eq!(s.devices["a"].placement, Some(Placement::new(1.0, 2.0)));

        fs::write(&path, r#"{"brightness": 40}"#).unwrap();
        assert_eq!(Settings::load(&path), Settings { brightness: 40.0, ..Default::default() });

        fs::write(&path, "{ broken").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
        assert!(path.with_extension("json.bak").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn example_scenes_go_away_once() {
        let path = std::env::temp_dir().join(format!("illuminant-old-{}.json", std::process::id()));
        let scene = |name: &str, brightness: f64| {
            format!(
                r#"{{"name":"{name}","effect":"plasma","tuning":{{"colors":null,"speed":50.0,"direction":"right"}},"brightness":{brightness},"lights":true}}"#
            )
        };
        // One untouched example, one that was changed, one of the user's own.
        let text = format!(r#"{{"scenes":[{},{},{}]}}"#, scene("Party", 100.0), scene("Party", 40.0), scene("Mine", 100.0));
        fs::write(&path, text).unwrap();
        let s = Settings::load(&path);
        let got: Vec<_> = s.scenes.iter().map(|s| (s.name.as_str(), s.brightness, s.id.as_str())).collect();
        assert_eq!(got, [("Party", 40.0, "1"), ("Mine", 100.0, "2")]);
        assert!(Settings::default().scenes.is_empty());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn profiles_give_way_afterwards() {
        use crate::profiles::Trigger;
        let mut s = Settings { effect: Effect::Lava.into(), brightness: 80.0, ..Default::default() };
        let scene = s.add_scene("Red");
        (s.effect, s.brightness) = (Effect::Waves.into(), 30.0);
        for (id, lighting) in [("game", Lighting::Scene(scene.clone())), ("night", Lighting::Off)] {
            s.profiles.push(Profile { id: id.into(), name: id.into(), on: true, trigger: Trigger::Game, lighting });
        }
        let start = s.clone();
        let now = |s: &Settings| (s.effect.clone(), s.brightness, s.lights);

        s.switch_profile(Some("game"));
        assert_eq!(now(&s), (Effect::Lava.into(), 80.0, true));
        // From one to the next and back to the very beginning.
        s.switch_profile(Some("night"));
        assert!(!s.lights);
        s.switch_profile(None);
        assert_eq!((now(&s), &s.active_profile), (now(&start), &None));

        // Changes by hand win.
        s.switch_profile(Some("game"));
        s.brightness = 55.0;
        s.switch_profile(Some("game"));
        assert_eq!(s.brightness, 55.0);
        s.switch_profile(None);
        assert_eq!(now(&s), (Effect::Lava.into(), 55.0, true));

        // Lights that were off go off again, with their old effect.
        let mut s = Settings { lights: false, ..start };
        s.switch_profile(Some("game"));
        assert!(s.lights);
        s.switch_profile(None);
        assert_eq!(now(&s), (Effect::Waves.into(), 30.0, false));

        // Without its scene a profile does nothing.
        s.scenes.clear();
        assert!(!s.is_usable(&s.profiles[0]));
        s.switch_profile(Some("game"));
        assert_eq!((now(&s), &s.active_profile), ((Effect::Waves.into(), 30.0, false), &None));
    }

    #[test]
    fn scenes_apply_and_report_active() {
        let mut s = Settings::default();
        for (name, effect, lights) in [("Evening", Effect::Embers, true), ("Party", Effect::Plasma, true), ("Lights Out", Effect::Solid, false)] {
            (s.effect, s.lights) = (effect.into(), lights);
            s.add_scene(name);
        }
        let scenes = s.scenes.clone();
        for scene in &scenes {
            s.apply(scene);
            let active: Vec<_> = scenes.iter().filter(|x| s.is_active(x)).map(|x| &x.name).collect();
            assert_eq!(active, [&scene.name]);
        }
        assert_eq!(s.effect, Effect::Plasma.into(), "Lights Out keeps the effect");
    }

    #[test]
    fn devices_can_have_their_own() {
        let mut s = Settings { effect: Effect::Lava.into(), ..Default::default() };
        let before = s.add_scene("Together");
        s.choose(Some("RAM"), Effect::Solid.into());
        s.tune_for(Some("RAM")).speed = 10.0;
        s.choose(Some("Hub#2"), Choice::Music(Music::Beat));
        assert_eq!((s.effect.clone(), s.looks(Some("RAM")).0), (Effect::Lava.into(), Effect::Solid.into()));
        assert_eq!((s.looks(Some("RAM")).1.speed, s.looks(None).1.speed), (10.0, 50.0));
        // Pieces follow their device until they have their own.
        assert_eq!(s.looks(Some("RAM#1")).0, Effect::Solid.into());
        assert_eq!(s.looks(Some("Hub#1")).0, Effect::Lava.into());
        assert!(s.plays(|c| matches!(c, Choice::Music(_))) && !s.plays(|c| *c == Choice::Screen));

        // Scenes keep it.
        let apart = s.add_scene("Apart");
        let scene = |s: &Settings, id: &str| s.scene(id).unwrap().clone();
        let (a, b) = (scene(&s, &before), scene(&s, &apart));
        s.apply(&a);
        assert!(s.own.is_empty() && s.is_active(&a) && !s.is_active(&b));
        s.apply(&b);
        assert_eq!(s.own.len(), 2);
        let text = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<Settings>(&text).unwrap(), s);
    }

    #[test]
    fn accent_replaces_colours() {
        let mut t = Tuning { accent: true, ..Default::default() };
        t.colors = Some(["#ff0000".into(), "#ff0000".into(), "#ff0000".into()]);
        assert_eq!(t.palette(), Some(around(accent())));
        t.set_palette([Rgb(1, 2, 3); 3]);
        assert_eq!(t.palette(), Some([Rgb(1, 2, 3); 3]));
    }

    #[test]
    fn bad_colours_fall_back() {
        let t = Tuning { colors: Some(["#ff0000".into(), "red".into(), "#1".into()]), ..Default::default() };
        assert_eq!(t.palette(), None);
    }
}
