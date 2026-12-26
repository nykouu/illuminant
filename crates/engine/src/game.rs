//! Lights that show what happens in a game. Counter-Strike 2 and Dota 2 send
//! it themselves, as JSON, to programs on the same computer that ask for it
//! ("Game State Integration"). The others are in `mood` and `kit`.

use crate::effect::{Light, Point};
use crate::kit::{Kit, Place};
use crate::media::Picture;
use crate::mood::Mood;
use illuminant_client::Rgb;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Game {
    Cs2,
    Dota2,
    Tf2,
    RocketLeague,
    Minecraft,
    Forza,
    F1,
    Beamng,
    Dirt,
    Simulators,
    Trucks,
    Elite,
    WarThunder,
    Osu,
}

impl Game {
    pub const ALL: [Game; 14] = [
        Game::Cs2,
        Game::Dota2,
        Game::Tf2,
        Game::RocketLeague,
        Game::Minecraft,
        Game::Forza,
        Game::F1,
        Game::Beamng,
        Game::Dirt,
        Game::Simulators,
        Game::Trucks,
        Game::Elite,
        Game::WarThunder,
        Game::Osu,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Game::Cs2 => "Counter-Strike 2",
            Game::Dota2 => "Dota 2",
            Game::Tf2 => "Team Fortress 2",
            Game::RocketLeague => "Rocket League",
            Game::Minecraft => "Minecraft",
            Game::Forza => "Forza",
            Game::F1 => "F1",
            Game::Beamng => "BeamNG.drive",
            Game::Dirt => "DiRT",
            Game::Simulators => "Racing Simulators",
            Game::Trucks => "Euro and American Truck Simulator",
            Game::Elite => "Elite Dangerous",
            Game::WarThunder => "War Thunder",
            Game::Osu => "osu!",
        }
    }

    /// Whether an installed game with this name is meant.
    pub fn is_called(self, title: &str) -> bool {
        let starts = |names: &[&str]| names.iter().any(|n| title.to_lowercase().starts_with(n));
        match self {
            Game::Dirt => starts(&["dirt rally", "dirt 4"]),
            Game::Simulators => starts(&["assetto corsa", "le mans ultimate", "automobilista 2", "project cars 2", "raceroom"]),
            Game::F1 => title.starts_with("F1® 2") || title.starts_with("F1 2"),
            Game::Trucks => title.starts_with("Euro Truck Simulator 2") || title.starts_with("American Truck Simulator"),
            _ => title.replace(['®', '™'], "").starts_with(self.name()),
        }
    }

    /// Where Valve's games keep settings for this, inside their own folder.
    pub fn folder(self) -> &'static str {
        match self {
            Game::Dota2 => "game/dota/cfg/gamestate_integration",
            _ => "game/csgo/cfg",
        }
    }

    pub const FILE: &'static str = "gamestate_integration_illuminant.cfg";

    /// Tells the game to report to `port`, with a secret that proves it's the game.
    pub fn config(self, port: u16, token: &str) -> String {
        let data: &[&str] = match self {
            Game::Cs2 => &["provider", "map", "round", "player_id", "player_state", "player_match_stats"],
            _ => &["provider", "map", "player", "hero"],
        };
        let data: String = data.iter().map(|d| format!("        \"{d}\" \"1\"\n")).collect();
        format!(
            "\"Illuminant\"\n{{\n    \"uri\" \"http://127.0.0.1:{port}/\"\n    \"timeout\" \"2.0\"\n    \"buffer\" \"0.05\"\n    \"throttle\" \"0.05\"\n    \
             \"heartbeat\" \"5.0\"\n    \"auth\"\n    {{\n        \"token\" \"{token}\"\n    }}\n    \"data\"\n    {{\n{data}    }}\n}}\n"
        )
    }
}

/// The bomb explodes this long after it was planted.
const FUSE: f32 = 40.0;
/// Games report at least every five seconds.
const GONE: Duration = Duration::from_secs(12);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bomb {
    Planted,
    Defused,
    Exploded,
}

