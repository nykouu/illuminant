//! An effect is a function of position and time. It is only ever evaluated
//! where an LED actually is, so there is no canvas to draw or read back.

use illuminant_client::Rgb;
use serde::{Deserialize, Serialize};
use std::f32::consts::{PI, TAU};

/// Position on the shared canvas: x grows to the right, y grows downwards.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effect {
    Rainbow,
    Aurora,
    Comet,
    Ripple,
    Fireflies,
    Plasma,
    Rain,
    Waves,
    Lava,
    Starlight,
    Kaleidoscope,
    Embers,
    Pinwheel,
    Stripes,
    Heartbeat,
    Breathing,
    #[serde(rename = "cycle")]
    ColorCycle,
    /// A bright band crosses the canvas. Shows layout mistakes clearly.
    Scan,
    Solid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    #[default]
    Right,
    Left,
    Up,
    Down,
}

pub type Palette = [Rgb; 3];

const fn hex(v: u32) -> Rgb {
    Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}
/// Ready-made colour sets, in the order they are offered.
pub const PALETTES: [(&str, Palette); 7] =
    [("Sky", SKY), ("Sunset", SUNSET), ("Forest", FOREST), ("Rose", ROSE), ("Ember", EMBER), ("Ice", ICE), ("Violet", VIOLET)];
const SKY: Palette = [hex(0x3584e4), hex(0x62e0ea), hex(0x9141ac)];
const SUNSET: Palette = [hex(0xff7800), hex(0xed333b), hex(0xc061cb)];
const FOREST: Palette = [hex(0x2ec27e), hex(0xf6d32d), hex(0x2190a4)];
const ROSE: Palette = [hex(0xff6fa8), hex(0xc061cb), hex(0xffbe6f)];
const EMBER: Palette = [hex(0xff5a00), hex(0xffb347), hex(0xc01c28)];
const ICE: Palette = [hex(0x99e6ff), hex(0x3584e4), hex(0xffffff)];
/// Three colours around one, for following the desktop's accent colour.
pub fn around(c: Rgb) -> Palette {
    let [r, g, b] = [c.0, c.1, c.2].map(|v| v as f32 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let grey = max - min < 0.02;
    let turn = match max {
        _ if grey => 0.0,
        m if m == r => ((g - b) / (max - min)).rem_euclid(6.0),
        m if m == g => (b - r) / (max - min) + 2.0,
        _ => (r - g) / (max - min) + 4.0,
    } / 6.0;
    // Lights look best with full colours, so a pale accent gets stronger.
    let depth = if grey { 0.0 } else { ((max - min) / max).max(0.75) };
    let shade = |turn: f32, bright: f32| -> Rgb { Light(255.0, 255.0, 255.0).fade(hue(turn), depth).dim(bright).into() };
    [shade(turn, max.max(0.85)), shade(turn + 0.07, 1.0), shade(turn - 0.09, 0.75)]
}

const VIOLET: Palette = [hex(0x8f4bff), hex(0xff4fd8), hex(0x3584e4)];

impl Effect {
    pub const ALL: [Effect; 19] = [
        Effect::Rainbow,
        Effect::Aurora,
        Effect::Comet,
        Effect::Ripple,
        Effect::Fireflies,
        Effect::Plasma,
        Effect::Rain,
        Effect::Waves,
        Effect::Lava,
        Effect::Starlight,
        Effect::Kaleidoscope,
        Effect::Embers,
        Effect::Pinwheel,
        Effect::Stripes,
        Effect::Heartbeat,
        Effect::Breathing,
        Effect::ColorCycle,
        Effect::Scan,
        Effect::Solid,
    ];

    /// Stable name for files and the command line.
    pub fn id(self) -> &'static str {
        match self {
            Effect::Rainbow => "rainbow",
            Effect::Aurora => "aurora",
            Effect::Comet => "comet",
            Effect::Ripple => "ripple",
            Effect::Fireflies => "fireflies",
            Effect::Plasma => "plasma",
            Effect::Rain => "rain",
            Effect::Waves => "waves",
            Effect::Lava => "lava",
            Effect::Starlight => "starlight",
            Effect::Kaleidoscope => "kaleidoscope",
            Effect::Embers => "embers",
            Effect::Pinwheel => "pinwheel",
            Effect::Stripes => "stripes",
            Effect::Heartbeat => "heartbeat",
            Effect::Breathing => "breathing",
            Effect::ColorCycle => "cycle",
            Effect::Scan => "scan",
            Effect::Solid => "solid",
        }
    }

    pub fn name(self) -> String {
        match self {
            Effect::ColorCycle => "Color Cycle".into(),
            other => {
                let id = other.id();
                id[..1].to_uppercase() + &id[1..]
            }
        }
    }

    pub fn moves(self) -> bool {
        self != Effect::Solid
    }

    pub fn from_id(id: &str) -> Option<Effect> {
        Effect::ALL.into_iter().find(|e| e.id() == id)
    }

    /// `None` for effects that bring their own colours.
    pub fn default_palette(self) -> Option<Palette> {
        Some(match self {
            Effect::Rainbow | Effect::ColorCycle => return None,
            Effect::Comet | Effect::Waves | Effect::Scan => SKY,
            Effect::Plasma | Effect::Heartbeat => SUNSET,
            Effect::Aurora | Effect::Pinwheel => FOREST,
            Effect::Stripes | Effect::Breathing => ROSE,
            Effect::Fireflies | Effect::Lava | Effect::Embers => EMBER,
            Effect::Rain | Effect::Starlight => ICE,
            Effect::Ripple | Effect::Kaleidoscope | Effect::Solid => VIOLET,
        })
    }

    pub fn has_direction(self) -> bool {
        matches!(self, Effect::Rainbow | Effect::Aurora | Effect::Comet | Effect::Stripes | Effect::Scan)
    }
}

