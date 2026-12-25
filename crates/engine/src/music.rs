//! Listens to sound and turns it into light.

use crate::effect::{mix, smooth, Direction, Light, Palette, Point};
use illuminant_client::Rgb;
use serde::{Deserialize, Serialize};
use std::f32::consts::{PI, TAU};
use std::sync::{Arc, RwLock};

/// Samples a second that `Ear` expects, from one channel.
pub const RATE: usize = 44_100;
const WINDOW: usize = 2048;
/// New samples for each look at the sound, 86 times a second.
const HOP: usize = 512;
const BANDS: usize = 24;
const LOWEST: f32 = 40.0;
const HIGHEST: f32 = 14_000.0;
/// How many past moments Echo can show, about a second and a half.
const PAST: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Music {
    /// A bar for each pitch, from low on the left to high on the right.
    Spectrum,
    /// Everything pulses with the bass.
    Beat,
    /// Loudness travels outwards from the middle.
    Echo,
    /// Fills up with the loudness.
    Level,
}

impl Music {
    pub const ALL: [Music; 4] = [Music::Spectrum, Music::Beat, Music::Echo, Music::Level];

    pub fn id(self) -> &'static str {
        match self {
            Music::Spectrum => "music-spectrum",
            Music::Beat => "music-beat",
            Music::Echo => "music-echo",
            Music::Level => "music-level",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Music::Spectrum => "Spectrum",
            Music::Beat => "Beat",
            Music::Echo => "Echo",
            Music::Level => "Level",
        }
    }

    pub fn from_id(id: &str) -> Option<Music> {
        Music::ALL.into_iter().find(|m| m.id() == id)
    }

    pub fn default_palette(self) -> Palette {
        use crate::effect::PALETTES;
        PALETTES[match self {
            Music::Spectrum => 2,
            Music::Beat => 1,
            Music::Echo => 6,
            Music::Level => 0,
        }]
        .1
    }

    pub fn has_direction(self) -> bool {
        self == Music::Level
    }
}

/// What can be heard at one moment. Everything goes from 0 to 1, whatever the
/// volume is.
#[derive(Clone, Debug, PartialEq)]
pub struct Sound {
    bands: [f32; BANDS],
    level: f32,
    /// Jumps to 1 with each beat and fades out.
    beat: f32,
    /// Counts the beats.
    beats: u32,
    /// Loudness of the bass, the newest first.
    past: [f32; PAST],
}

impl Default for Sound {
    fn default() -> Sound {
        Sound { bands: [0.0; BANDS], level: 0.0, beat: 0.0, beats: 0, past: [0.0; PAST] }
    }
}

impl Sound {
    /// Made-up music for thumbnails.
    pub fn demo(t: f32) -> Sound {
        let pulse = |t: f32| (-(t * 1.8).rem_euclid(1.0) * 3.5).exp();
        let mut s = Sound { beat: pulse(t), beats: (t * 1.8) as u32, ..Sound::default() };
        for (i, b) in s.bands.iter_mut().enumerate() {
            let x = i as f32 / BANDS as f32;
            let tune = 0.5 + 0.5 * (t * 2.3 + x * 9.0).sin() * (t * 1.1 - x * 5.0).cos();
            *b = (0.25 + 0.6 * tune) * (1.0 - 0.45 * x) + 0.3 * s.beat * (1.0 - x).powi(3);
        }
        s.level = 0.35 + 0.45 * s.beat;
        s.past = std::array::from_fn(|i| pulse(t - i as f32 * HOP as f32 / RATE as f32).powf(0.7));
        s
    }

    /// Smoothly between two bars.
    fn band(&self, x: f32) -> f32 {
        let at = (x.clamp(0.0, 1.0) * BANDS as f32 - 0.5).clamp(0.0, (BANDS - 1) as f32);
        let i = at as usize;
        self.bands[i] + (self.bands[(i + 1).min(BANDS - 1)] - self.bands[i]) * at.fract()
    }
}

/// The latest sound, shared between whoever listens and the lights.
#[derive(Debug, Default)]
pub struct Heard(RwLock<Arc<Sound>>);

impl Heard {
    pub fn get(&self) -> Arc<Sound> {
        self.0.read().unwrap().clone()
    }
    pub fn set(&self, s: Sound) {
        *self.0.write().unwrap() = Arc::new(s);
    }
}

/// Follows sound as it comes in.
pub struct Ear {
    samples: Vec<f32>,
    fresh: usize,
    window: Vec<f32>,
    /// First and last frequency step of each bar.
    ranges: Vec<(usize, usize)>,
    /// The loudest of the last seconds, for bars and as a whole.
    loudest: (f32, f32),
    bass_usual: f32,
    /// Bass of the last few looks, to tell a hit from a long note.
    bass_before: [f32; 6],
    since_beat: usize,
    now: Sound,
}

