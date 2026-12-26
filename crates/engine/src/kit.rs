//! Lighting that games made for Razer Chroma or Logitech keyboards: finished
//! pictures for a keyboard, a mouse and so on. They come from the stand-ins in
//! `kits/`, or through the web interface that Razer's software offers.

use crate::effect::Light;
use crate::media::Picture;
use crate::sense::Sense;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// What a picture was made for. The numbers are what the stand-ins send.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Place {
    Keyboard = 0,
    Mouse = 1,
    Headset = 2,
    Mousepad = 3,
    Keypad = 4,
    /// Chroma Link: anything else that lights up.
    Room = 5,
    /// One picture for everything.
    All = 6,
}

impl Place {
    const EACH: [Place; 7] = [Place::Keyboard, Place::Mouse, Place::Headset, Place::Mousepad, Place::Keypad, Place::Room, Place::All];

    /// For a kind of device as OpenRGB counts them.
    pub fn of(kind: i32) -> Place {
        match kind {
            5 => Place::Keyboard,
            6 => Place::Mouse,
            7 => Place::Mousepad,
            8 => Place::Headset,
            18 => Place::Keypad,
            _ => Place::Room,
        }
    }
}

const MAGIC: &[u8] = b"ILUMKIT1";
const LEAVES: u8 = 255;
const STAYS: u8 = 254;
/// Some games start with everything dark and stay that way for a while.
const DARK: Duration = Duration::from_secs(4);

#[derive(Clone, Debug)]
struct Game {
    heard: Instant,
    lasts: Duration,
    /// When something was lit last.
    lit: Option<Instant>,
    pictures: BTreeMap<Place, Picture>,
}

/// All games that send pictures right now. Mostly one.
#[derive(Clone, Debug, Default)]
pub struct Kit {
    games: BTreeMap<u64, Game>,
    /// Effects that were prepared through the web interface to be shown later.
    prepared: Vec<(u64, String, Place, Option<Picture>)>,
    count: u64,
    /// Games made for SteelSeries
    pub sense: Sense,
}

impl Kit {
    fn game(&mut self, id: u64, lasts: Duration) -> &mut Game {
        self.games.retain(|_, g| g.heard.elapsed() < g.lasts);
        let g = self.games.entry(id).or_insert_with(|| Game { heard: Instant::now(), lasts, lit: None, pictures: BTreeMap::new() });
        g.heard = Instant::now();
        if g.pictures.values().any(|p| p.rgb.iter().any(|c| *c > 8)) {
            g.lit = Some(Instant::now());
        }
        g
    }

    fn show(&mut self, id: u64, lasts: Duration, place: Place, picture: Option<Picture>) {
        let pictures = &mut self.game(id, lasts).pictures;
        match picture {
            Some(p) => pictures.insert(place, p),
            None => pictures.remove(&place),
        };
        self.game(id, lasts);
    }

    /// Takes in what a stand-in sent. False if it's something else.
    pub fn packet(&mut self, b: &[u8]) -> bool {
        if b.len() < 16 || !b.starts_with(MAGIC) {
            return false;
        }
        let id = u32::from_le_bytes([b[8], b[9], b[10], b[11]]) as u64;
        let (place, w, h) = (b[12], b[13] as usize, b[14] as usize);
        // They speak up every second.
        let lasts = Duration::from_secs(5);
        match place {
            LEAVES => drop(self.games.remove(&id)),
            STAYS => drop(self.game(id, lasts)),
            _ => {
                let Some(place) = Place::EACH.get(place as usize) else { return false };
                let rgb = &b[16..];
                if rgb.len() != w * h * 3 {
                    return false;
                }
                self.show(id, lasts, *place, (w * h > 0).then(|| Picture { w, h, rgb: rgb.to_vec() }));
            }
        }
        true
    }

    fn playing(&self) -> Option<&Game> {
        let on = |g: &&Game| g.heard.elapsed() < g.lasts && g.lit.is_some_and(|l| l.elapsed() < DARK || !g.pictures.is_empty() && l.elapsed() < DARK * 5);
        self.games.values().filter(on).max_by_key(|g| g.lit)
    }

    /// Whether there is something to show.
    pub fn is_on(&self) -> bool {
        self.playing().is_some() || self.sense.pictures().is_some()
    }

