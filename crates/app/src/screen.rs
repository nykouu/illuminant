//! The Screen effect: the lights take on the colours of the screen.

use crate::gamemode;
use crate::screencast::{self, Stream};
use crate::screencopy::{self, End, SIZE};
use crate::state::{Change, State};
use adw::prelude::*;
use gtk::{gdk, glib};
use illuminant_engine::media::{Glide, Live, Picture, Source};
use illuminant_engine::settings::Choice;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const STEP: Duration = Duration::from_millis(25);

/// Where new pictures go, from whatever thread they come.
struct Feed {
    stop: AtomicBool,
    goal: Mutex<Option<Picture>>,
}

struct Run {
    feed: Arc<Feed>,
    monitor: String,
    cast: RefCell<Option<Stream>>,
}

impl Drop for Run {
    fn drop(&mut self) {
        self.feed.stop.store(true, Relaxed);
    }
}

pub struct Screen {
    live: Arc<Live>,
    still: Arc<Live>,
    run: RefCell<Option<Rc<Run>>>,
    /// How quickly the lights follow, in thousandths of the way per step.
    pace: Arc<AtomicU32>,
    problem: RefCell<Option<String>>,
    /// The desktop asks for the screen itself.
    asks: Cell<bool>,
    /// Set once the app is up. Nobody expects a question while logging in.
    settled: Cell<bool>,
}

impl Screen {
    pub fn new() -> Screen {
        Screen {
            live: Arc::new(Live::new(Picture::black(1, 1))),
            still: Arc::new(Live::new(landscape())),
            run: RefCell::default(),
            pace: Arc::default(),
            problem: RefCell::default(),
            asks: Cell::new(false),
            settled: Cell::new(false),
        }
    }

    pub fn source(&self) -> Source {
        Source::Live(self.live.clone())
    }

    pub fn preview(&self, playing: bool) -> Source {
        Source::Live(if playing && self.problem.borrow().is_none() { &self.live } else { &self.still }.clone())
    }

    /// Starts or stops watching. Called whenever the light changes.
    pub fn follow(&self, state: &Rc<State>, wanted: bool) {
        let settled = self.settled.replace(true);
        let settings = state.settings();
        // From lazy to immediate.
        let lag = 0.6 * (1.0 - settings.tuning_of(&Choice::Screen).speed as f32 / 100.0).powi(2) + 0.02;
        self.pace.store((1000.0 * (1.0 - (-STEP.as_secs_f32() / lag).exp())) as u32, Relaxed);
        let same = self.run.borrow().as_ref().map(|r| r.monitor == chosen(&settings.screen.monitor) || self.asks.get() || gamemode::is_here());
        match (wanted, same) {
            (false, Some(_)) => {
                self.run.take();
                self.problem.take();
            }
            (true, None | Some(false)) => self.start(state, settled),
            _ => {}
        }
    }

    /// Lets the user choose again, where the desktop asks.
    fn again(&self, state: &Rc<State>) {
        state.change(Change::Layout, |s| s.screen.token.clear());
        self.start(state, true);
    }

