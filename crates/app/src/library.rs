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
    /// The film that is playing.
    film: RefCell<Option<(String, Arc<Film>)>>,
    /// The shader that is playing, or why it isn't.
    shader: RefCell<Option<(String, Result<Program, String>)>>,
    live: Arc<Live>,
    frame: Cell<i32>,
    next: Cell<Option<Instant>>,
    previews: RefCell<HashMap<String, Source>>,
}

fn black() -> Source {
    Source::Live(Arc::new(Live::new(Picture::black(1, 1))))
}

impl Library {
    pub fn new() -> Library {
        Library {
            dir: glib::user_data_dir().join("illuminant").join("effects"),
            renderer: OnceCell::new(),
            film: RefCell::default(),
            shader: RefCell::default(),
            live: Arc::new(Live::new(Picture::black(1, 1))),
            frame: Cell::new(0),
            next: Cell::new(None),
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
        self.previews.borrow_mut().remove(id);
        self.film.borrow_mut().take_if(|f| f.0 == id);
        if let Some((_, Ok(program))) = self.shader.borrow_mut().take_if(|s| s.0 == id) {
            if let Ok(r) = self.renderer() {
                r.forget(program);
            }
        }
    }

    /// Light for the lamps. Keeps the film or shader ready to play.
    pub fn play(&self, custom: Option<&Custom>, colors: [Rgb; 3]) -> Source {
        let Some(custom) = custom else { return black() };
        match custom.kind {
            CustomKind::Film => {
                if let Some((id, film)) = &*self.film.borrow() {
                    if *id == custom.id {
                        return Source::Film(film.clone());
                    }
                }
                match Film::load(&self.file(&custom.id, custom.kind)) {
                    Ok(film) => {
                        let film = Arc::new(film);
                        *self.film.borrow_mut() = Some((custom.id.clone(), film.clone()));
                        Source::Film(film)
                    }
                    Err(e) => {
                        eprintln!("Couldn't load “{}”: {e}", custom.name);
                        black()
                    }
                }
            }
            CustomKind::Shader => {
                if self.shader.borrow().as_ref().is_none_or(|s| s.0 != custom.id) {
                    let program = self.renderer().and_then(|r| r.compile(&self.shader_source(&custom.id)));
                    if let Err(e) = &program {
                        eprintln!("Couldn't start “{}”: {e}", custom.name);
                        self.live.set(Picture::black(1, 1));
                    }
                    let old = self.shader.borrow_mut().replace((custom.id.clone(), program));
                    if let (Some((_, Ok(old))), Ok(r)) = (old, self.renderer()) {
                        r.forget(old);
                    }
                }
                self.next.set(None);
                self.draw(0.0, colors, true);
                Source::Live(self.live.clone())
            }
        }
    }

    /// Why a shader doesn't run, if it is the current one and doesn't.
    pub fn problem(&self, id: &str) -> Option<String> {
        self.shader.borrow().as_ref().filter(|s| s.0 == id).and_then(|s| s.1.as_ref().err().cloned())
    }

    /// Draws the next picture of the current shader. A shader that is too
    /// much for the graphics card gets fewer pictures instead of freezing
    /// the window.
    pub fn draw(&self, time: f32, colors: [Rgb; 3], only_if_empty: bool) {
        let started = Instant::now();
        if self.next.get().is_some_and(|n| started < n) || (only_if_empty && self.live.get().w > 1) {
            return;
        }
        if let (Some((_, Ok(program))), Ok(r)) = (&*self.shader.borrow(), self.renderer()) {
            self.frame.set(self.frame.get().wrapping_add(1).max(0));
            self.live.set(r.render(program, &Inputs { time, frame: self.frame.get(), colors }));
        }
        let took = started.elapsed();
        self.next.set((took > Duration::from_millis(8)).then(|| Instant::now() + took * 3));
    }

    /// A cheap stand-in for thumbnails: the start of a film, or one picture
    /// of a shader.
    pub fn preview(&self, custom: Option<&Custom>, tuning: &Tuning) -> Source {
        let Some(custom) = custom else { return black() };
        if let Some(source) = self.previews.borrow().get(&custom.id) {
            return source.clone();
        }
        let source = match custom.kind {
            CustomKind::Film => Film::load_start(&self.file(&custom.id, custom.kind), START).ok().map(|f| Source::Film(Arc::new(f))),
            CustomKind::Shader => self.renderer().ok().and_then(|r| {
                let program = r.compile(&self.shader_source(&custom.id)).ok()?;
                let colors = shader_colors(tuning);
                let picture = r.render(&program, &Inputs { time: 4.0, frame: 240, colors });
                r.forget(program);
                Some(Source::Live(Arc::new(Live::new(picture))))
            }),
        }
        .unwrap_or_else(black);
        self.previews.borrow_mut().insert(custom.id.clone(), source.clone());
        source
    }

    /// The live picture, while this shader is the one playing.
    pub fn live(&self, id: &str) -> Option<Source> {
        let playing = self.shader.borrow().as_ref().is_some_and(|s| s.0 == id && s.1.is_ok());
        playing.then(|| Source::Live(self.live.clone()))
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