/// An effect with its settings filled in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub effect: Effect,
    pub palette: Palette,
    pub direction: Direction,
}

impl Look {
    pub fn new(effect: Effect) -> Look {
        Look { effect, palette: effect.default_palette().unwrap_or(SKY), direction: Direction::default() }
    }

    /// `t` is in seconds, already multiplied by the speed setting.
    pub fn at(&self, p: Point, t: f32) -> Rgb {
        // The formulas below assume a canvas a bit wider than it is tall.
        let (x, y) = (p.x, p.y * 0.62);
        let (dx, dy) = match self.direction {
            Direction::Right => (1.0, 0.0),
            Direction::Left => (-1.0, 0.0),
            Direction::Up => (0.0, -1.0),
            Direction::Down => (0.0, 1.0),
        };
        let along = x * dx + y * dy;
        let across = if dx != 0.0 { y } else { x };
        let colors = self.palette.map(Light::from);
        let (cx, cy) = (x - 0.5, y - 0.31);
        let radius = cx.hypot(cy);

        let light = match self.effect {
            Effect::Rainbow => hue(along * 0.9 + across * 0.35 - t * 0.16),
            Effect::ColorCycle => hue(t * 0.05),
            Effect::Aurora => {
                let color = mix(&colors, along * 0.55 + (x * 5.0 + t * 0.4).sin() * 0.16 - t * 0.03);
                let curtain = (y * 7.0 + (x * 5.0 + t * 0.5).sin() * 1.7 - t * 0.3).sin();
                color.dim(0.22 + 0.9 * smooth(-0.7, 1.0, curtain))
            }
            Effect::Comet => {
                let tail = (along - t * 0.3).rem_euclid(1.1) / 1.1;
                mix(&colors, 0.02 + (1.0 - tail) * 0.45).dim(tail.powi(5) + 0.03)
            }
            Effect::Ripple => {
                let ring = 0.5 + 0.5 * (radius * 20.0 - t * 2.4).sin();
                mix(&colors, radius * 0.9 - t * 0.12).dim(0.12 + 0.88 * ring * ring)
            }
            Effect::Fireflies => {
                let mut best = (0.0, colors[0]);
                for i in 0..16 {
                    let n = i as f32;
                    let fx = noise(n + 1.0) + 0.05 * (t * 0.5 + n).sin();
                    let fy = noise(n + 40.0) * 0.62 + 0.05 * (t * 0.4 + n * 2.0).cos();
                    let glow = (t * 0.8 + n * 1.7).sin().max(0.0).powi(3) * (-(square(x - fx) + square(y - fy)) * 170.0).exp();
                    if glow > best.0 {
                        best = (glow, colors[i % 2]);
                    }
                }
                best.1.dim(best.0 + 0.04)
            }
            Effect::Plasma => {
                let sum = (x * 6.0 + t * 0.7).sin() + (y * 8.0 - t * 0.5).sin() + ((x + y) * 5.0 + t * 0.4).sin();
                mix(&colors, 0.3 * sum)
            }
            Effect::Rain => {
                let column = (x * 18.0).floor();
                let speed = noise(column + 3.0);
                let tail = (t * (0.35 + speed * 0.3) + speed * 5.0).rem_euclid(1.3) - 0.15 - y;
                let drop = if tail < 0.0 { 0.0 } else { (-tail * 7.0).exp() };
                colors[if column as i32 % 3 == 0 { 0 } else { 1 }].dim(0.05 + drop)
            }
            Effect::Waves => {
                let surface = 0.27 + 0.08 * (x * 7.0 + t * 0.9).sin() + 0.04 * (x * 15.0 - t * 1.3).sin();
                let depth = (y - surface).max(0.0);
                let water = mix(&colors, depth * 0.9).dim(1.0 - depth * 0.8);
                colors[2].dim(0.16).fade(water, smooth(-0.025, 0.02, y - surface))
            }
            Effect::Lava => {
                let mut heat = 0.0;
                for i in 0..6 {
                    let n = i as f32;
                    let bx = 0.5 + 0.42 * (n * 2.4 + t * 0.13 * (1 + i % 3) as f32).sin();
                    let by = 0.32 + 0.3 * (n * 1.7 + t * 0.23 * (1 + (i + 1) % 3) as f32).sin();
                    heat += 0.011 / (square(x - bx) + square(y - by) + 0.002);
                }
                mix(&colors, (0.08 * heat).min(0.33)).dim(0.1 + 0.9 * smooth(0.75, 1.5, heat))
            }
            Effect::Starlight => {
                let mut star: f32 = 0.0;
                for i in 0..30 {
                    let n = i as f32;
                    let twinkle = 0.5 + 0.5 * (t * (0.6 + noise(n)) + n * 2.3).sin();
                    let away = square(x - noise(n + 70.0)) + square(y - noise(n + 130.0) * 0.62);
                    star = star.max((0.35 + 0.65 * twinkle * twinkle) * (-away * 1500.0).exp());
                }
                colors[1].dim(0.14).plus(colors[0].dim(star))
            }
            Effect::Kaleidoscope => {
                let sector = PI / 3.0;
                let angle = ((cy.atan2(cx) + t * 0.1).rem_euclid(sector) - sector / 2.0).abs();
                let ring = 0.5 + 0.5 * (radius * 26.0 + angle * 12.0 - t).sin();
                mix(&colors, radius * 1.2 + angle * 0.8 - t * 0.07).dim(0.35 + 0.65 * ring * ring)
            }
            Effect::Embers => {
                let flicker = 0.5 + 0.25 * (x * 11.0 + t * 1.3).sin() + 0.25 * (x * 23.0 + y * 14.0 + t * 0.1).sin();
                mix(&colors, 0.02 + flicker * 0.3).dim(0.12 + flicker * (0.35 + y))
            }
            Effect::Pinwheel => mix(&colors, cy.atan2(cx) / TAU * 2.0 + t * 0.08),
            Effect::Stripes => {
                let band = ((along + across * 0.5 - t * 0.09) * 9.0).floor();
                colors[band.rem_euclid(3.0) as usize % 3]
            }
            Effect::Heartbeat => {
                let q = t.rem_euclid(1.7);
                let mut beat = (-q * 6.0).exp() * smooth(0.0, 0.08, q);
                if q > 0.34 {
                    beat += 0.75 * (-(q - 0.34) * 5.0).exp() * smooth(0.34, 0.42, q);
                }
                mix(&colors, 0.05 + radius * 0.45).dim(0.1 + 1.3 * beat * (1.0 - radius))
            }
            Effect::Breathing => {
                let breath = 0.5 - 0.5 * (t * TAU / 5.0).cos();
                colors[(t / 5.0).floor().rem_euclid(3.0) as usize % 3].dim(0.06 + 0.94 * breath * breath)
            }
            Effect::Scan => {
                let away = ((along - t * 0.25).rem_euclid(1.2) - 0.6).abs();
                colors[0].dim(1.0 - away / 0.11)
            }
            Effect::Solid => colors[0],
        };
        light.into()
    }
}