impl Default for Ear {
    fn default() -> Ear {
        let edge = |i: usize| LOWEST * (HIGHEST / LOWEST).powf(i as f32 / BANDS as f32) * WINDOW as f32 / RATE as f32;
        let ranges = (0..BANDS)
            .map(|i| {
                let from = edge(i).round().max(1.0) as usize;
                (from, (edge(i + 1).round() as usize).max(from + 1))
            })
            .collect();
        let window = (0..WINDOW).map(|i| 0.5 - 0.5 * (TAU * i as f32 / WINDOW as f32).cos()).collect();
        Ear {
            samples: vec![0.0; WINDOW],
            fresh: 0,
            window,
            ranges,
            loudest: (0.0, 0.0),
            bass_usual: 0.0,
            bass_before: [0.0; 6],
            since_beat: usize::MAX / 2,
            now: Sound::default(),
        }
    }
}

impl Ear {
    /// Takes in new samples. Returns the sound if enough came for another look.
    pub fn hear(&mut self, samples: impl IntoIterator<Item = f32>) -> Option<Sound> {
        let mut looked = false;
        for s in samples {
            self.samples.push(if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 });
            self.fresh += 1;
            if self.fresh == HOP {
                self.fresh = 0;
                let old = self.samples.len() - WINDOW;
                self.samples.drain(..old);
                self.look();
                looked = true;
            }
        }
        looked.then(|| self.now.clone())
    }

    fn look(&mut self) {
        let mut re: Vec<f32> = self.samples.iter().zip(&self.window).map(|(s, w)| s * w).collect();
        let mut im = vec![0.0; WINDOW];
        fft(&mut re, &mut im);
        let power = |i: usize| (re[i] * re[i] + im[i] * im[i]).sqrt() * 4.0 / WINDOW as f32;
        // Music has less energy in high notes. This evens it out.
        let raw: Vec<f32> = self
            .ranges
            .iter()
            .enumerate()
            .map(|(i, (a, b))| (*a..*b).map(power).fold(0.0, f32::max) * (1.0 + 5.0 * (i as f32 / BANDS as f32).powi(2)))
            .collect();
        let recent = &self.samples[WINDOW - HOP * 2..];
        let level = (recent.iter().map(|s| s * s).sum::<f32>() / recent.len() as f32).sqrt();

        // Quiet music fills the lights too, but noise in silence doesn't.
        let steps = RATE as f32 / HOP as f32;
        let forget = (-1.0 / (6.0 * steps)).exp();
        self.loudest.0 = raw.iter().copied().fold(self.loudest.0 * forget, f32::max).max(0.004);
        self.loudest.1 = (self.loudest.1 * forget).max(level).max(0.004);

        // Nothing but the noise of an idle sound card
        let quiet = level < 0.0015;
        let fall = (-1.0 / (0.16 * steps)).exp();
        let follow = |old: f32, new: f32| if new > old { old + (new - old) * 0.7 } else { new + (old - new) * fall };
        for (b, r) in self.now.bands.iter_mut().zip(&raw) {
            *b = follow(*b, if quiet { 0.0 } else { (r / self.loudest.0).powf(0.7) });
        }
        self.now.level = follow(self.now.level, if quiet { 0.0 } else { level / self.loudest.1 });

        // A beat is bass well above what it was in the last second.
        let bass = raw[..5].iter().sum::<f32>() / 5.0 / self.loudest.0;
        let rising = bass > self.bass_before.iter().copied().fold(f32::MAX, f32::min) * 1.3;
        self.bass_before.rotate_right(1);
        self.bass_before[0] = bass;
        self.since_beat += 1;
        if !quiet && rising && bass > 0.2 && bass > self.bass_usual * 1.4 && self.since_beat as f32 > 0.24 * steps {
            (self.now.beat, self.now.beats, self.since_beat) = (1.0, self.now.beats.wrapping_add(1), 0);
        } else {
            self.now.beat *= (-1.0 / (0.2 * steps)).exp();
        }
        self.bass_usual += (bass - self.bass_usual) * (1.0 - (-1.0 / (0.7 * steps)).exp());
        self.now.past.rotate_right(1);
        self.now.past[0] = (bass * 0.6 + self.now.level * 0.6).min(1.0);
        if quiet {
            self.now.past[0] = 0.0;
        }
    }
}

/// In place; the length has to be a power of two.
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        for k in 0..len / 2 {
            let (wi, wr) = (-2.0 * PI * k as f32 / len as f32).sin_cos();
            for a in (k..n).step_by(len) {
                let b = a + len / 2;
                let (xr, xi) = (re[b] * wr - im[b] * wi, re[b] * wi + im[b] * wr);
                (re[b], im[b]) = (re[a] - xr, im[a] - xi);
                (re[a], im[a]) = (re[a] + xr, im[a] + xi);
            }
        }
        len <<= 1;
    }
}