/// What is known about a match.
#[derive(Clone, Debug, Default)]
pub struct Match {
    heard: Option<Instant>,
    playing: bool,
    dota: bool,
    /// Counter-Terrorists or Radiant.
    first_team: bool,
    health: f32,
    mana: f32,
    dead: bool,
    blind: f32,
    burning: f32,
    bomb: Option<(Bomb, Instant)>,
    kills: Option<u64>,
    killed: Option<Instant>,
    hurt: Option<Instant>,
}

impl Match {
    /// Takes in a report. False if it doesn't have the secret.
    pub fn report(&mut self, json: &Value, token: &str) -> bool {
        if json["auth"]["token"].as_str() != Some(token) {
            return false;
        }
        let now = Instant::now();
        self.heard = Some(now);
        self.dota = json["provider"]["appid"].as_u64() == Some(570);
        if self.dota {
            self.read_dota(json, now)
        } else {
            self.read_cs2(json, now)
        }
        true
    }

    fn set_health(&mut self, health: f32, now: Instant) {
        if health < self.health - 0.01 && !self.dead {
            self.hurt = Some(now);
        }
        self.health = health.clamp(0.0, 1.0);
    }

    fn set_kills(&mut self, kills: Option<u64>, now: Instant) {
        if let (Some(old), Some(new)) = (self.kills, kills) {
            if new > old {
                self.killed = Some(now);
            }
        }
        self.kills = kills.or(self.kills);
    }

    fn read_cs2(&mut self, json: &Value, now: Instant) {
        let (player, state) = (&json["player"], &json["player"]["state"]);
        self.playing = json["map"].is_object() && player["activity"].as_str() != Some("menu");
        if !self.playing {
            (self.bomb, self.kills) = (None, None);
            return;
        }
        // After dying, it reports about whoever is being watched.
        let me = player["steamid"] == json["provider"]["steamid"];
        let part = |v: &Value| v.as_f64().unwrap_or(0.0) as f32;
        self.dead = !me || part(&state["health"]) <= 0.0;
        self.first_team = player["team"].as_str() == Some("CT");
        self.set_health(part(&state["health"]) / 100.0, now);
        if me {
            self.set_kills(json["player"]["match_stats"]["kills"].as_u64(), now);
        }
        self.blind = if me { part(&state["flashed"]) / 255.0 } else { 0.0 };
        self.burning = if me { part(&state["burning"]) / 255.0 } else { 0.0 };
        let bomb = match json["round"]["bomb"].as_str() {
            Some("planted") => Some(Bomb::Planted),
            Some("defused") => Some(Bomb::Defused),
            Some("exploded") => Some(Bomb::Exploded),
            _ => None,
        };
        if bomb != self.bomb.map(|b| b.0) {
            self.bomb = bomb.map(|b| (b, now));
        }
    }

    fn read_dota(&mut self, json: &Value, now: Instant) {
        let (player, hero) = (&json["player"], &json["hero"]);
        let stage = json["map"]["game_state"].as_str().unwrap_or("");
        self.playing = ["DOTA_GAMERULES_STATE_GAME_IN_PROGRESS", "DOTA_GAMERULES_STATE_PRE_GAME"].contains(&stage) && hero["health_percent"].is_number();
        if !self.playing {
            self.kills = None;
            return;
        }
        let percent = |v: &Value| (v.as_f64().unwrap_or(0.0) / 100.0) as f32;
        self.dead = hero["alive"].as_bool() == Some(false);
        self.first_team = player["team_name"].as_str() != Some("dire");
        self.set_health(percent(&hero["health_percent"]), now);
        self.mana = percent(&hero["mana_percent"]).clamp(0.0, 1.0);
        self.set_kills(player["kills"].as_u64(), now);
        (self.blind, self.burning, self.bomb) = (0.0, 0.0, None);
    }

    /// Whether there is something to show.
    pub fn is_on(&self) -> bool {
        self.playing && self.heard.is_some_and(|h| h.elapsed() < GONE)
    }

