//! What a game says about itself, boiled down to what lights can show: a color,
//! how full a bar is, and flashes. Reads what each game sends.

use crate::effect::{Light, Point};
use illuminant_client::Rgb;
use serde_json::Value;
use std::time::{Duration, Instant};

const RED: Light = Light(255.0, 20.0, 10.0);
const AMBER: Light = Light(255.0, 120.0, 0.0);
const GOLD: Light = Light(255.0, 235.0, 170.0);
const WHITE: Light = Light(255.0, 255.0, 255.0);

#[derive(Clone, Debug)]
struct Flash {
    color: Light,
    since: Instant,
    seconds: f32,
    strength: f32,
    /// Glitters instead of lighting up all at once.
    glitter: bool,
}

#[derive(Clone, Debug)]
pub struct Mood {
    heard: Option<Instant>,
    /// Without news for this long, the game has closed.
    lasts: Duration,
    on: bool,
    color: Light,
    /// Right of this point, from 0 to 1, it has another color.
    second: Option<(Light, f32)>,
    /// How far up the lights are on.
    bar: Option<f32>,
    /// The bar goes from green to red, like a rev counter.
    revs: bool,
    /// Throbs per second.
    beat: f32,
    dark: bool,
    /// Indicators on the left and on the right.
    sides: [bool; 2],
    flashes: Vec<Flash>,
    /// The last value of what is being watched for changes, and the highest.
    was: Option<f32>,
    high: f32,
    /// What several reports only say together.
    flag: Option<Light>,
}

impl Default for Mood {
    fn default() -> Mood {
        Mood {
            heard: None,
            lasts: Duration::from_secs(12),
            on: false,
            color: WHITE,
            second: None,
            bar: None,
            revs: false,
            beat: 0.0,
            dark: false,
            sides: [false; 2],
            flashes: vec![],
            was: None,
            high: 0.0,
            flag: None,
        }
    }
}

impl Mood {
    /// Whether there is something to show.
    pub fn is_on(&self) -> bool {
        self.on && self.heard.is_some_and(|h| h.elapsed() < self.lasts)
    }

    /// Whether it stopped talking just now, without saying goodbye.
    pub fn is_fading(&self) -> bool {
        self.on && self.heard.is_some_and(|h| h.elapsed() < self.lasts + Duration::from_secs(3))
    }

    /// The game closed or went back to its menu.
    pub fn end(&mut self) {
        *self = Mood::default();
    }

    fn hear(&mut self, on: bool, lasts: u64) {
        if !on {
            self.end();
        }
        (self.on, self.heard, self.lasts) = (on, Some(Instant::now()), Duration::from_secs(lasts));
    }

    fn flash(&mut self, color: Light, seconds: f32, strength: f32) {
        self.flashes.retain(|f| f.since.elapsed().as_secs_f32() < f.seconds);
        self.flashes.push(Flash { color, since: Instant::now(), seconds, strength, glitter: false });
        if self.flashes.len() > 6 {
            self.flashes.remove(0);
        }
    }

    fn glitter(&mut self, color: Light, seconds: f32) {
        self.flash(color, seconds, 1.0);
        self.flashes.iter_mut().last().unwrap().glitter = true;
    }

    /// Remembers a value. Returns by how much it changed.
    fn watch(&mut self, now: f32) -> f32 {
        now - self.was.replace(now).unwrap_or(now)
    }

