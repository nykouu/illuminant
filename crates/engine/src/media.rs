//! Moving pictures as a light source: stored films and live images.

use crate::effect::{Look, Point};
use crate::game::{Arena, Scenery, Span};
use crate::kit::Place;
use crate::music::{Heard, Sound, Tune};
use illuminant_client::Rgb;
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, RwLock};
use std::{fs, io};

const MAGIC: &[u8; 8] = b"ILFILM01";

/// Three bytes per pixel, rows from the top.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<u8>,
}

impl Picture {
    pub fn black(w: usize, h: usize) -> Picture {
        Picture { w, h, rgb: vec![0; w * h * 3] }
    }

    /// The colour at a point, with the picture stretched over the lights.
    pub fn at(&self, p: Point) -> Rgb {
        to_rgb(sample(self.w, self.h, &self.rgb, p))
    }

    /// Stronger colours. LEDs mix paler than a screen.
    pub fn vivid(mut self) -> Picture {
        for p in self.rgb.as_chunks_mut::<3>().0 {
            let grey = 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32;
            p.iter_mut().for_each(|c| *c = (grey + (*c as f32 - grey) * 1.4).round() as u8);
        }
        self
    }
}

/// Smoothly interpolated colour, with the picture stretched over the canvas.
fn sample(w: usize, h: usize, rgb: &[u8], p: Point) -> [f32; 3] {
    let x = (p.x.clamp(0.0, 1.0) * w as f32 - 0.5).clamp(0.0, (w - 1) as f32);
    let y = (p.y.clamp(0.0, 1.0) * h as f32 - 0.5).clamp(0.0, (h - 1) as f32);
    let (x0, y0) = (x as usize, y as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x.fract(), y.fract());
    std::array::from_fn(|c| {
        let at = |x: usize, y: usize| rgb[(y * w + x) * 3 + c] as f32;
        let top = at(x0, y0) * (1.0 - fx) + at(x1, y0) * fx;
        let bottom = at(x0, y1) * (1.0 - fx) + at(x1, y1) * fx;
        top * (1.0 - fy) + bottom * fy
    })
}

fn to_rgb(c: [f32; 3]) -> Rgb {
    Rgb(c[0].round() as u8, c[1].round() as u8, c[2].round() as u8)
}

/// A short, tiny video that repeats. Kept uncompressed, so any moment is
/// available at once and playing it costs next to nothing.
#[derive(Debug, PartialEq)]
pub struct Film {
    w: usize,
    h: usize,
    fps: f32,
    frames: Vec<u8>,
}

impl Film {
    /// `None` unless there is at least one whole frame.
    pub fn new(w: usize, h: usize, fps: f32, mut frames: Vec<u8>) -> Option<Film> {
        let size = w.checked_mul(h)?.checked_mul(3)?;
        if size == 0 || frames.len() < size || !(0.1..=240.0).contains(&fps) {
            return None;
        }
        frames.truncate(frames.len() / size * size);
        Some(Film { w, h, fps, frames })
    }

    fn size(&self) -> usize {
        self.w * self.h * 3
    }
    pub fn len(&self) -> usize {
        self.frames.len() / self.size()
    }
    /// A film has at least one frame.
    pub fn is_empty(&self) -> bool {
        false
    }
    pub fn seconds(&self) -> f32 {
        self.len() as f32 / self.fps
    }
    fn frame(&self, n: usize) -> &[u8] {
        &self.frames[n * self.size()..][..self.size()]
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let mut out = MAGIC.to_vec();
        out.extend((self.w as u32).to_le_bytes());
        out.extend((self.h as u32).to_le_bytes());
        out.extend(self.fps.to_le_bytes());
        out.extend(&self.frames);
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(path, out)
    }

    pub fn load(path: &Path) -> io::Result<Film> {
        Film::read(path, usize::MAX)
    }

    /// Only the beginning, for thumbnails.
    pub fn load_start(path: &Path, frames: usize) -> io::Result<Film> {
        Film::read(path, frames)
    }

    fn read(path: &Path, frames: usize) -> io::Result<Film> {
        let mut file = fs::File::open(path)?;
        let mut data = vec![];
        file.by_ref().take(20).read_to_end(&mut data)?;
        let bad = || io::Error::new(io::ErrorKind::InvalidData, "not an Illuminant film");
        if data.len() < 20 || &data[..8] != MAGIC {
            return Err(bad());
        }
        let word = |i: usize| <[u8; 4]>::try_from(&data[i..i + 4]).unwrap();
        let (w, h, fps) = (u32::from_le_bytes(word(8)), u32::from_le_bytes(word(12)), f32::from_le_bytes(word(16)));
        data.clear();
        let limit = (w as u64 * h as u64).saturating_mul(3).saturating_mul(frames as u64);
        file.take(limit).read_to_end(&mut data)?;
        Film::new(w as usize, h as usize, fps, data).ok_or_else(bad)
    }
}

/// An image that something else keeps redrawing, like a shader.
#[derive(Debug)]
pub struct Live(RwLock<Arc<Picture>>);

impl Live {
    pub fn new(p: Picture) -> Live {
        Live(RwLock::new(Arc::new(p)))
    }
    pub fn set(&self, p: Picture) {
        *self.0.write().unwrap() = Arc::new(p);
    }
    pub fn get(&self) -> Arc<Picture> {
        self.0.read().unwrap().clone()
    }
}

