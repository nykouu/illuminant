//! SteelSeries GameSense: games say how lights should show their events, and
//! then only send numbers. This keeps both and works out the pictures.

use crate::kit::Place;
use crate::media::Picture;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

const W: usize = 22;
const H: usize = 6;

#[derive(Clone, Debug)]
struct Event {
    handlers: Vec<Value>,
    value: Option<f32>,
    /// Anything else that came with it.
    frame: Value,
    /// When the value changed: flashing starts there.
    changed: Instant,
    /// Counts up with every report, so that the newest is on top.
    turn: u64,
    /// Reported at least once.
    told: bool,
}

#[derive(Clone, Debug)]
struct Game {
    heard: Option<Instant>,
    lasts: Duration,
    events: BTreeMap<String, Event>,
}

#[derive(Clone, Debug, Default)]
pub struct Sense {
    games: BTreeMap<String, Game>,
    turns: u64,
}

/// An object, or a text that holds one. Both are allowed almost everywhere.
fn open(v: &Value) -> Value {
    v.as_str().and_then(|t| serde_json::from_str(t).ok()).unwrap_or_else(|| v.clone())
}

impl Sense {
    /// Answers a request. None if there is no such page.
    pub fn answer(&mut self, page: &str, body: &Value) -> Option<Value> {
        let page = page.split('?').next()?.trim_matches('/');
        if page == "supports_multiple_game_events" {
            return Some(json!({}));
        }
        if ![
            "game_event",
            "multiple_game_events",
            "game_heartbeat",
            "game_metadata",
            "register_game_event",
            "bind_game_event",
            "remove_game_event",
            "remove_game",
            "stop_game",
        ]
        .contains(&page)
        {
            return None;
        }
        let name = body["game"].as_str()?;
        if self.games.len() > 40 && !self.games.contains_key(name) {
            return None;
        }
        let game = self.games.entry(name.into()).or_insert_with(|| Game { heard: None, lasts: Duration::from_secs(15), events: BTreeMap::new() });
        let blank = || Event { handlers: vec![], value: None, frame: Value::Null, changed: Instant::now(), turn: 0, told: false };
        match page {
            "game_metadata" => {
                if let Some(ms) = body["deinitialize_timer_length_ms"].as_u64() {
                    game.lasts = Duration::from_millis(ms.clamp(1000, 60000));
                }
            }
            "game_heartbeat" => {
                // Nothing to keep alive before the first event
                if game.heard.is_some() {
                    game.heard = Some(Instant::now());
                }
            }
            "stop_game" => game.heard = None,
            "remove_game" => drop(self.games.remove(name)),
            "register_game_event" | "bind_game_event" | "remove_game_event" => {
                let event = body["event"].as_str()?;
                if page == "remove_game_event" {
                    game.events.remove(event);
                    return Some(json!({}));
                }
                if game.events.len() > 200 {
                    return None;
                }
                let e = game.events.entry(event.into()).or_insert_with(blank);
                if let Some(h) = body["handlers"].as_array() {
                    // (Screens and rumbling are of no use here.)
                    e.handlers = h.iter().map(open).filter(|h| h["mode"].is_string() && h["mode"] != "screen" && h["mode"] != "vibrate").collect();
                }
            }
            _ => {
                let one = [body.clone()];
                let all = if page == "game_event" { &one[..] } else { body["events"].as_array()? };
                for e in all {
                    let Some(event) = e["event"].as_str() else { continue };
                    let data = open(&e["data"]);
                    if game.events.len() > 200 {
                        break;
                    }
                    let event = game.events.entry(event.into()).or_insert_with(blank);
                    let value = data["value"].as_f64().or(data["value"].as_str().and_then(|v| v.parse().ok())).map(|v| v as f32);
                    if value.is_some() && value != event.value {
                        (event.value, event.changed) = (value, Instant::now());
                    }
                    if data["frame"].is_object() {
                        event.frame = data["frame"].clone();
                    }
                    self.turns += 1;
                    (event.turn, event.told) = (self.turns, true);
                }
                game.heard = Some(Instant::now());
            }
        }
        Some(json!({}))
    }

    /// The pictures of the game that spoke last.
    pub fn pictures(&self) -> Option<BTreeMap<Place, Picture>> {
        let on = |g: &&Game| g.heard.is_some_and(|h| h.elapsed() < g.lasts) && g.events.values().any(|e| e.told && !e.handlers.is_empty());
        let game = self.games.values().filter(on).max_by_key(|g| g.heard)?;
        let mut events: Vec<(&String, &Event)> = game.events.iter().filter(|e| e.1.told).collect();
        events.sort_by_key(|e| e.1.turn);
        let mut out: BTreeMap<Place, Picture> = BTreeMap::new();
        // Backgrounds first
        for behind in [true, false] {
            for (_, e) in &events {
                for h in &e.handlers {
                    if (h["mode"] == "partial-bitmap" || h["mode"] == "bitmap") == behind {
                        draw(e, h, &mut out);
                    }
                }
            }
        }
        Some(out)
    }
}