    /// The color at a point, where 0 to 1 is from the first light to the last.
    pub(crate) fn at(&self, p: Point, now: Instant, t: f32) -> Rgb {
        let height = 1.0 - p.y;
        let mut c = match self.second {
            Some((second, split)) if p.x > split => second,
            _ => self.color,
        };
        if self.revs {
            c = if height < 0.6 { Light(0.0, 220.0, 40.0).fade(AMBER, height / 0.6) } else { AMBER.fade(RED, ((height - 0.6) / 0.25).min(1.0)) };
        }
        if self.dark {
            c = Light(90.0, 90.0, 110.0).dim(0.25);
        } else if self.bar.is_some_and(|b| height > b + 0.02) {
            c = c.dim(0.08);
        }
        if self.beat > 0.0 {
            c = c.dim(0.6 + 0.4 * (t * self.beat * std::f32::consts::TAU).cos());
        }
        if let Some(flag) = self.flag {
            c = c.fade(flag, if (t * 2.5).fract() < 0.5 { 1.0 } else { 0.25 });
        }
        if (self.sides[0] && p.x < 0.34) || (self.sides[1] && p.x > 0.66) {
            c = AMBER;
        }
        for f in &self.flashes {
            let left = 1.0 - now.saturating_duration_since(f.since).as_secs_f32() / f.seconds;
            if left <= 0.0 {
                continue;
            }
            let k = if f.glitter {
                let sparkle = ((p.x * 91.0 + p.y * 57.0).sin() * 437.0 + t * 5.0).sin();
                (left * 1.5).min(1.0) * (0.55 + 0.45 * sparkle)
            } else {
                left
            };
            c = c.fade(f.color, (k * f.strength).clamp(0.0, 1.0));
        }
        c.into()
    }

    fn revving(&mut self, now: f32, idle: f32, max: f32) {
        if max <= idle || !now.is_finite() {
            return;
        }
        self.revs = true;
        let k = ((now - idle * 0.8) / (max - idle * 0.8)).clamp(0.0, 1.0);
        self.bar = Some(k);
        // Time to change gears.
        self.beat = if k > 0.94 { 9.0 } else { 0.0 };
    }
}

fn number(v: &Value) -> Option<f32> {
    v.as_f64().map(|n| n as f32)
}

/// A color as games write it: "0C88FC", with or without #.
fn hex(v: &Value) -> Option<Light> {
    let n = u32::from_str_radix(v.as_str()?.trim_start_matches('#').get(..6)?, 16).ok()?;
    let c = [(n >> 16) as f32, (n >> 8 & 255) as f32, (n & 255) as f32];
    // Team colors are made for a screen; lights need them stronger.
    let low = c.iter().copied().fold(255.0, f32::min) * 0.7;
    c.iter().any(|x| *x > 40.0).then_some(Light(c[0] - low, c[1] - low, c[2] - low))
}

/// Rocket League's Stats API: one event out of its stream.
pub fn rocket_league(m: &mut Mood, event: &Value) {
    // Some versions put the data into a text of its own.
    let text = event["Data"].as_str().and_then(|t| serde_json::from_str::<Value>(t).ok());
    let data = text.as_ref().unwrap_or(&event["Data"]);
    let (blue, orange) = (Light(0.0, 90.0, 255.0), Light(255.0, 90.0, 0.0));
    let team = |m: &Mood, n: &Value| match n.as_u64() {
        Some(1) => m.second.map_or(orange, |s| s.0),
        _ => m.color,
    };
    let start = |m: &mut Mood| {
        if !m.on {
            m.end();
            (m.color, m.second) = (blue, Some((orange, 0.5)));
        }
        m.hear(true, 20);
    };
    match event["Event"].as_str().unwrap_or("") {
        "MatchDestroyed" => m.end(),
        "MatchCreated" | "MatchInitialized" => start(m),
        "UpdateState" => {
            start(m);
            let game = &data["Game"];
            let side = |n: u64| game["Teams"].as_array().and_then(|t| t.iter().find(|t| t["TeamNum"].as_u64() == Some(n)));
            let score = |n: u64| side(n).and_then(|t| number(&t["Score"])).unwrap_or(0.0);
            let color = |n: u64, or: Light| side(n).and_then(|t| hex(&t["ColorPrimary"])).unwrap_or(or);
            // Who is ahead gets more of the lights.
            let split = 0.5 + ((score(0) - score(1)) * 0.08).clamp(-0.3, 0.3);
            m.color = color(0, blue);
            m.second = Some((color(1, orange), split));
            let last = game["TimeSeconds"].as_f64().is_some_and(|t| t > 0.0 && t <= 10.0);
            let over = game["bOvertime"].as_bool() == Some(true);
            let ended = game["bHasWinner"].as_bool() == Some(true);
            m.beat = if ended {
                0.0
            } else if over {
                0.5
            } else if last {
                1.0
            } else {
                0.0
            };
        }
        "GoalScored" => {
            start(m);
            let color = team(m, &data["Scorer"]["TeamNum"]);
            m.flash(color, 5.0, 1.0);
            m.glitter(WHITE, 2.5);
        }
        "MatchEnded" => {
            start(m);
            let color = team(m, &data["WinnerTeamNum"]);
            m.flash(color, 10.0, 1.0);
            m.glitter(GOLD, 6.0);
        }
        "StatfeedEvent" => {
            start(m);
            match data["EventName"].as_str().unwrap_or("") {
                "Demolish" | "Demolition" => m.flash(Light(255.0, 60.0, 0.0), 0.8, 1.0),
                "Save" | "EpicSave" => m.flash(WHITE, 0.7, 0.8),
                _ => (),
            }
        }
        _ => (),
    }
}