    fn at(&self, p: Point, now: Instant, t: f32) -> Rgb {
        let ago = |i: Option<Instant>| i.map_or(f32::MAX, |i| now.saturating_duration_since(i).as_secs_f32());
        // How much of a flash that lasts `s` seconds is left
        let left = |i: Option<Instant>, s: f32| (1.0 - ago(i) / s).max(0.0);
        let height = 1.0 - p.y;
        let bar = |full: f32, color: Light, empty: Light| if height <= full + 0.02 { color } else { empty };

        let red = Light(255.0, 20.0, 10.0);
        let team = match (self.dota, self.first_team) {
            (false, true) => Light(40.0, 110.0, 255.0),
            (false, false) => Light(255.0, 150.0, 0.0),
            (true, true) => Light(60.0, 230.0, 60.0),
            (true, false) => Light(255.0, 90.0, 30.0),
        };
        let mut c = if self.dead {
            Light(90.0, 90.0, 110.0).dim(0.25)
        } else {
            // Turns red as it gets dangerous, and throbs at the end.
            let danger = ((0.5 - self.health) / 0.3).clamp(0.0, 1.0);
            let throb = if self.health < 0.25 { 0.65 + 0.35 * (t * 9.0).sin() } else { 1.0 };
            if self.dota && p.x > 0.5 {
                let blue = Light(30.0, 90.0, 255.0);
                bar(self.mana, blue, blue.dim(0.06))
            } else {
                let color = team.fade(red, danger).dim(throb);
                // What's missing stays dark at first, but not when it matters.
                bar(self.health, color, color.dim(0.08 + 0.42 * danger))
            }
        };
        if self.burning > 0.0 {
            let flicker = 0.55 + 0.45 * (t * 13.0 + p.x * 21.0).sin() * (t * 7.0 + p.y * 17.0).cos();
            c = c.fade(Light(255.0, 95.0, 0.0).dim(flicker), 0.35 + 0.6 * self.burning);
        }
        if let Some((bomb, since)) = self.bomb {
            let after = ago(Some(since));
            c = match bomb {
                Bomb::Planted => {
                    // Beeps faster and faster, like the real one.
                    let k = (after / FUSE).min(1.0);
                    let beeps = after * (1.0 + 1.5 * k);
                    let blink = (-(beeps.fract() * 5.0)).exp();
                    c.dim(0.45).fade(red, blink)
                }
                Bomb::Defused => c.fade(Light(90.0, 200.0, 255.0), (1.0 - after / 4.0).max(0.0)),
                Bomb::Exploded => c.fade(Light(255.0, 120.0, 20.0), (1.0 - after / 3.0).max(0.0)),
            };
        }
        c = c.fade(red, 0.7 * left(self.hurt, 0.35));
        c = c.fade(Light(255.0, 235.0, 170.0), left(self.killed, 0.7));
        c.fade(Light(255.0, 255.0, 255.0), self.blind.clamp(0.0, 1.0)).into()
    }
}

/// Everything that games say at the moment.
#[derive(Clone, Debug, Default)]
pub struct Now {
    valve: Match,
    moods: Vec<(Game, Mood)>,
    kit: Kit,
}

/// Shared between whoever hears about games and the lights.
#[derive(Debug, Default)]
pub struct Arena(RwLock<Arc<Now>>);

impl Arena {
    pub fn get(&self) -> Arc<Now> {
        self.0.read().unwrap().clone()
    }

    fn change<T>(&self, f: impl FnOnce(&mut Now) -> T) -> T {
        f(Arc::make_mut(&mut self.0.write().unwrap()))
    }

    /// Takes in a report of one of Valve's games. False if it doesn't have the
    /// secret.
    pub fn report(&self, json: &Value, token: &str) -> bool {
        self.change(|n| n.valve.report(json, token))
    }

    /// Takes in what another game said.
    pub fn tell<T>(&self, game: Game, f: impl FnOnce(&mut Mood) -> T) -> T {
        self.change(|n| {
            let i = n.moods.iter().position(|m| m.0 == game).unwrap_or_else(|| {
                n.moods.push((game, Mood::default()));
                n.moods.len() - 1
            });
            f(&mut n.moods[i].1)
        })
    }