fn draw(e: &Event, h: &Value, out: &mut BTreeMap<Place, Picture>) {
    let mode = h["mode"].as_str().unwrap_or("");
    let kind = h["device-type"].as_str().unwrap_or("");
    let value = e.value.unwrap_or(0.0);
    let keys = matches!(kind, "keyboard" | "rgb-per-key-zones");
    if mode == "bitmap" || mode == "partial-bitmap" {
        let Some(map) = e.frame["bitmap"].as_array().filter(|m| m.len() == W * H && keys) else { return };
        let rgb = map.iter().flat_map(|c| [0, 1, 2].map(|i| c[i].as_f64().unwrap_or(0.0) as u8)).collect();
        out.insert(Place::Keyboard, Picture { w: W, h: H, rgb });
        return;
    }
    let color = if mode == "context-color" { h["context-frame-key"].as_str().and_then(|k| solid(&e.frame[k])) } else { color_for(&h["color"], value, 0) };
    let Some(mut color) = color else { return };
    // Off for half of the time
    let rate = &h["rate"];
    let often = in_range(&rate["frequency"], "frequency", value).unwrap_or(0.0).min(20.0);
    if often > 0.0 {
        let limit = in_range(&rate["repeat_limit"], "repeat_limit", value).unwrap_or(0.0);
        let turn = e.changed.elapsed().as_secs_f32() * often;
        if turn.fract() >= 0.5 && (limit <= 0.0 || turn < limit) {
            color = [0; 3];
        }
    }
    let zone = h["zone"].as_str().unwrap_or("");
    if keys {
        let cells: Vec<usize> = match h["custom-zone-keys"].as_array() {
            Some(list) => list.iter().filter_map(|k| key(k.as_u64()?)).collect(),
            None => zone_cells(zone),
        };
        let lit = match mode {
            "percent" => value / 100.0 * cells.len() as f32,
            "count" => value,
            _ => cells.len() as f32,
        };
        let picture = out.entry(Place::Keyboard).or_insert_with(|| Picture::black(W, H));
        if picture.w != W {
            return;
        }
        for (n, cell) in cells.into_iter().enumerate() {
            let k = (lit - n as f32).clamp(0.0, 1.0);
            for i in 0..3 {
                picture.rgb[cell * 3 + i] = (color[i] as f32 * k).round() as u8;
            }
        }
        return;
    }
    let (place, size, at) = match (kind, zone) {
        ("mouse", "wheel") => (Place::Mouse, (1, 2), Some(0)),
        ("mouse", _) => (Place::Mouse, (1, 2), Some(1)),
        ("headset", _) | ("rgb-1-zone", _) => (Place::Headset, (1, 1), None),
        ("indicator", _) => (Place::Room, (1, 1), None),
        _ => {
            let Some(n) = kind.strip_prefix("rgb-").and_then(|k| if k == "zoned-device" { Some(12) } else { k.strip_suffix("-zone")?.parse().ok() }) else {
                return;
            };
            (Place::Room, (usize::clamp(n, 1, 24), 1), NUMBERS.iter().position(|z| *z == zone))
        }
    };
    let fits = |p: &Picture| p.w * p.h >= size.0 * size.1;
    if !out.get(&place).is_some_and(fits) {
        // More zones say more. What the smaller one had is told again soon.
        out.insert(place, Picture::black(size.0, size.1));
    }
    let picture = out.get_mut(&place).unwrap();
    let (now, own) = (picture.w * picture.h, size.0 * size.1);
    let cells = match at {
        // Spread over the places of a larger one
        Some(i) => i * now / own..((i + 1) * now / own).min(now),
        None => 0..now,
    };
    for c in cells {
        picture.rgb[c * 3..c * 3 + 3].copy_from_slice(&color);
    }
}

const NUMBERS: [&str; 24] = [
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
    "twenty",
    "twenty-one",
    "twenty-two",
    "twenty-three",
    "twenty-four",
];

fn solid(v: &Value) -> Option<[u8; 3]> {
    let part = |k: &str| v[k].as_f64().map(|c| c.clamp(0.0, 255.0) as u8);
    Some([part("red")?, part("green")?, part("blue")?])
}

fn color_for(v: &Value, value: f32, depth: u8) -> Option<[u8; 3]> {
    if let Some(ranges) = v.as_array() {
        let hit = ranges.iter().find(|r| within(r, value))?;
        // Inside of a range, zero counts like any other number.
        return (depth < 4).then(|| color_for(&hit["color"], value, depth + 1)).flatten();
    }
    let gradient = &v["gradient"];
    if gradient.is_object() {
        let (a, b) = (solid(&gradient["zero"])?, solid(&gradient["hundred"])?);
        let k = (value / 100.0).clamp(0.0, 1.0);
        return Some(std::array::from_fn(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * k).round() as u8));
    }
    solid(v).map(|c| if value == 0.0 && depth == 0 { [0; 3] } else { c })
}

