//! Lights that show what happens in a game. Counter-Strike 2 and Dota 2 send
//! it themselves, as JSON, to programs on the same computer that ask for it
//! ("Game State Integration").

use crate::effect::{Light, Point};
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
}

impl Game {
    pub const ALL: [Game; 2] = [Game::Cs2, Game::Dota2];

    pub fn name(self) -> &'static str {
        match self {
            Game::Cs2 => "Counter-Strike 2",
            Game::Dota2 => "Dota 2",
        }
    }

    /// Its number on Steam.
    pub fn app(self) -> u32 {
        match self {
            Game::Cs2 => 730,
            Game::Dota2 => 570,
        }
    }

    /// Where its settings for this go, inside its own folder.
    pub fn folder(self) -> &'static str {
        match self {
            Game::Cs2 => "game/csgo/cfg",
            Game::Dota2 => "game/dota/cfg/gamestate_integration",
        }
    }

    pub const FILE: &'static str = "gamestate_integration_illuminant.cfg";

    /// Tells the game to report to `port`, with a secret that proves it's the game.
    pub fn config(self, port: u16, token: &str) -> String {
        let data: &[&str] = match self {
            Game::Cs2 => &["provider", "map", "round", "player_id", "player_state", "player_match_stats"],
            Game::Dota2 => &["provider", "map", "player", "hero"],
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
        self.dota = json["provider"]["appid"].as_u64() == Some(Game::Dota2.app() as u64);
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

/// The current match, shared between whoever hears about it and the lights.
#[derive(Debug, Default)]
pub struct Arena(RwLock<Arc<Match>>);

impl Arena {
    pub fn get(&self) -> Arc<Match> {
        self.0.read().unwrap().clone()
    }

    /// Takes in a report. False if it doesn't have the secret.
    pub fn report(&self, json: &Value, token: &str) -> bool {
        Arc::make_mut(&mut self.0.write().unwrap()).report(json, token)
    }
}

/// One moment of a match.
pub struct Scenery {
    game: Arc<Match>,
    span: (f32, f32),
    now: Instant,
    t: f32,
}

impl Scenery {
    pub fn new(arena: &Arena, span: (f32, f32), t: f32) -> Scenery {
        Scenery { game: arena.get(), span, now: Instant::now(), t }
    }
    pub fn at(&self, p: Point) -> Rgb {
        // Bars go from the lowest light to the highest.
        let (top, bottom) = self.span;
        let y = if bottom - top > 0.02 { (p.y - top) / (bottom - top) } else { 0.5 };
        self.game.at(Point { x: p.x, y }, self.now, self.t)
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
    fn writes_what_games_read() {
        let text = Game::Cs2.config(1234, "abc");
        assert!(text.contains("\"uri\" \"http://127.0.0.1:1234/\"") && text.contains("\"token\" \"abc\"") && text.contains("\"player_state\" \"1\""));
        assert_eq!(text.matches('{').count(), text.matches('}').count());
    }
}