/// The "HP Output" mod for Minecraft.
pub fn minecraft(m: &mut Mood, json: &Value) {
    let Some(health) = number(&json["percentage"]) else { return };
    // It says something every five seconds, but not while the game is paused.
    m.hear(true, 12);
    m.color = Light(255.0, 25.0, 15.0);
    m.dark = json["alive"].as_bool() == Some(false);
    m.bar = Some(health.clamp(0.0, 1.0));
    m.beat = if health < 0.25 && !m.dark { 1.6 } else { 0.0 };
    let change = m.watch(health);
    if change < -0.001 {
        m.flash(WHITE, 0.35, 0.8);
    } else if change > 0.04 {
        m.flash(Light(255.0, 120.0, 190.0), 0.6, 0.6);
    }
}

fn at<const N: usize>(b: &[u8], i: usize) -> Option<[u8; N]> {
    b.get(i..i + N)?.try_into().ok()
}
fn f32_at(b: &[u8], i: usize) -> Option<f32> {
    at(b, i).map(f32::from_le_bytes).filter(|f| f.is_finite())
}
fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    at(b, i).map(u16::from_le_bytes)
}

/// Forza's "Data Out". All of its versions start the same way.
pub fn forza(m: &mut Mood, b: &[u8]) {
    let (Some(racing), Some(max), Some(idle), Some(now)) = (at(b, 0).map(i32::from_le_bytes), f32_at(b, 8), f32_at(b, 12), f32_at(b, 16)) else { return };
    if b.len() < 232 {
        return;
    }
    m.hear(racing != 0 && max > 0.0, 3);
    if m.on {
        m.revving(now, idle, max);
    }
}

/// F1 23 to F1 25, including the 2026 season.
pub fn f1(m: &mut Mood, b: &[u8]) {
    const HEAD: usize = 29;
    let (Some(format), Some(kind), Some(me)) = (u16_at(b, 0), b.get(6), b.get(27)) else { return };
    if !(2023..2040).contains(&format) || *me >= 24 {
        return;
    }
    let me = *me as usize;
    match kind {
        6 => {
            let size = if format >= 2026 { 59 } else { 60 };
            let car = HEAD + me * size;
            let (Some(rpm), Some(lights)) = (u16_at(b, car + 16), b.get(car + 19)) else { return };
            m.hear(true, 3);
            // The game's own shift lights know best when to change gears.
            let k = if m.high > 0.0 { (rpm as f32 / m.high).min(1.0) * 0.5 } else { 0.0 } + (*lights).min(100) as f32 / 200.0;
            m.revs = true;
            m.bar = Some(k);
            m.beat = if *lights >= 96 { 9.0 } else { 0.0 };
        }
        7 => {
            let size = if format >= 2026 { 59 } else { 55 };
            let car = HEAD + me * size;
            let (Some(max), Some(flag)) = (u16_at(b, car + 17), b.get(car + 28)) else { return };
            m.high = max as f32;
            m.flag = match flag {
                1 => Some(Light(0.0, 255.0, 60.0)),
                2 => Some(Light(0.0, 60.0, 255.0)),
                3 => Some(Light(255.0, 200.0, 0.0)),
                4 => Some(RED),
                _ => None,
            };
        }
        _ => (),
    }
}