    fn start(&self, state: &Rc<State>, may_ask: bool) {
        let monitor = chosen(&state.settings().screen.monitor);
        let feed = Arc::new(Feed { stop: AtomicBool::new(false), goal: Mutex::default() });
        let run = Rc::new(Run { feed: feed.clone(), monitor: monitor.clone(), cast: RefCell::default() });
        self.run.replace(Some(run.clone()));
        self.problem.take();

        let (f, live, pace) = (feed.clone(), self.live.clone(), self.pace.clone());
        std::thread::spawn(move || {
            let mut glide = Glide::default();
            while !f.stop.load(Relaxed) {
                let goal = f.goal.lock().unwrap().clone();
                if let Some(goal) = goal {
                    let next = glide.towards(&goal, pace.load(Relaxed) as f32 / 1000.0);
                    // Once more after stopping would show an old picture.
                    if !f.stop.load(Relaxed) && *live.get() != next {
                        live.set(next);
                    }
                }
                std::thread::sleep(STEP);
            }
        });

        if gamemode::is_here() {
            return watch_game_mode(state, &run);
        }
        let (tell, told) = async_channel::bounded(1);
        if std::env::var("ILLUMINANT_SCREEN").is_ok_and(|v| v == "portal") {
            let _ = tell.try_send(End::Unsupported);
        } else {
            std::thread::spawn(move || {
                let end = screencopy::watch(&monitor, &feed.stop, |p| *feed.goal.lock().unwrap() = Some(p.vivid()));
                let _ = tell.send_blocking(end);
            });
        }
        let (st, run) = (Rc::downgrade(state), Rc::downgrade(&run));
        glib::spawn_future_local(async move {
            if !matches!(told.recv().await, Ok(End::Unsupported)) {
                return;
            }
            let Some(state) = st.upgrade() else { return };
            state.screen.asks.set(true);
            let token = state.settings().screen.token.clone();
            let fail = |state: &Rc<State>, text: &str| {
                // Unless it was turned off or started again since.
                if state.screen.run.borrow().as_ref().is_some_and(|r| Rc::downgrade(r).ptr_eq(&run)) {
                    state.screen.live.set(Picture::black(1, 1));
                    state.screen.problem.replace(Some(text.to_string()));
                    state.tell(Change::Light);
                }
            };
            if token.is_empty() && !may_ask {
                return fail(&state, "Choose a screen to go on");
            }
            state.tell(Change::Light);
            let Some(feed) = run.upgrade().map(|r| r.feed.clone()) else { return };
            let (st, r) = (Rc::downgrade(&state), run.clone());
            let ended = move || {
                let (Some(state), Some(run)) = (st.upgrade(), r.upgrade()) else { return };
                if state.screen.run.borrow().as_ref().is_some_and(|x| Rc::ptr_eq(x, &run)) {
                    state.screen.problem.replace(Some("Watching the screen was stopped".into()));
                    state.screen.live.set(Picture::black(1, 1));
                    run.feed.stop.store(true, Relaxed);
                    let state = state.clone();
                    // Not from inside the stream's own callback.
                    glib::idle_add_local_once(move || {
                        run.cast.take();
                        state.tell(Change::Light);
                    });
                }
            };
            let result = screencast::watch(&token, move |p| *feed.goal.lock().unwrap() = Some(p.vivid()), ended).await;
            match (result, run.upgrade()) {
                (Ok(cast), Some(run)) => {
                    // Each token works once.
                    let token = cast.token.clone();
                    state.change(Change::Layout, |s| s.screen.token = token.clone());
                    run.cast.replace(Some(cast));
                }
                (Err(None), _) => fail(&state, "No screen was chosen"),
                (Err(Some(e)), _) => {
                    eprintln!("Couldn't watch the screen: {e}");
                    fail(&state, &e);
                }
                _ => {}
            }
        });
    }
}

/// Follows gamescope's stream for as long as this run is wanted. Tries again
/// if it isn't there yet, or busy in a way that doesn't suit us.
fn watch_game_mode(state: &Rc<State>, run: &Rc<Run>) {
    let (st, r) = (Rc::downgrade(state), Rc::downgrade(run));
    glib::spawn_future_local(async move {
        loop {
            let (over, ends) = async_channel::bounded::<()>(1);
            let Some(feed) = r.upgrade().map(|r| r.feed.clone()) else { return };
            let ended = move || {
                let _ = over.try_send(());
            };
            let result = screencast::watch_gamescope(move |p| *feed.goal.lock().unwrap() = Some(p.vivid()), ended).await;
            let tell = |problem: Option<String>| {
                let (Some(state), Some(run)) = (st.upgrade(), r.upgrade()) else { return false };
                if !state.screen.run.borrow().as_ref().is_some_and(|x| Rc::ptr_eq(x, &run)) {
                    return false;
                }
                if problem.is_some() {
                    *run.feed.goal.lock().unwrap() = Some(Picture::black(1, 1));
                }
                if *state.screen.problem.borrow() != problem {
                    state.screen.problem.replace(problem);
                    state.tell(Change::Light);
                }
                true
            };
            let problem = match result {
                Ok(cast) => {
                    let Some(run) = r.upgrade() else { return };
                    run.cast.replace(Some(cast));
                    drop(run);
                    if !tell(None) {
                        return;
                    }
                    // Also ends when the run is gone, and the stream with it.
                    let _ = ends.recv().await;
                    if let Some(run) = r.upgrade() {
                        run.cast.take();
                    }
                    "Game Mode’s picture stopped".to_string()
                }
                Err(e) => e.unwrap_or_default(),
            };
            if !tell(Some(problem)) {
                return;
            }
            glib::timeout_future(Duration::from_secs(3)).await;
        }
    });
}

