//! Effects the user added: their files, and turning them into light.

use crate::import;
use crate::shader::{Inputs, Program, Renderer};
use gtk::glib;
use illuminant_client::Rgb;
use illuminant_engine::media::{Film, Live, Picture, Source};
use illuminant_engine::settings::{Custom, CustomKind, Tuning};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Thumbnails show this many frames, which is ten seconds.
const START: usize = 240;

pub struct Library {
    dir: PathBuf,
    renderer: OnceCell<Result<Renderer, String>>,
    /// What is playing: under "" for all devices, and under a device's ID for
    /// one with its own.
    films: RefCell<HashMap<String, (String, Arc<Film>)>>,
    shaders: RefCell<HashMap<String, Shader>>,
    previews: RefCell<HashMap<String, Source>>,
}

struct Shader {
    id: String,
    /// Or why it doesn't run.
    program: Result<Program, String>,
    live: Arc<Live>,
    frame: Cell<i32>,
    next: Cell<Option<Instant>>,
    colors: Cell<[Rgb; 3]>,
}

fn black() -> Source {
    Source::Live(Arc::new(Live::new(Picture::black(1, 1))))
}

impl Library {
    pub fn new() -> Library {
        Library {
            dir: glib::user_data_dir().join("illuminant").join("effects"),
            renderer: OnceCell::new(),
            films: RefCell::default(),
            shaders: RefCell::default(),
            previews: RefCell::default(),
        }
    }

    fn file(&self, id: &str, kind: CustomKind) -> PathBuf {
        let ext = match kind {
            CustomKind::Film => "film",
            CustomKind::Shader => "glsl",
        };
        // IDs are numbers, but the settings file can be edited by hand.
        let id: String = id.chars().filter(char::is_ascii_alphanumeric).collect();
        self.dir.join(format!("{id}.{ext}"))
    }

    pub fn renderer(&self) -> Result<&Renderer, String> {
        self.renderer.get_or_init(Renderer::new).as_ref().map_err(Clone::clone)
    }

    pub fn save_film(&self, id: &str, film: &Film) -> std::io::Result<()> {
        self.forget_cached(id);
        film.save(&self.file(id, CustomKind::Film))
    }

    pub fn save_shader(&self, id: &str, source: &str) -> std::io::Result<()> {
        self.forget_cached(id);
        std::fs::create_dir_all(&self.dir)?;
        std::fs::write(self.file(id, CustomKind::Shader), source)
    }

    pub fn shader_source(&self, id: &str) -> String {
        std::fs::read_to_string(self.file(id, CustomKind::Shader)).unwrap_or_default()
    }

    pub fn delete(&self, custom: &Custom) {
        self.forget_cached(&custom.id);
        if let Err(e) = std::fs::remove_file(self.file(&custom.id, custom.kind)) {
            eprintln!("Couldn't delete an effect: {e}");
        }
    }

    fn forget_cached(&self, id: &str) {
        self.previews.borrow_mut().retain(|k, _| k.split(' ').next() != Some(id));
        self.films.borrow_mut().retain(|_, f| f.0 != id);
        self.drop_shaders(|_, s| s.id == id);
    }

    fn drop_shaders(&self, gone: impl Fn(&str, &Shader) -> bool) {
        for (_, s) in self.shaders.borrow_mut().extract_if(|k, s| gone(k, s)) {
            if let (Ok(p), Ok(r)) = (s.program, self.renderer()) {
                r.forget(p);
            }
        }
    }

    /// Lets go of everything that isn't played any more.
    pub fn keep(&self, playing: impl Fn(&str) -> bool) {
        self.films.borrow_mut().retain(|k, _| playing(k));
        self.drop_shaders(|k, _| !playing(k));
    }