/// OutGauge, which BeamNG.drive took over from Live for Speed.
pub fn outgauge(m: &mut Mood, b: &[u8]) {
    if b.len() != 92 && b.len() != 96 {
        return;
    }
    let (Some(rpm), Some(lamps), Some(brake)) = (f32_at(b, 16), at(b, 44).map(u32::from_le_bytes), f32_at(b, 52)) else { return };
    m.hear(true, 3);
    // It doesn't say how fast the engine may turn, so that is learned.
    m.high = m.high.max(rpm).max(6000.0);
    m.revving(rpm, 700.0, m.high * 1.02);
    if lamps & 1 != 0 {
        m.beat = 9.0;
    } else if brake > 0.05 {
        m.beat = 0.0;
    }
    let warning = lamps & 1 << 7 != 0;
    m.sides = [warning || lamps & 1 << 5 != 0, warning || lamps & 1 << 6 != 0];
}

/// The DiRT games, with everything they offer: 66 numbers.
pub fn dirt(m: &mut Mood, b: &[u8]) {
    // (Both in tens of turns per minute)
    let (Some(rpm), Some(max), Some(idle)) = (f32_at(b, 37 * 4), f32_at(b, 63 * 4), f32_at(b, 64 * 4)) else { return };
    m.hear(max > 0.0, 3);
    if m.on {
        m.revving(rpm, idle, max);
    }
}

/// What our helper reads out of racing simulators (`kits/race.c`).
pub fn race(m: &mut Mood, b: &[u8]) {
    let (Some(b"ILRACE1\0"), Some(rpm), Some(max), Some(on), Some(flag)) = (b.get(..8), f32_at(b, 8), f32_at(b, 12), b.get(16), b.get(17)) else { return };
    m.hear(*on != 0, 3);
    if !m.on {
        return;
    }
    // Where the highest isn't known, it is learned.
    m.high = if max > 1000.0 { max } else { m.high.max(rpm).max(6000.0) };
    m.revving(rpm, m.high * 0.12, m.high);
    m.flag = [
        None,
        Some(Light(0.0, 255.0, 60.0)),
        Some(Light(0.0, 60.0, 255.0)),
        Some(Light(255.0, 200.0, 0.0)),
        Some(RED),
        Some(WHITE),
        Some(Light(90.0, 0.0, 120.0)),
    ]
    .get(*flag as usize)
    .copied()
    .flatten();
}

/// What our own plugin for Euro and American Truck Simulator sends.
pub fn truck(m: &mut Mood, b: &[u8]) {
    let (Some(b"ILTRUCK1"), Some(flags), Some(speed), Some(limit)) = (b.get(..8), b.get(8), f32_at(b, 12), f32_at(b, 16)) else { return };
    let is = |bit: u8| flags & 1 << bit != 0;
    m.hear(is(0), 3);
    if !m.on {
        return;
    }
    let (left, right, brake, reverse, warning, beacon) = (is(1), is(2), is(3), is(4), is(5), is(6));
    m.color = if brake {
        RED
    } else if reverse {
        WHITE
    } else if limit > 1.0 && speed.abs() > limit + 1.5 {
        Light(255.0, 60.0, 0.0)
    } else {
        Light(40.0, 90.0, 200.0)
    };
    m.sides = [left, right];
    m.beat = if warning {
        2.0
    } else if beacon {
        1.0
    } else {
        0.0
    };
}