/// Stands for the screen on its tile while something else plays.
fn landscape() -> Picture {
    let (w, h) = SIZE;
    let mut p = Picture::black(w, h);
    for y in 0..h {
        for x in 0..w {
            let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
            let hill = 0.62 + 0.12 * (u * 5.0 + 0.6).sin();
            let front = 0.8 + 0.08 * (u * 4.0 + 3.4).sin();
            let sun = (u - 0.7).hypot((v - 0.38) * 0.7) < 0.09;
            let c = match () {
                _ if v > front => [24.0, 92.0, 98.0],
                _ if v > hill => [46.0, 150.0, 130.0],
                _ if sun => [255.0, 236.0, 170.0],
                _ => [90.0 + 165.0 * v * 1.4, 110.0 + 50.0 * v, 235.0 - 90.0 * v],
            };
            p.rgb[(y * w + x) * 3..][..3].copy_from_slice(&c.map(|c: f32| c.min(255.0) as u8));
        }
    }
    p
}

/// Connectors and names of the monitors.
fn monitors() -> Vec<(String, String)> {
    let Some(all) = gdk::Display::default().map(|d| d.monitors()) else { return vec![] };
    all.iter::<gdk::Monitor>()
        .flatten()
        .filter_map(|m| {
            let connector = m.connector()?.to_string();
            let name = m.description().map_or(connector.clone(), |d| d.to_string());
            Some((connector, name))
        })
        .collect()
}

/// The monitor to follow: the first one until the user picks another.
fn chosen(setting: &str) -> String {
    let first = || monitors().first().map_or(String::new(), |m| m.0.clone());
    if setting.is_empty() {
        first()
    } else {
        setting.to_string()
    }
}

/// Shown above the sliders while the Screen effect plays.
pub fn controls(state: &Rc<State>) -> gtk::Box {
    let column = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let problem = gtk::Label::builder().xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).max_width_chars(24).build();
    let choose = gtk::Button::with_label("Choose Screen…");
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    let row = adw::ComboRow::builder().title("Monitor").build();
    list.append(&row);
    column.append(&list);
    column.append(&problem);
    column.append(&choose);

    let st = state.clone();
    choose.connect_clicked(move |_| st.screen.again(&st));
    let shown: Rc<RefCell<Vec<(String, String)>>> = Rc::default();
    let (st, all) = (state.clone(), shown.clone());
    row.connect_selected_notify(move |r| {
        let picked = all.borrow().get(r.selected() as usize).map(|m| m.0.clone());
        if let (Some(monitor), false) = (picked, st.is_quiet()) {
            st.change(Change::Light, |s| s.screen.monitor = monitor.clone());
        }
    });

    let st = state.clone();
    let weak = column.downgrade();
    let update = move || {
        let Some(column) = weak.upgrade() else { return };
        let s = st.settings();
        let playing = st.looks().0 == Choice::Screen && s.lights;
        let trouble = st.screen.problem.borrow().clone();
        let asks = st.screen.asks.get() && !gamemode::is_here();
        let now = monitors();
        if *shown.borrow() != now {
            let names: Vec<&str> = now.iter().map(|m| m.1.as_str()).collect();
            let model = gtk::StringList::new(&names);
            shown.replace(now.clone());
            row.set_model(Some(&model));
        }
        if let Some(i) = now.iter().position(|m| m.0 == chosen(&s.screen.monitor)) {
            row.set_selected(i as u32);
        }
        list.set_visible(!asks && now.len() > 1 && !gamemode::is_here());
        choose.set_visible(asks);
        problem.set_visible(trouble.is_some());
        problem.set_label(&trouble.unwrap_or_default());
        column.set_visible(playing && (asks || now.len() > 1 || problem.is_visible()));
    };
    state.quietly(&update);
    if let Some(d) = gdk::Display::default() {
        let (st, update) = (state.clone(), update.clone());
        d.monitors().connect_items_changed(move |_, _, _, _| st.quietly(&update));
    }
    state.on_change(move |c| {
        if c != Change::Layout {
            update()
        }
    });
    column
}