fn within(range: &Value, value: f32) -> bool {
    let end = |k: &str, or: f32| range[k].as_f64().map_or(or, |v| v as f32);
    value >= end("low", f32::MIN) && value <= end("high", f32::MAX)
}

/// A number, or a list of ranges that hold one.
fn in_range(v: &Value, key: &str, value: f32) -> Option<f32> {
    match v {
        Value::Array(ranges) => ranges.iter().find(|r| within(r, value)).and_then(|r| r[key].as_f64()).map(|n| n as f32),
        _ => v.as_f64().map(|n| n as f32),
    }
}

fn zone_cells(zone: &str) -> Vec<usize> {
    let row = |y: usize, from: usize, to: usize| (from..=to).map(move |x| y * W + x);
    match zone {
        "function-keys" => row(0, 3, 14).collect(),
        "number-keys" => row(1, 2, 11).collect(),
        "macro-keys" => (1..6).map(|y| y * W).collect(),
        "keypad" => (1..6).flat_map(|y| row(y, 18, 21)).collect(),
        "main-keyboard" => (1..6).flat_map(|y| row(y, 1, 14)).collect(),
        "nav-cluster" => (1..3).flat_map(|y| row(y, 15, 17)).collect(),
        "arrows" => vec![4 * W + 16, 5 * W + 15, 5 * W + 16, 5 * W + 17],
        "all" => (0..W * H).collect(),
        // "q-row", "logo" and others only some keyboards have
        "q-row" => row(2, 2, 11).collect(),
        "a-row" => row(3, 2, 10).collect(),
        "z-row" => row(4, 3, 9).collect(),
        _ => vec![],
    }
}