/// Elite Dangerous keeps `Status.json` up to date.
pub fn elite(m: &mut Mood, json: &Value) {
    let flags = json["Flags"].as_u64().unwrap_or(0);
    let is = |bit: u32| flags & 1 << bit != 0;
    // It only changes when something happens.
    m.hear(flags != 0, 1200);
    if !m.on {
        return;
    }
    let (docked, landed, shields, supercruise, hot, danger, interdicted) = (is(0), is(1), is(3), is(4), is(20), is(22), is(23));
    let (charging, low_fuel, jumping) = (is(17), is(19), is(30));
    let orange = Light(255.0, 85.0, 0.0);
    (m.color, m.beat) = if interdicted {
        (Light(255.0, 0.0, 80.0), 3.0)
    } else if hot {
        (Light(255.0, 45.0, 0.0), 3.0)
    } else if jumping {
        (Light(120.0, 190.0, 255.0), 2.5)
    } else if danger {
        (RED, 1.5)
    } else if charging {
        (Light(0.0, 130.0, 255.0), 1.5)
    } else if low_fuel {
        (Light(255.0, 170.0, 0.0), 0.5)
    } else if supercruise {
        (Light(30.0, 110.0, 255.0), 0.0)
    } else if docked || landed {
        (orange.dim(0.45), 0.0)
    } else {
        (orange, 0.0)
    };
    // (Only a ship in space can lose its shields)
    let up = if shields || docked || landed || !is(24) { 1.0 } else { 0.0 };
    let change = m.watch(up);
    if change < 0.0 {
        m.flash(WHITE, 1.2, 1.0);
    } else if change > 0.0 {
        m.flash(Light(0.0, 180.0, 255.0), 1.5, 0.9);
    }
}

/// War Thunder's local page: `/indicators` and `/state`.
pub fn war_thunder(m: &mut Mood, indicators: &Value, state: &Value) {
    let there = |v: &Value| v["valid"].as_bool() == Some(true);
    let tank = matches!(indicators["army"].as_str(), Some("tank" | "ground"));
    if !there(indicators) || (!tank && !there(state)) {
        return m.hear(false, 3);
    }
    m.hear(true, 3);
    if tank {
        m.color = Light(150.0, 220.0, 30.0);
        if let (Some(crew), Some(all)) = (number(&indicators["crew_current"]), number(&indicators["crew_total"])) {
            m.bar = Some(crew / all.max(1.0));
            m.beat = if crew <= 2.0 && all > 2.0 { 1.5 } else { 0.0 };
            if m.watch(crew) < 0.0 {
                m.flash(RED, 0.8, 1.0);
            }
        }
        return;
    }
    let throttle = number(&state["throttle 1, %"]).unwrap_or(0.0);
    let load = number(&state["Ny"]).unwrap_or(1.0).abs();
    let burning = throttle > 100.0;
    let color = if burning { Light(255.0, 110.0, 10.0) } else { Light(40.0, 140.0, 255.0) };
    // Turns red in tight turns, as it gets hard on the pilot.
    m.color = color.fade(RED, ((load - 5.0) / 4.0).clamp(0.0, 1.0));
    m.bar = Some(throttle / 100.0);
}

/// tosu, which reads osu! and answers on this computer.
pub fn osu(m: &mut Mood, json: &Value) {
    let playing = json["state"]["name"].as_str() == Some("play");
    if !playing {
        return m.hear(false, 3);
    }
    m.hear(true, 3);
    let play = &json["play"];
    m.color = Light(255.0, 60.0, 150.0);
    m.dark = play["failed"].as_bool() == Some(true);
    let health = number(&play["healthBar"]["normal"]).unwrap_or(100.0) / 100.0;
    m.bar = Some(health.clamp(0.0, 1.0));
    m.beat = if health < 0.25 { 2.0 } else { 0.0 };
    let combo = number(&play["combo"]["current"]).unwrap_or(0.0);
    let change = m.watch(combo);
    if change > 0.0 {
        m.flash(WHITE, 0.18, 0.35);
        if (combo / 100.0) as u32 > ((combo - change) / 100.0) as u32 {
            m.glitter(GOLD, 1.5);
        }
    } else if change < 0.0 {
        m.flash(RED, 0.4, 0.8);
    }
}