    /// Light for the lamps. Keeps the film or shader ready to play.
    pub fn play(&self, slot: &str, custom: Option<&Custom>, colors: [Rgb; 3]) -> Source {
        let Some(custom) = custom else { return black() };
        match custom.kind {
            CustomKind::Film => {
                let known = self.films.borrow().values().find(|f| f.0 == custom.id).cloned();
                let film = known.map(|f| Ok(f.1)).unwrap_or_else(|| Film::load(&self.file(&custom.id, custom.kind)).map(Arc::new));
                match film {
                    Ok(film) => {
                        self.films.borrow_mut().insert(slot.into(), (custom.id.clone(), film.clone()));
                        Source::Film(film)
                    }
                    Err(e) => {
                        eprintln!("Couldn't load “{}”: {e}", custom.name);
                        black()
                    }
                }
            }
            CustomKind::Shader => {
                if self.shaders.borrow().get(slot).is_none_or(|s| s.id != custom.id) {
                    self.drop_shaders(|k, _| k == slot);
                    let program = self.renderer().and_then(|r| r.compile(&self.shader_source(&custom.id)));
                    if let Err(e) = &program {
                        eprintln!("Couldn't start “{}”: {e}", custom.name);
                    }
                    let live = Arc::new(Live::new(Picture::black(1, 1)));
                    let shader = Shader { id: custom.id.clone(), program, live, frame: Cell::new(0), next: Cell::new(None), colors: Cell::new(colors) };
                    self.shaders.borrow_mut().insert(slot.into(), shader);
                }
                self.draw(slot, 0.0, colors, true);
                self.shaders.borrow().get(slot).map_or_else(black, |s| Source::Live(s.live.clone()))
            }
        }
    }

    /// Why a shader doesn't run, if it is playing and doesn't.
    pub fn problem(&self, id: &str) -> Option<String> {
        self.shaders.borrow().values().find(|s| s.id == id)?.program.as_ref().err().cloned()
    }

    /// Draws the next picture of a playing shader. A shader that is too
    /// much for the graphics card gets fewer pictures instead of freezing
    /// the window.
    pub fn draw(&self, slot: &str, time: f32, colors: [Rgb; 3], only_if_empty: bool) {
        let started = Instant::now();
        let shaders = self.shaders.borrow();
        let Some(s) = shaders.get(slot) else { return };
        if s.next.get().is_some_and(|n| started < n) || (only_if_empty && s.live.get().w > 1) {
            return;
        }
        if let (Ok(program), Ok(r)) = (&s.program, self.renderer()) {
            s.colors.set(colors);
            s.frame.set(s.frame.get().wrapping_add(1).max(0));
            s.live.set(r.render(program, &Inputs { time, frame: s.frame.get(), colors }));
        }
        let took = started.elapsed();
        s.next.set((took > Duration::from_millis(8)).then(|| Instant::now() + took * 3));
    }

    /// A cheap stand-in for thumbnails: the start of a film, or one picture
    /// of a shader.
    pub fn preview(&self, custom: Option<&Custom>, tuning: &Tuning) -> Source {
        let Some(custom) = custom else { return black() };
        let colors = shader_colors(tuning);
        let key = match custom.kind {
            CustomKind::Film => custom.id.clone(),
            CustomKind::Shader => format!("{} {colors:?}", custom.id),
        };
        if let Some(source) = self.previews.borrow().get(&key) {
            return source.clone();
        }
        let source = match custom.kind {
            CustomKind::Film => Film::load_start(&self.file(&custom.id, custom.kind), START).ok().map(|f| Source::Film(Arc::new(f))),
            CustomKind::Shader => self.renderer().ok().and_then(|r| {
                let program = r.compile(&self.shader_source(&custom.id)).ok()?;
                let picture = r.render(&program, &Inputs { time: 4.0, frame: 240, colors });
                r.forget(program);
                Some(Source::Live(Arc::new(Live::new(picture))))
            }),
        }
        .unwrap_or_else(black);
        let mut previews = self.previews.borrow_mut();
        // Dragging through colours makes many.
        if previews.len() > 200 {
            previews.clear();
        }
        previews.insert(key, source.clone());
        source
    }

    /// The live picture, while this shader is playing.
    pub fn live(&self, id: &str, colors: [Rgb; 3]) -> Option<Source> {
        let shaders = self.shaders.borrow();
        shaders.values().find(|s| s.id == id && s.colors.get() == colors && s.program.is_ok()).map(|s| Source::Live(s.live.clone()))
    }

    pub fn is_still(&self, id: &str) -> bool {
        matches!(self.previews.borrow().get(id), Some(Source::Film(f)) if f.len() == 1)
    }
}

/// Colours for shaders that ask for them.
pub fn shader_colors(tuning: &Tuning) -> [Rgb; 3] {
    tuning.palette().unwrap_or(illuminant_engine::effect::PALETTES[0].1)
}

pub fn too_long() -> String {
    format!("Only the first {} minutes were kept", import::MAX_SECONDS / 60)
}