/// Where a key is, by its USB number.
fn key(code: u64) -> Option<usize> {
    // From A on: row and column
    const LETTERS: [(u8, u8); 26] = [
        (3, 2),
        (4, 7),
        (4, 5),
        (3, 4),
        (2, 4),
        (3, 5),
        (3, 6),
        (3, 7),
        (2, 9),
        (3, 8),
        (3, 9),
        (3, 10),
        (4, 9),
        (4, 8),
        (2, 10),
        (2, 11),
        (2, 2),
        (2, 5),
        (3, 3),
        (2, 6),
        (2, 8),
        (4, 6),
        (2, 3),
        (4, 4),
        (2, 7),
        (4, 3),
    ];
    // Enter to Caps Lock
    const MORE: [(u8, u8); 18] = [
        (3, 14),
        (0, 1),
        (1, 14),
        (2, 1),
        (5, 7),
        (1, 12),
        (1, 13),
        (2, 12),
        (2, 13),
        (2, 14),
        (3, 13),
        (3, 11),
        (3, 12),
        (1, 1),
        (4, 10),
        (4, 11),
        (4, 12),
        (3, 1),
    ];
    // Print Screen to the keypad's point
    const RIGHT: [(u8, u8); 30] = [
        (0, 15),
        (0, 16),
        (0, 17),
        (1, 15),
        (1, 16),
        (1, 17),
        (2, 15),
        (2, 16),
        (2, 17),
        (5, 17),
        (5, 15),
        (5, 16),
        (4, 16),
        (1, 18),
        (1, 19),
        (1, 20),
        (1, 21),
        (2, 21),
        (4, 21),
        (4, 18),
        (4, 19),
        (4, 20),
        (3, 18),
        (3, 19),
        (3, 20),
        (2, 18),
        (2, 19),
        (2, 20),
        (5, 19),
        (5, 20),
    ];
    const SHIFTS: [(u8, u8); 8] = [(5, 1), (4, 1), (5, 3), (5, 2), (5, 14), (4, 14), (5, 11), (5, 12)];
    let (y, x) = match code as usize {
        c @ 4..=29 => LETTERS[c - 4],
        c @ 30..=39 => (1, (c - 30) as u8 + 2),
        c @ 40..=57 => MORE[c - 40],
        c @ 58..=69 => (0, (c - 58) as u8 + 3),
        c @ 70..=99 => RIGHT[c - 70],
        c @ 0xE0..=0xE7 => SHIFTS[c - 0xE0],
        _ => return None,
    };
    Some(y as usize * W + x as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(p: &Picture, x: usize, y: usize) -> [u8; 3] {
        let i = (y * p.w + x) * 3;
        [p.rgb[i], p.rgb[i + 1], p.rgb[i + 2]]
    }

    #[test]
    fn shows_events_as_the_game_wants() {
        let mut s = Sense::default();
        let green_red = json!({"gradient": {"zero": {"red": 255, "green": 0, "blue": 0}, "hundred": {"red": 0, "green": 255, "blue": 0}}});
        let bind = json!({"game": "ADVENTURE", "event": "HEALTH", "handlers": [
            {"device-type": "keyboard", "zone": "function-keys", "color": green_red, "mode": "percent"},
            json!({"device-type": "rgb-2-zone", "zone": "two", "color": green_red, "mode": "color"}).to_string(),
            {"device-type": "screened", "zone": "one", "mode": "screen", "datas": []},
        ]});
        assert!(s.answer("/bind_game_event", &bind).is_some());
        assert!(s.pictures().is_none(), "nothing happened yet");
        // Data as an object, and as a text
        s.answer("/game_event", &json!({"game": "ADVENTURE", "event": "HEALTH", "data": "{\"value\": 50}"}));
        let all = s.pictures().unwrap();
        let k = &all[&Place::Keyboard];
        assert_eq!((cell(k, 3, 0), cell(k, 8, 0), cell(k, 9, 0)), ([128, 128, 0], [128, 128, 0], [0, 0, 0]));
        assert_eq!(all[&Place::Room].rgb, [0, 0, 0, 128, 128, 0]);
        s.answer("stop_game", &json!({"game": "ADVENTURE"}));
        assert!(s.pictures().is_none());
        assert!(s.answer("/other", &bind).is_none() && s.answer("/game_event", &json!({})).is_none());
    }

    #[test]
    fn shows_ranges_keys_and_whole_keyboards() {
        let mut s = Sense::default();
        let red = json!({"red": 255, "green": 0, "blue": 0});
        let color = json!([{"low": 0, "high": 1, "color": red}, {"low": 2, "high": 9, "color": {"red": 0, "green": 0, "blue": 9}}]);
        let ammo = json!({"game": "G", "event": "AMMO", "handlers": [{"device-type": "rgb-per-key-zones", "custom-zone-keys": [26, 4, 22, 7], "mode": "count", "color": color}]});
        s.answer("bind_game_event", &ammo);
        let back = json!({"game": "G", "event": "BACK", "value_optional": true, "handlers": [{"device-type": "rgb-per-key-zones", "mode": "partial-bitmap", "excluded-events": ["AMMO"]}]});
        s.answer("bind_game_event", &back);
        let many =
            json!({"game": "G", "events": [{"event": "AMMO", "data": {"value": 2}}, {"event": "BACK", "data": {"frame": {"bitmap": vec![[1, 2, 3]; 132]}}}]});
        s.answer("multiple_game_events", &many);
        let k = &s.pictures().unwrap()[&Place::Keyboard];
        assert_eq!([cell(k, 3, 2), cell(k, 2, 3), cell(k, 3, 3), cell(k, 0, 0)], [[0, 0, 9], [0, 0, 9], [0, 0, 0], [1, 2, 3]]);
        let bad = json!({"game": "G", "event": "AMMO", "handlers": [{"device-type": "rgb-0-zone", "mode": "color", "zone": "x", "color": 3}, 5, {"device-type": "rgb-999-zone", "zone": "one", "mode": "color", "color": red}]});
        s.answer("bind_game_event", &bad);
        assert_eq!(cell(&s.pictures().unwrap()[&Place::Room], 0, 0), [255, 0, 0]);
        // The four corners of the table
        assert_eq!([key(4), key(29), key(57), key(99), key(0xE7), key(100)], [Some(68), Some(91), Some(67), Some(130), Some(122), None]);
    }

    #[test]
    fn colors_from_the_event_and_flashing() {
        let mut s = Sense::default();
        let bind = json!({"game": "G", "event": "E", "handlers": [
            {"device-type": "mouse", "zone": "wheel", "mode": "context-color", "context-frame-key": "c"},
            {"device-type": "headset", "zone": "earcups", "mode": "color", "color": {"red": 9, "green": 9, "blue": 9}, "rate": {"frequency": 1, "repeat_limit": 1}}]});
        s.answer("bind_game_event", &bind);
        s.answer("game_event", &json!({"game": "G", "event": "E", "data": {"value": 1, "frame": {"c": {"red": 1, "green": 2, "blue": 3}}}}));
        assert_eq!(s.pictures().unwrap()[&Place::Mouse].rgb, [1, 2, 3, 0, 0, 0]);
        let at = |s: &mut Sense, ms: u64| {
            s.games.get_mut("G").unwrap().events.get_mut("E").unwrap().changed = Instant::now() - Duration::from_millis(ms);
            s.pictures().unwrap()[&Place::Headset].rgb[0]
        };
        assert_eq!([at(&mut s, 100), at(&mut s, 700), at(&mut s, 1700)], [9, 0, 9]);
    }
}