    /// The picture that suits a device best.
    pub fn picture(&self, place: Place) -> Picture {
        let dark = || Picture::black(1, 1);
        let sensed;
        let pictures = match self.playing() {
            Some(game) => &game.pictures,
            None => {
                sensed = self.sense.pictures().unwrap_or_default();
                &sensed
            }
        };
        let get = |p: Place| pictures.get(&p);
        if let Some(p) = get(place).filter(|_| place != Place::Room) {
            return p.clone();
        }
        // Case, memory and room lights can't show single keys.
        for p in [Place::Room, Place::All] {
            if let Some(p) = get(p).filter(|p| p.rgb.iter().any(|c| *c > 8)) {
                return p.clone();
            }
        }
        [Place::Keyboard, Place::Mousepad, Place::Mouse, Place::Keypad, Place::Headset]
            .into_iter()
            .filter_map(get)
            .find(|p| p.rgb.iter().any(|c| *c > 8))
            .map_or_else(dark, |p| boil_down(p, 6, 2))
    }

    /// Answers a request to the web interface of Razer's software. Returns
    /// what to answer, or nothing if there is no such page.
    pub fn web(&mut self, method: &str, path: &str, body: &Value, address: &str) -> Option<Value> {
        let path = path.split('?').next()?.trim_end_matches('/');
        if path == "/razer/chromasdk" {
            return match method {
                "GET" => Some(json!({"core": "3.33.03", "device": "3.33.03", "version": "3.33.03"})),
                "POST" => {
                    self.count += 1;
                    // Apart from the process IDs that stand-ins use
                    let id = (1 << 32) + self.count;
                    self.game(id, WEB);
                    Some(json!({"sessionid": id, "uri": format!("http://{address}/{id}/chromasdk")}))
                }
                _ => None,
            };
        }
        let mut parts = path.trim_start_matches('/').split('/');
        // Both ways around have been in use.
        let id: u64 = match (parts.next()?, parts.next()) {
            ("chromasdk", Some(id)) | (id, Some("chromasdk")) => id.parse().ok()?,
            (id, None) => id.parse().ok()?,
            _ => return None,
        };
        if !self.games.contains_key(&id) {
            return Some(json!({"result": 1168}));
        }
        let page = parts.next().unwrap_or("");
        match (method, page) {
            ("DELETE", "") => {
                self.games.remove(&id);
                self.prepared.retain(|p| p.0 != id);
            }
            ("PUT", "heartbeat") => {
                self.game(id, WEB);
                self.count += 1;
                return Some(json!({"tick": self.count}));
            }
            ("PUT" | "DELETE", "effect") => {
                self.game(id, WEB);
                let ids: Vec<String> = match &body["ids"] {
                    Value::Array(a) => a.iter().filter_map(|v| v.as_str().map(String::from)).collect(),
                    _ => body["id"].as_str().map(String::from).into_iter().collect(),
                };
                for wanted in ids {
                    let Some(n) = self.prepared.iter().position(|p| p.0 == id && p.1 == wanted) else { return Some(json!({"result": 1168})) };
                    if method == "DELETE" {
                        self.prepared.remove(n);
                    } else {
                        let (_, _, place, picture) = self.prepared[n].clone();
                        self.show(id, WEB, place, picture);
                    }
                }
            }
            ("PUT" | "POST", _) => {
                let place = match page {
                    "keyboard" => Place::Keyboard,
                    "mouse" => Place::Mouse,
                    "headset" => Place::Headset,
                    "mousepad" => Place::Mousepad,
                    "keypad" => Place::Keypad,
                    "chromalink" => Place::Room,
                    _ => return None,
                };
                let one = |v: &Value| drawn(place, v);
                if method == "PUT" {
                    let Ok(picture) = one(body) else { return Some(json!({"result": 87})) };
                    self.show(id, WEB, place, picture);
                    return Some(json!({"result": 0}));
                }
                let all: Vec<&Value> = body["effects"].as_array().map_or(vec![body], |a| a.iter().collect());
                let mut results = vec![];
                for v in all {
                    let Ok(picture) = one(v) else {
                        results.push(json!({"result": 87}));
                        continue;
                    };
                    self.count += 1;
                    let name = format!("00000000-0000-4000-8000-{:012x}", self.count);
                    results.push(json!({"id": name, "result": 0}));
                    self.prepared.push((id, name, place, picture));
                    // A game that never cleans up
                    if self.prepared.len() > 2000 {
                        self.prepared.remove(0);
                    }
                }
                return Some(if results.len() == 1 && !body["effects"].is_array() { results.remove(0) } else { json!({"results": results}) });
            }
            _ => return None,
        }
        Some(json!({"result": 0}))
    }
}