/// Colour with fractions, so that dim lights keep their hue while mixing.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Light(pub f32, pub f32, pub f32);

impl Light {
    pub fn dim(self, k: f32) -> Light {
        let k = k.clamp(0.0, 1.0);
        Light(self.0 * k, self.1 * k, self.2 * k)
    }
    fn plus(self, o: Light) -> Light {
        Light(self.0 + o.0, self.1 + o.1, self.2 + o.2)
    }
    pub fn fade(self, to: Light, k: f32) -> Light {
        let f = |a: f32, b: f32| a + (b - a) * k;
        Light(f(self.0, to.0), f(self.1, to.1), f(self.2, to.2))
    }
}
impl From<Rgb> for Light {
    fn from(c: Rgb) -> Light {
        Light(c.0 as f32, c.1 as f32, c.2 as f32)
    }
}
impl From<Light> for Rgb {
    fn from(c: Light) -> Rgb {
        // `as` clamps to 0..=255.
        Rgb(c.0.round() as u8, c.1.round() as u8, c.2.round() as u8)
    }
}

pub fn scale(c: Rgb, k: f32) -> Rgb {
    Light::from(c).dim(k).into()
}

/// Smooth blend through the palette and back to its start; `u` is in turns.
pub(crate) fn mix(colors: &[Light; 3], u: f32) -> Light {
    let u = u.rem_euclid(1.0) * 3.0;
    let i = u as usize % 3;
    colors[i].fade(colors[(i + 1) % 3], u.fract())
}