    pub fn kit<T>(&self, f: impl FnOnce(&mut Kit) -> T) -> T {
        self.change(|n| f(&mut n.kit))
    }
}

impl Now {
    /// Whether there is something to show.
    pub fn is_on(&self) -> bool {
        self.valve.is_on() || self.moods.iter().any(|m| m.1.is_on()) || self.kit.is_on()
    }

    pub fn is_on_for(&self, game: Game) -> bool {
        self.moods.iter().any(|m| m.0 == game && m.1.is_on())
    }
}

/// Where the lights begin and end: left, top, right and bottom.
pub type Span = [f32; 4];

pub fn span(points: impl IntoIterator<Item = Point>) -> Span {
    points.into_iter().fold([1.0, 1.0, 0.0, 0.0], |s, p| [s[0].min(p.x), s[1].min(p.y), s[2].max(p.x), s[3].max(p.y)])
}

enum Shown {
    Valve,
    Mood(usize),
    Kit(Picture),
}

/// One moment of a game.
pub struct Scenery {
    now: Arc<Now>,
    shown: Shown,
    span: Span,
    time: Instant,
    t: f32,
}

impl Scenery {
    pub fn new(arena: &Arena, span: Span, place: Place, t: f32) -> Scenery {
        let now = arena.get();
        let shown = match now.moods.iter().position(|m| m.1.is_on()) {
            _ if now.valve.is_on() => Shown::Valve,
            Some(i) => Shown::Mood(i),
            // The app notices a moment later that a game is gone. Until then
            // nothing should go dark.
            None => match now.moods.iter().position(|m| m.1.is_fading()) {
                Some(i) if !now.kit.is_on() => Shown::Mood(i),
                _ => Shown::Kit(now.kit.picture(place)),
            },
        };
        Scenery { now, shown, span, time: Instant::now(), t }
    }