/// Games have to say that they are still there this often.
const WEB: Duration = Duration::from_secs(16);

/// An effect as the web interface describes it. `None` turns the lights over
/// to whatever else there is.
fn drawn(place: Place, v: &Value) -> Result<Option<Picture>, ()> {
    let rgb = |v: &Value| v.as_u64().map(|c| [c as u8, (c >> 8) as u8, (c >> 16) as u8]);
    let effect = v["effect"].as_str().ok_or(())?;
    let param = &v["param"];
    let dot = |c: [u8; 3]| Picture { w: 1, h: 1, rgb: c.to_vec() };
    Ok(Some(match effect {
        "CHROMA_NONE" => return Ok(None),
        "CHROMA_STATIC" => dot(rgb(&param["color"]).ok_or(())?),
        "CHROMA_BREATHING" | "CHROMA_REACTIVE" => dot(rgb(&param["color1"]).or(rgb(&param["color"])).unwrap_or([255; 3])),
        "CHROMA_WAVE" | "CHROMA_SPECTRUMCYCLING" => {
            Picture { w: 6, h: 1, rgb: [255, 0, 0, 255, 255, 0, 0, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 255].to_vec() }
        }
        "CHROMA_CUSTOM" | "CHROMA_CUSTOM2" | "CHROMA_CUSTOM_KEY" => {
            let cells = if param.is_array() { param } else { &param["color"] };
            let rows = cells.as_array().filter(|r| !r.is_empty()).ok_or(())?;
            let mut picture = if rows[0].is_array() {
                let w = rows[0].as_array().map_or(0, |r| r.len());
                let all = rows.iter().map(|r| r.as_array().filter(|r| r.len() == w));
                let mut data = vec![];
                for row in all {
                    row.ok_or(())?.iter().for_each(|c| data.extend(rgb(c).unwrap_or_default()));
                }
                Picture { w, h: rows.len(), rgb: data }
            } else {
                Picture { w: rows.len(), h: 1, rgb: rows.iter().flat_map(|c| rgb(c).unwrap_or_default()).collect() }
            };
            if picture.w == 0 || picture.w * picture.h > 1024 {
                return Err(());
            }
            // Single keys on top, marked with one more bit
            for (y, row) in param["key"].as_array().into_iter().flatten().enumerate() {
                for (x, key) in row.as_array().into_iter().flatten().enumerate() {
                    if place == Place::Keyboard && x < picture.w && y < picture.h && key.as_u64().is_some_and(|k| k & 0x0100_0000 != 0) {
                        let i = (y * picture.w + x) * 3;
                        picture.rgb[i..i + 3].copy_from_slice(&rgb(key).unwrap_or_default());
                    }
                }
            }
            picture
        }
        _ => return Err(()),
    }))
}