/// A music effect with its settings filled in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tune {
    pub music: Music,
    pub palette: Palette,
    pub direction: Direction,
}

impl Tune {
    /// `t` moves the colours along; the rest comes from the sound.
    pub fn at(&self, p: Point, t: f32, s: &Sound) -> Rgb {
        let colors = self.palette.map(Light::from);
        let drift = t * 0.04;
        match self.music {
            Music::Spectrum => {
                let height = 1.0 - p.y;
                let lit = smooth(-0.1, 0.06, s.band(p.x) - height);
                mix(&colors, 0.05 + p.x * 0.55 + drift).dim(0.05 + 0.95 * lit)
            }
            Music::Beat => {
                // The next colour with every beat.
                let color = colors[s.beats as usize % 3];
                color.dim(0.06 + 0.2 * s.level + 0.8 * s.beat)
            }
            Music::Echo => {
                let away = (p.x - 0.5).hypot((p.y - 0.5) * 0.75) / 0.63;
                let at = (away * (PAST - 1) as f32).clamp(0.0, (PAST - 1) as f32);
                let i = at as usize;
                let loud = s.past[i] + (s.past[(i + 1).min(PAST - 1)] - s.past[i]) * at.fract();
                mix(&colors, away * 0.5 - drift).dim(0.04 + loud * loud * (1.15 - 0.5 * away))
            }
            Music::Level => {
                let along = match self.direction {
                    Direction::Right => p.x,
                    Direction::Left => 1.0 - p.x,
                    Direction::Down => p.y,
                    Direction::Up => 1.0 - p.y,
                };
                mix(&colors, along * 0.6 + drift).dim(0.05 + 0.95 * smooth(-0.08, 0.05, s.level - along))
            }
        }
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f32, loud: f32, from: usize, n: usize) -> impl Iterator<Item = f32> {
        (from..from + n).map(move |i| (TAU * hz * i as f32 / RATE as f32).sin() * loud)
    }

    #[test]
    fn hears_pitch_at_any_volume() {
        for (hz, bar) in [(60.0, 1), (440.0, 9), (8000.0, 21)] {
            for loud in [0.02, 0.8] {
                let mut ear = Ear::default();
                let s = ear.hear(tone(hz, loud, 0, RATE)).unwrap();
                let top = (0..BANDS).max_by(|a, b| s.bands[*a].total_cmp(&s.bands[*b])).unwrap();
                assert!(top.abs_diff(bar) <= 1, "{hz} Hz came out at {top}");
                assert!(s.bands[top] > 0.9 && s.level > 0.9, "{hz} Hz at {loud}: {} {}", s.bands[top], s.level);
                assert!(s.bands[(top + 12) % BANDS] < 0.1);
            }
        }
    }

    #[test]
    fn counts_beats_and_stays_calm_otherwise() {
        let mut ear = Ear::default();
        // Two kicks a second over a steady tone, for eight seconds.
        let song = (0..RATE * 8).map(|i| {
            let t = i as f32 / RATE as f32;
            let kick = (TAU * 55.0 * t).sin() * (-(t * 2.0).fract() * 9.0).exp();
            0.5 * kick + 0.1 * (TAU * 900.0 * t).sin()
        });
        let s = ear.hear(song).unwrap();
        assert!((15..=17).contains(&s.beats), "{} beats", s.beats);

        let mut ear = Ear::default();
        assert!(ear.hear(tone(100.0, 0.5, 0, RATE * 5)).unwrap().beats <= 1);
        // Silence, and the faint noise of an idle sound card.
        let mut ear = Ear::default();
        let s = ear.hear((0..RATE * 3).map(|i| if i % 7 < 3 { 0.0002 } else { -0.0001 })).unwrap();
        assert_eq!(s.beats, 0);
        assert!(s.level < 0.1 && s.bands.iter().all(|b| *b < 0.2), "{s:?}");
    }

    #[test]
    fn every_music_effect_reacts() {
        for music in Music::ALL {
            assert_eq!(Music::from_id(music.id()), Some(music));
            let tune = Tune { music, palette: music.default_palette(), direction: Direction::Up };
            let sum = |s: &Sound| -> u32 {
                (0..100)
                    .map(|i| {
                        let c = tune.at(Point { x: (i % 10) as f32 / 9.0, y: (i / 10) as f32 / 9.0 }, 3.0, s);
                        c.0 as u32 + c.1 as u32 + c.2 as u32
                    })
                    .sum()
            };
            let loud = (0..40).map(|i| sum(&Sound::demo(i as f32 * 0.1))).max().unwrap();
            let still = sum(&Sound::default());
            assert!(still > 0 && loud > still * 4, "{}: {still} to {loud}", music.id());
        }
    }
}