    pub fn at(&self, p: Point) -> Rgb {
        // Bars go from the lowest light to the highest.
        let [left, top, right, bottom] = self.span;
        let part = |v: f32, from: f32, to: f32| if to - from > 0.02 { (v - from) / (to - from) } else { 0.5 };
        let p = Point { x: part(p.x, left, right), y: part(p.y, top, bottom) };
        match &self.shown {
            Shown::Valve => self.now.valve.at(p, self.time, self.t),
            Shown::Mood(i) => self.now.moods[*i].1.at(p, self.time, self.t),
            Shown::Kit(picture) => picture.at(p),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cs2(health: u32, kills: u32) -> Value {
        json!({
            "provider": {"name": "Counter-Strike: Global Offensive", "appid": 730, "steamid": "7656"},
            "map": {"phase": "live", "name": "de_dust2"}, "round": {"phase": "live"},
            "player": {"steamid": "7656", "team": "CT", "activity": "playing",
                "state": {"health": health, "armor": 0, "flashed": 0, "smoked": 0, "burning": 0},
                "match_stats": {"kills": kills, "deaths": 0}},
            "auth": {"token": "secret"}
        })
    }
    const LOW: Point = Point { x: 0.3, y: 0.95 };
    const HIGH: Point = Point { x: 0.3, y: 0.1 };

    fn look(m: &Match, p: Point, later: f32) -> Rgb {
        m.at(p, Instant::now() + Duration::from_secs_f32(later), 0.0)
    }

    #[test]
    fn follows_counter_strike() {
        let mut m = Match::default();
        assert!(!m.is_on());
        assert!(!m.report(&cs2(100, 0), "other"), "only the game knows the secret");
        assert!(m.report(&cs2(100, 0), "secret") && m.is_on());
        assert_eq!(look(&m, HIGH, 1.0), Rgb(40, 110, 255));
        m.report(&cs2(50, 0), "secret");
        assert_eq!((look(&m, LOW, 1.0), look(&m, HIGH, 1.0)), (Rgb(40, 110, 255), Rgb(3, 9, 20)));
        assert!(look(&m, LOW, 0.0).0 > 150, "being hit flashes red");
        m.report(&cs2(50, 1), "secret");
        assert!(look(&m, HIGH, 0.0).1 > 200, "a kill flashes");

        let mut flashed = cs2(50, 1);
        flashed["player"]["state"]["flashed"] = 255.into();
        m.report(&flashed, "secret");
        assert_eq!(look(&m, HIGH, 2.0), Rgb(255, 255, 255));

        let mut planted = cs2(50, 1);
        planted["round"]["bomb"] = "planted".into();
        m.report(&planted, "secret");
        assert!(look(&m, HIGH, 0.0).0 > 200);

        // Somebody else is on screen after dying: no flash for their kills.
        let mut watching = cs2(100, 9);
        watching["player"]["steamid"] = "1".into();
        m.report(&watching, "secret");
        let c = look(&m, HIGH, 2.0);
        assert!(c.0 < 60 && c.2 < 60, "{c:?}");
        m.report(&json!({"provider": {"appid": 730}, "player": {"activity": "menu"}, "auth": {"token": "secret"}}), "secret");
        assert!(!m.is_on());
    }

    #[test]
    fn follows_dota() {
        let mut m = Match::default();
        let report = json!({
            "provider": {"name": "Dota 2", "appid": 570}, "map": {"game_state": "DOTA_GAMERULES_STATE_GAME_IN_PROGRESS"},
            "player": {"team_name": "radiant", "kills": 3}, "hero": {"alive": true, "health_percent": 100, "mana_percent": 50},
            "auth": {"token": "secret"}
        });
        m.report(&report, "secret");
        assert!(m.is_on());
        assert_eq!(look(&m, HIGH, 1.0), Rgb(60, 230, 60));
        let mana = |y| look(&m, Point { x: 0.8, y }, 1.0).2;
        assert!(mana(0.9) == 255 && mana(0.1) < 30);
    }

    #[test]
    fn one_game_at_a_time() {
        let arena = Arena::default();
        let color = |place| Scenery::new(&arena, [0.0, 0.0, 1.0, 1.0], place, 0.0).at(HIGH);
        assert!(!arena.get().is_on() && color(Place::Room) == Rgb(0, 0, 0));
        arena.kit(|k| k.packet(b"ILUMKIT1\x01\0\0\0\x01\x01\x01\0\x09\x08\xff"));
        assert_eq!((arena.get().is_on(), color(Place::Mouse)), (true, Rgb(9, 8, 255)));
        arena.tell(Game::Minecraft, |m| crate::mood::minecraft(m, &json!({"alive": true, "percentage": 1.0})));
        assert!(arena.get().is_on_for(Game::Minecraft) && color(Place::Mouse) == Rgb(255, 25, 15));
        arena.report(&cs2(100, 0), "secret");
        assert_eq!(color(Place::Room).2, 255);
        assert_eq!(span([HIGH, LOW]), [0.3, 0.1, 0.3, 0.95]);
    }

    #[test]
    fn knows_installed_games() {
        let who = |t: &str| Game::ALL.iter().copied().find(|g| g.is_called(t));
        assert_eq!(who("F1® 25"), Some(Game::F1));
        assert_eq!(who("Forza Horizon 5"), Some(Game::Forza));
        assert_eq!(who("Rocket League®"), Some(Game::RocketLeague));
        assert_eq!(who("Euro Truck Simulator 2"), Some(Game::Trucks));
        assert_eq!((who("DiRT Rally 2.0"), who("DIRT 5")), (Some(Game::Dirt), None));
        assert_eq!((who("Assetto Corsa Competizione"), who("Automobilista")), (Some(Game::Simulators), None));
        assert_eq!(who("Hades"), None);
    }

    #[test]
    fn writes_what_games_read() {
        let text = Game::Cs2.config(1234, "abc");
        assert!(text.contains("\"uri\" \"http://127.0.0.1:1234/\"") && text.contains("\"token\" \"abc\"") && text.contains("\"player_state\" \"1\""));
        assert_eq!(text.matches('{').count(), text.matches('}').count());
    }
}