/// Fully saturated colour for a hue in turns (1.0 is a full circle).
fn hue(h: f32) -> Light {
    let channel = |offset: f32| {
        let k = (h + offset).rem_euclid(1.0) * 6.0;
        ((k - 3.0).abs() - 1.0).clamp(0.0, 1.0) * 255.0
    };
    Light(channel(0.0), channel(2.0 / 3.0), channel(1.0 / 3.0))
}

pub(crate) fn smooth(from: f32, to: f32, v: f32) -> f32 {
    let v = ((v - from) / (to - from)).clamp(0.0, 1.0);
    v * v * (3.0 - 2.0 * v)
}

fn square(v: f32) -> f32 {
    v * v
}

/// Repeatable pseudo-random value in 0..1.
fn noise(n: f32) -> f32 {
    ((n as f64 * 127.1).sin() * 43758.5453).rem_euclid(1.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hue_hits_the_primaries() {
        assert_eq!(Rgb::from(hue(0.0)), Rgb(255, 0, 0));
        assert_eq!(Rgb::from(hue(1.0 / 3.0)), Rgb(0, 255, 0));
        assert_eq!(Rgb::from(hue(2.0 / 3.0)), Rgb(0, 0, 255));
        assert_eq!(Rgb::from(hue(-1.0)), Rgb(255, 0, 0));
    }

    /// (brightest channel seen, whether anything changed over time)
    fn survey(look: Look) -> (u8, bool) {
        let (mut top, mut moved) = (0, false);
        for i in 0..400 {
            let p = Point { x: (i % 20) as f32 / 19.0, y: (i / 20) as f32 / 19.0 };
            let first = look.at(p, 0.0);
            for step in 0..60 {
                // Includes a time after a week of running.
                for t in [step as f32 * 0.35, 604_800.0 + step as f32 * 0.35] {
                    let c = look.at(p, t);
                    top = top.max(c.0).max(c.1).max(c.2);
                    moved |= c != first;
                }
            }
        }
        (top, moved)
    }

    #[test]
    fn every_effect_lights_up_and_moves() {
        for effect in Effect::ALL {
            let (top, moved) = survey(Look::new(effect));
            assert!(top > 150, "{} only reaches {top}", effect.id());
            assert_eq!(moved, effect != Effect::Solid, "{}", effect.id());
        }
    }

    #[test]
    fn accent_colours_stay_themselves() {
        // GNOME's blue: mostly blue, and its neighbours on either side.
        let [main, one, two] = around(Rgb(0x35, 0x84, 0xe4));
        assert!(main.2 > 200 && main.0 < 80 && main.1 > 90, "{main:?}");
        assert!(one != main && two != main && one.2 > 200 && two.2 > 150);
        assert_eq!(around(Rgb(128, 128, 128)).map(|c| c.0 == c.1 && c.1 == c.2), [true; 3]);
    }

    #[test]
    fn ids_are_unique_and_round_trip() {
        for effect in Effect::ALL {
            assert_eq!(Effect::from_id(effect.id()), Some(effect));
        }
    }

    #[test]
    fn direction_only_matters_where_it_says_so() {
        let p = Point { x: 0.3, y: 0.6 };
        for effect in Effect::ALL {
            let at = |direction| {
                let look = Look { direction, ..Look::new(effect) };
                (0..40).map(|i| look.at(p, i as f32 * 0.3)).collect::<Vec<_>>()
            };
            let differs = at(Direction::Right) != at(Direction::Up);
            assert_eq!(differs, effect.has_direction(), "{}", effect.id());
        }
    }
}