/// One line of Team Fortress 2's console, for the player called `me`.
pub fn tf2(m: &mut Mood, line: &str, me: &str) {
    let line = line.trim();
    if line.starts_with("Disconnect")
        || line.starts_with("Server shutting down")
        || line.starts_with("Connection failed")
        || line.starts_with("Lobby destroyed")
    {
        return m.end();
    }
    if line.starts_with("Connected to ") || line.starts_with("Map: ") {
        m.hear(true, 900);
        m.color = Light(255.0, 95.0, 15.0);
        return;
    }
    // Chat looks like "NAME :  text", so nobody can pretend to have been killed.
    if line.contains(" :  ") || me.is_empty() {
        return;
    }
    let Some((killer, rest)) = line.split_once(" killed ") else {
        if line.strip_prefix(me).is_some_and(|r| r == " suicided.") {
            m.hear(true, 900);
            m.flash(RED, 1.5, 1.0);
        }
        return;
    };
    let Some((victim, how)) = rest.rsplit_once(" with ") else { return };
    m.hear(true, 900);
    m.color = Light(255.0, 95.0, 15.0);
    if killer == me {
        if how.ends_with("(crit)") {
            m.glitter(Light(120.0, 255.0, 60.0), 1.4);
        } else {
            m.flash(GOLD, 0.8, 1.0);
        }
    } else if victim == me {
        m.flash(RED, 1.8, 1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn look(m: &Mood, x: f32, y: f32, later: f32) -> Rgb {
        m.at(Point { x, y }, Instant::now() + Duration::from_secs_f32(later), 0.0)
    }

    #[test]
    fn follows_rocket_league() {
        let mut m = Mood::default();
        let state = |blue: u32, orange: u32| {
            json!({"Players": [], "Game": {"TimeSeconds": 200, "bOvertime": false, "Teams": [
            {"TeamNum": 0, "Score": blue, "ColorPrimary": "0C88FC"}, {"TeamNum": 1, "Score": orange, "ColorPrimary": "FC7C0C"}]}})
        };
        rocket_league(&mut m, &json!({"Event": "UpdateState", "Data": state(0, 0)}));
        assert!(m.is_on());
        let (left, right) = (look(&m, 0.45, 0.5, 0.0), look(&m, 0.55, 0.5, 0.0));
        assert!(left.2 > 200 && left.0 < 20 && right.0 > 200 && right.2 < 20, "{left:?} {right:?}");
        // Data as text, and blue is ahead
        rocket_league(&mut m, &json!({"Event": "UpdateState", "Data": state(3, 0).to_string()}));
        assert_eq!(look(&m, 0.55, 0.5, 0.0), left);
        rocket_league(&mut m, &json!({"Event": "GoalScored", "Data": {"Scorer": {"Name": "a", "TeamNum": 1}}}));
        assert!(look(&m, 0.1, 0.5, 2.6).0 > 100, "orange scored");
        rocket_league(&mut m, &json!({"Event": "MatchDestroyed", "Data": {}}));
        assert!(!m.is_on());
    }

    #[test]
    fn follows_minecraft() {
        let mut m = Mood::default();
        minecraft(&mut m, &json!({"alive": true, "health": 10.0, "maxHealth": 20.0, "percentage": 0.5}));
        assert!(m.is_on() && look(&m, 0.5, 0.9, 1.0).0 == 255 && look(&m, 0.5, 0.1, 1.0).0 < 30);
        minecraft(&mut m, &json!({"alive": true, "percentage": 0.4, "damage": 2.0}));
        assert!(look(&m, 0.5, 0.1, 0.0).1 > 150, "being hit flashes");
        minecraft(&mut m, &json!({"alive": false, "percentage": 0.0}));
        assert!(look(&m, 0.5, 0.9, 1.0).0 < 40);
        minecraft(&mut Mood::default(), &json!([1]));
    }

    #[test]
    fn follows_cars() {
        let mut m = Mood::default();
        let mut p = vec![0u8; 324];
        for (at, v) in [(8, 8000.0f32), (12, 800.0), (16, 4400.0)] {
            p[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        forza(&mut m, &p);
        assert!(!m.is_on(), "still in the menu");
        p[0] = 1;
        forza(&mut m, &p);
        let green = look(&m, 0.5, 0.95, 0.0);
        assert!(m.is_on() && green.1 > 180 && green.0 < 60 && look(&m, 0.5, 0.05, 0.0).0 < 30);
        for n in 0..p.len() {
            forza(&mut Mood::default(), &p[..n]);
        }

        // Sizes as in EA's specification
        for (format, cars, telemetry, status) in [(2025u16, 22, 60, 55), (2026, 24, 59, 59)] {
            let mut m = Mood::default();
            let mut head = vec![0u8; 29];
            head[..2].copy_from_slice(&format.to_le_bytes());
            head[27] = 3;
            let mut b = head.clone();
            b.resize(29 + cars * status, 0);
            b[6] = 7;
            let car = 29 + 3 * status;
            b[car + 17..car + 19].copy_from_slice(&13000u16.to_le_bytes());
            b[car + 28] = 2;
            f1(&mut m, &b);
            assert!(!m.is_on(), "only telemetry means driving");
            let mut b = head;
            b.resize(29 + cars * telemetry + 3, 0);
            b[6] = 6;
            let car = 29 + 3 * telemetry;
            b[car + 16..car + 18].copy_from_slice(&13000u16.to_le_bytes());
            b[car + 19] = 50;
            f1(&mut m, &b);
            assert!(m.is_on() && (m.bar.unwrap() - 0.75).abs() < 0.01);
            assert_eq!(look(&m, 0.5, 0.9, 0.0), Rgb(0, 60, 255), "blue flag");
            for n in 0..b.len() {
                f1(&mut Mood::default(), &b[..n]);
            }
        }

        let mut m = Mood::default();
        let mut b = vec![0u8; 264];
        for (at, v) in [(37, 400.0f32), (63, 800.0), (64, 100.0)] {
            b[at * 4..at * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        dirt(&mut m, &b[..64]);
        assert!(!m.is_on(), "it has to send all of it");
        dirt(&mut m, &b);
        assert!(m.is_on() && look(&m, 0.5, 0.9, 0.0).1 > 150 && look(&m, 0.5, 0.05, 0.0).0 < 30);

        let mut m = Mood::default();
        let news = |rpm: f32, max: f32, on: u8, flag: u8| [&b"ILRACE1\0"[..], &rpm.to_le_bytes(), &max.to_le_bytes(), &[on, flag, 0, 0]].concat();
        race(&mut m, &news(7000.0, 8000.0, 1, 0));
        assert!(m.is_on() && look(&m, 0.5, 0.05, 0.0).0 < 30);
        race(&mut m, &news(7900.0, 8000.0, 1, 2));
        assert_eq!(look(&m, 0.5, 0.5, 0.0), Rgb(0, 60, 255));
        race(&mut m, &news(7900.0, 0.0, 1, 77));
        assert!(look(&m, 0.5, 0.05, 0.0).0 > 200);
        race(&mut m, &news(0.0, 0.0, 0, 0));
        assert!(!m.is_on());

        let mut m = Mood::default();
        let mut b = vec![0u8; 96];
        b[16..20].copy_from_slice(&3000f32.to_le_bytes());
        b[44] = 1 << 5;
        outgauge(&mut m, &b);
        assert_eq!(look(&m, 0.1, 0.1, 0.0), Rgb(255, 120, 0));
        assert!(look(&m, 0.9, 0.1, 0.0).0 < 30);
    }

    #[test]
    fn follows_trucks_ships_and_planes() {
        let mut m = Mood::default();
        let mut b = b"ILTRUCK1".to_vec();
        b.extend([0b1011, 0, 0, 0]);
        b.extend(20f32.to_le_bytes());
        b.extend(25f32.to_le_bytes());
        truck(&mut m, &b);
        assert_eq!((look(&m, 0.1, 0.5, 0.0), look(&m, 0.9, 0.5, 0.0)), (Rgb(255, 120, 0), Rgb(255, 20, 10)));
        b[8] = 0;
        truck(&mut m, &b);
        assert!(!m.is_on(), "paused");

        let mut m = Mood::default();
        let status = |f: u64| json!({"event": "Status", "Flags": f});
        elite(&mut m, &status(1 << 24 | 1 << 3));
        assert_eq!(look(&m, 0.5, 0.5, 0.0), Rgb(255, 85, 0));
        elite(&mut m, &status(1 << 24));
        assert_eq!(look(&m, 0.5, 0.5, 0.0), Rgb(255, 255, 255), "shields are gone");
        elite(&mut m, &status(0));
        assert!(!m.is_on());

        let mut m = Mood::default();
        war_thunder(&mut m, &json!({"valid": true, "army": "air"}), &json!({"valid": true, "throttle 1, %": 50, "Ny": 1.0}));
        assert_eq!(look(&m, 0.5, 0.9, 0.0), Rgb(40, 140, 255));
        assert!(look(&m, 0.5, 0.2, 0.0).2 < 30);
        war_thunder(&mut m, &json!({"valid": true, "army": "tank", "crew_total": 4, "crew_current": 4}), &json!({"valid": false}));
        war_thunder(&mut m, &json!({"valid": true, "army": "tank", "crew_total": 4, "crew_current": 3}), &json!({"valid": false}));
        assert!(m.is_on() && look(&m, 0.5, 0.9, 0.0).0 > 200);
        war_thunder(&mut m, &json!({"valid": false}), &json!({"valid": false}));
        assert!(!m.is_on());
    }

    #[test]
    fn follows_osu_and_team_fortress() {
        let mut m = Mood::default();
        let play =
            |combo: u32| json!({"state": {"number": 2, "name": "play"}, "play": {"failed": false, "healthBar": {"normal": 80.0}, "combo": {"current": combo}}});
        osu(&mut m, &play(50));
        osu(&mut m, &play(0));
        assert!(m.is_on() && look(&m, 0.5, 0.9, 0.0).2 < 70, "a miss flashes red");
        osu(&mut m, &json!({"state": {"name": "resultScreen"}}));
        assert!(!m.is_on());

        let mut m = Mood::default();
        tf2(&mut m, "Map: ctf_2fort", "nyk");
        assert!(m.is_on());
        let calm = look(&m, 0.5, 0.5, 0.0);
        tf2(&mut m, "bob :  nyk killed bob with scattergun.", "nyk");
        tf2(&mut m, "bob killed amy with rocketlauncher.", "nyk");
        assert_eq!(look(&m, 0.5, 0.5, 0.0), calm);
        tf2(&mut m, "nyk killed bob with scattergun.", "nyk");
        assert!(look(&m, 0.5, 0.5, 0.0).1 > 200);
        tf2(&mut m, "bob killed nyk with knife. (crit)", "nyk");
        assert_eq!(look(&m, 0.5, 0.5, 0.0), Rgb(255, 20, 10));
        tf2(&mut m, "Disconnect: Disconnect by user.", "nyk");
        assert!(!m.is_on());
    }
}