/// Moves from one picture to the next without jumps.
#[derive(Default)]
pub struct Glide {
    size: (usize, usize),
    now: Vec<f32>,
}

impl Glide {
    /// Goes `part` of the way, from 0 to 1, and returns where that is.
    pub fn towards(&mut self, goal: &Picture, part: f32) -> Picture {
        if self.size != (goal.w, goal.h) {
            self.size = (goal.w, goal.h);
            self.now = goal.rgb.iter().map(|c| *c as f32).collect();
        }
        for (now, goal) in self.now.iter_mut().zip(&goal.rgb) {
            *now += (*goal as f32 - *now) * part.clamp(0.0, 1.0);
        }
        Picture { w: goal.w, h: goal.h, rgb: self.now.iter().map(|c| c.round() as u8).collect() }
    }
}

/// Where the light comes from.
#[derive(Clone, Debug)]
pub enum Source {
    Look(Look),
    Film(Arc<Film>),
    Live(Arc<Live>),
    /// Without anything heard, it plays along to made-up music.
    Music(Tune, Option<Arc<Heard>>),
    /// With where the lights are, and what kind of device they belong to.
    Game(Arc<Arena>, Span, Place),
}

impl Source {
    /// Fixes one moment, so that every light in a frame agrees.
    pub fn at_time(&self, t: f32) -> Moment<'_> {
        match self {
            Source::Look(look) => Moment::Look(look, t),
            Source::Film(film) => {
                let position = (t * film.fps).rem_euclid(film.len() as f32);
                let first = (position as usize).min(film.len() - 1);
                Moment::Film(film, first, (first + 1) % film.len(), position.fract())
            }
            Source::Live(live) => Moment::Live(live.get()),
            Source::Music(tune, Some(heard)) => Moment::Music(tune, t, heard.get()),
            Source::Music(tune, None) => Moment::Music(tune, t, Arc::new(Sound::demo(t))),
            Source::Game(arena, span, place) => Moment::Game(Scenery::new(arena, *span, *place, t)),
        }
    }
}

impl From<Look> for Source {
    fn from(look: Look) -> Source {
        Source::Look(look)
    }
}

pub enum Moment<'a> {
    Look(&'a Look, f32),
    /// Two neighbouring frames and how far along between them.
    Film(&'a Film, usize, usize, f32),
    Live(Arc<Picture>),
    Music(&'a Tune, f32, Arc<Sound>),
    Game(Scenery),
}

impl Moment<'_> {
    pub fn at(&self, p: Point) -> Rgb {
        match self {
            Moment::Look(look, t) => look.at(p, *t),
            Moment::Film(f, a, b, mix) => {
                let (a, b) = (sample(f.w, f.h, f.frame(*a), p), sample(f.w, f.h, f.frame(*b), p));
                to_rgb(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * mix))
            }
            Moment::Music(tune, t, sound) => tune.at(p, *t, sound),
            Moment::Game(scenery) => scenery.at(p),
            Moment::Live(pic) => pic.at(p),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn film() -> Film {
        // Two frames of 2x1: red|green, then blue|blue. The extra byte is dropped.
        Film::new(2, 1, 10.0, vec![255, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 255, 7]).unwrap()
    }

    #[test]
    fn film_plays_blends_and_repeats() {
        let source = Source::Film(Arc::new(film()));
        let left = Point { x: 0.0, y: 0.5 };
        assert_eq!(source.at_time(0.0).at(left), Rgb(255, 0, 0));
        assert_eq!(source.at_time(0.0).at(Point { x: 1.0, y: 0.5 }), Rgb(0, 255, 0));
        assert_eq!(source.at_time(0.1).at(left), Rgb(0, 0, 255));
        assert_eq!(source.at_time(0.05).at(left), Rgb(128, 0, 128));
        assert_eq!(source.at_time(0.2).at(left), Rgb(255, 0, 0));
        for i in 0..1000 {
            source.at_time(i as f32 * 14.39).at(left);
        }
    }

    #[test]
    fn pictures_glide_and_get_stronger() {
        let dot = |r, g, b| Picture { w: 1, h: 1, rgb: vec![r, g, b] };
        let mut glide = Glide::default();
        assert_eq!(glide.towards(&dot(100, 0, 0), 0.5), dot(100, 0, 0), "the first one is there at once");
        assert_eq!(glide.towards(&dot(0, 100, 0), 0.5), dot(50, 50, 0));
        assert_eq!(glide.towards(&dot(0, 100, 0), 1.0), dot(0, 100, 0));
        assert_eq!(dot(80, 80, 80).vivid(), dot(80, 80, 80));
        assert_eq!(dot(255, 0, 0).vivid(), dot(255, 0, 0));
        let strong = dot(150, 100, 100).vivid().rgb;
        assert!(strong[0] > 150 && strong[1] < 100);
    }

    #[test]
    fn film_survives_saving() {
        let path = std::env::temp_dir().join(format!("illuminant-{}.film", std::process::id()));
        film().save(&path).unwrap();
        assert_eq!(Film::load(&path).unwrap(), film());
        assert_eq!(Film::load_start(&path, 1).unwrap().len(), 1);
        fs::write(&path, b"something else entirely").unwrap();
        assert!(Film::load(&path).is_err());
        fs::remove_file(path).unwrap();
        assert!(Film::new(2, 1, 10.0, vec![1; 5]).is_none());
        assert!(Film::new(usize::MAX, 9, 10.0, vec![1; 5]).is_none());
    }
}