/// Fewer, larger dots. Bright keys count more than dark ones around them, so
/// that a few lit keys don't get lost.
fn boil_down(p: &Picture, w: usize, h: usize) -> Picture {
    let (w, h) = (w.min(p.w), h.min(p.h));
    let mut cells = vec![(Light(0.0, 0.0, 0.0), 0.0f32); w * h];
    let mut all = (Light(0.0, 0.0, 0.0), 0.0f32);
    for (i, c) in p.rgb.as_chunks::<3>().0.iter().enumerate() {
        let k = *c.iter().max().unwrap() as f32;
        for sum in [&mut cells[i / p.w * h / p.h * w + i % p.w * w / p.w], &mut all] {
            *sum = (Light(sum.0 .0 + c[0] as f32 * k, sum.0 .1 + c[1] as f32 * k, sum.0 .2 + c[2] as f32 * k), sum.1 + k);
        }
    }
    let mean = |(l, k): (Light, f32)| if k > 0.0 { Light(l.0 / k, l.1 / k, l.2 / k) } else { Light(0.0, 0.0, 0.0) };
    let everywhere = mean(all);
    let most = cells.iter().map(|c| c.1).fold(1.0, f32::max);
    // Empty corners get some of the rest.
    let rgb = cells.into_iter().flat_map(|c| {
        let l = mean(c).fade(everywhere, 0.25 * (1.0 - c.1 / most));
        [l.0.round() as u8, l.1.round() as u8, l.2.round() as u8]
    });
    Picture { w, h, rgb: rgb.collect() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(pid: u32, place: u8, w: u8, h: u8, rgb: &[u8]) -> Vec<u8> {
        let mut b = MAGIC.to_vec();
        b.extend(pid.to_le_bytes());
        b.extend([place, w, h, 0]);
        b.extend(rgb);
        b
    }

    #[test]
    fn follows_stand_ins() {
        let mut kit = Kit::default();
        assert!(!kit.packet(b"hello") && !kit.packet(&packet(1, 0, 2, 2, &[1])) && !kit.packet(&packet(1, 9, 0, 0, &[])));
        assert!(kit.packet(&packet(1, 254, 0, 0, &[])) && !kit.is_on(), "nothing to show yet");
        kit.packet(&packet(1, 0, 2, 1, &[0; 6]));
        assert!(!kit.is_on(), "all dark");
        kit.packet(&packet(1, 0, 2, 1, &[0, 0, 0, 255, 0, 0]));
        assert!(kit.is_on());
        assert_eq!(kit.picture(Place::Keyboard).rgb, [0, 0, 0, 255, 0, 0]);
        let room = kit.picture(Place::Room);
        assert!(room.rgb[0] > 50 && room.rgb[3] == 255, "{room:?}");
        kit.packet(&packet(1, 5, 1, 1, &[0, 200, 0]));
        assert_eq!((kit.picture(Place::Room).rgb, kit.picture(Place::Mouse).rgb), (vec![0, 200, 0], vec![0, 200, 0]));
        kit.packet(&packet(1, 5, 0, 0, &[]));
        assert_eq!(kit.picture(Place::Room), room);
        kit.packet(&packet(1, 255, 0, 0, &[]));
        assert!(!kit.is_on() && kit.picture(Place::Room).rgb == [0, 0, 0]);
    }

    #[test]
    fn few_keys_stay_visible() {
        let mut p = Picture::black(22, 6);
        // W, A, S and D
        for i in [2 * 22 + 3, 3 * 22 + 2, 3 * 22 + 3, 3 * 22 + 4] {
            p.rgb[i * 3 + 2] = 255;
        }
        let room = boil_down(&p, 6, 2);
        assert!(room.rgb[2] > 200 && room.rgb[5 * 3 + 2] > 50, "{room:?}");
        assert_eq!(boil_down(&Picture { w: 1, h: 1, rgb: vec![9, 9, 9] }, 6, 2).rgb, [9, 9, 9]);
    }

    #[test]
    fn answers_like_razer() {
        let mut kit = Kit::default();
        let mut ask = |method: &str, path: &str, body: Value| kit.web(method, path, &body, "localhost:54235").unwrap_or(Value::Null);
        let start = ask("POST", "/razer/chromasdk", json!({"title": "x"}));
        let base = start["uri"].as_str().unwrap().strip_prefix("http://localhost:54235").unwrap().to_string();
        assert_eq!(ask("PUT", &format!("{base}/keyboard"), json!({"effect": "CHROMA_STATIC", "param": {"color": 0x0000FF}})), json!({"result": 0}));
        assert!(ask("PUT", &format!("{base}/heartbeat"), Value::Null)["tick"].is_number());
        let made = ask("POST", &format!("{base}/mouse"), json!({"effect": "CHROMA_CUSTOM2", "param": [[255, 0], [0, 0xFF0000]]}));
        assert_eq!(made["result"], 0);
        assert_eq!(ask("PUT", &format!("{base}/effect"), json!({"id": made["id"]})), json!({"result": 0}));
        assert_eq!(ask("PUT", &format!("{base}/effect"), json!({"id": "x"}))["result"], 1168);
        let key = json!({"effect": "CHROMA_CUSTOM_KEY", "param": {"color": [[255, 255]], "key": [[0, 0x0100FF00]]}});
        assert_eq!(ask("PUT", &format!("{base}/keypad"), json!({"effect": "CHROMA_CUSTOM", "param": [[1], [1, 2]]}))["result"], 87);
        assert_eq!(ask("GET", "/other", Value::Null), Value::Null);
        assert_eq!(ask("PUT", "/77/chromasdk/keyboard", key.clone())["result"], 1168);
        assert_eq!(kit.picture(Place::Keyboard).rgb, [255, 0, 0]);
        assert_eq!(kit.picture(Place::Mouse).rgb, [255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255]);
        kit.web("PUT", &format!("{base}/keyboard"), &key, "");
        assert_eq!(kit.picture(Place::Keyboard).rgb, [255, 0, 0, 0, 255, 0]);
        kit.web("DELETE", &base, &Value::Null, "");
        assert!(!kit.is_on());
    }
}
