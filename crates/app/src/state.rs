//! The app's state: settings, the running session, and who wants to know
//! about changes. Every page goes through here.

use crate::games::Games;
use crate::home::Home;
use crate::host::{self, Access};
use crate::library::{self, Library};
use crate::listen::Listening;
use crate::screen::Screen;
use gtk::{gio, glib};
use illuminant_client::{Device, Rgb};
use illuminant_engine::effect::{Effect, Look, Point};
use illuminant_engine::game;
use illuminant_engine::kit::Place;
use illuminant_engine::layout::{self, Piece, Placement, Shape};
use illuminant_engine::media::Source;
use illuminant_engine::player::{self, Clock, Flash, Part, Show, Stage};
use illuminant_engine::profiles::{self, Now};
use illuminant_engine::programs::Program;
use illuminant_engine::session::{Session, Status};
use illuminant_engine::settings::{Choice, CustomKind, DeviceSettings, NetLight, Own, Scene, Settings, Tuning};
use illuminant_network as network;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Something that can be placed on the canvas: a device, or a piece of one.
#[derive(Clone)]
pub struct Unit {
    /// The device's key, or `<key>#<piece>`.
    pub id: String,
    pub title: String,
    pub shape: Shape,
    pub placement: Placement,
    /// The device's LEDs that belong to the shape's, in order.
    pub leds: Vec<usize>,
    pub starts: Vec<usize>,
}

/// A device as the app shows it.
#[derive(Clone)]
pub struct Item {
    pub device: Device,
    pub key: String,
    pub title: String,
    pub shape: Shape,
    pub placement: Placement,
    /// What it can be separated into.
    pub pieces: Rc<Vec<Piece>>,
    pub separate: bool,
    /// The whole device, or its pieces while they are separate.
    pub units: Vec<Unit>,
}

impl Item {
    /// The device in one, wherever its pieces are.
    pub fn whole(&self) -> Unit {
        Unit {
            id: self.key.clone(),
            title: self.title.clone(),
            shape: self.shape.clone(),
            placement: self.placement,
            leds: (0..self.device.colors.len()).collect(),
            starts: layout::starts(&self.device),
        }
    }

    fn split(&mut self, d: &DeviceSettings) {
        self.separate = d.separate && !self.pieces.is_empty();
        self.units = if self.separate {
            let unit = |p: &Piece| Unit {
                id: format!("{}#{}", self.key, p.key),
                title: p.name.clone(),
                shape: p.shape.clone(),
                placement: d.pieces.get(&p.key).copied().unwrap_or_else(|| p.at_home(&self.placement)),
                leds: p.leds.clone(),
                starts: p.starts.clone(),
            };
            self.pieces.iter().map(unit).collect()
        } else {
            vec![self.whole()]
        };
    }

    /// Where every LED is on the canvas.
    fn points(&self) -> Vec<Point> {
        let mut points = vec![Point { x: 0.5, y: 0.5 }; self.device.colors.len()];
        for u in &self.units {
            for (i, p) in u.leds.iter().zip(u.placement.points(&u.shape)) {
                if let Some(slot) = points.get_mut(*i) {
                    *slot = p;
                }
            }
        }
        points
    }

    /// Runs over the network instead of through OpenRGB.
    pub fn is_network(&self) -> bool {
        self.device.id >= network::FIRST_ID
    }

    pub fn has_fans(&self) -> bool {
        layout::is_sl_infinity(&self.device)
    }

    pub fn lit(&self) -> bool {
        !self.device.colors.is_empty() && self.device.streaming_mode().is_some()
    }

    pub fn needs_fans(&self) -> bool {
        layout::is_sl_infinity(&self.device) && self.device.colors.is_empty()
    }

    pub fn summary(&self) -> String {
        let kind = if self.is_network() { self.device.vendor.as_str() } else { self.device.kind_name() };
        if layout::is_sl_infinity(&self.device) {
            return match layout::fans(&self.device).iter().sum::<usize>() {
                0 => "Fan hub, no fans set up".into(),
                1 => "Fan hub, 1 fan".into(),
                n => format!("Fan hub, {n} fans"),
            };
        }
        match self.device.colors.len() {
            0 => format!("{kind}, no lights set up"),
            _ if self.device.streaming_mode().is_none() => format!("{kind}, no direct control"),
            1 => format!("{kind}, 1 light"),
            n => format!("{kind}, {n} lights"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Change {
    /// Devices came, went or changed, or the connection did.
    Devices,
    /// Effect, colours, brightness, scenes: anything about the light.
    Light,
    /// Something was moved on the canvas.
    Layout,
}

type Listener = Rc<dyn Fn(Change)>;
type Ticker = Rc<dyn Fn(u32)>;

pub struct State {
    pub stage: Stage,
    settings: RefCell<Rc<Settings>>,
    path: PathBuf,
    session: RefCell<Option<Session>>,
    network: RefCell<Option<network::Session>>,
    /// `None` until it is known.
    access: Cell<Option<Access>>,
    items: RefCell<Vec<Item>>,
    listeners: RefCell<Vec<Listener>>,
    tickers: RefCell<Vec<Ticker>>,
    /// Set while widgets are being updated from the state, so that their
    /// change handlers know it wasn't the user.
    quiet: Cell<bool>,
    dirty: Cell<bool>,
    save_waiting: Cell<bool>,
    test_line: Cell<bool>,
    narrow: Cell<bool>,
    server: RefCell<Option<gio::Subprocess>>,
    server_started: Cell<Option<Instant>>,
    server_restart: Cell<bool>,
    pub library: Library,
    pub screen: Screen,
    pub listener: Listening,
    pub games: Games,
    pub home: Home,
    /// The device that the Effects page changes, or all of them.
    target: RefCell<Option<String>>,
    /// Of devices with their own effect, so that changes don't make it jump.
    clocks: RefCell<HashMap<String, Clock>>,
    in_match: Cell<bool>,
    /// `None` without a tray icon, otherwise whether the desktop shows it.
    pub tray_shown: Cell<Option<bool>>,
    checking: Cell<bool>,
    /// How often in a row the active profile was found to be over.
    over: Cell<u32>,
    asleep: Cell<bool>,
}

impl State {
    pub fn new() -> Rc<State> {
        let path = glib::user_config_dir().join("illuminant").join("settings.json");
        let settings = Settings::load(&path);
        let state = Rc::new(State {
            stage: Stage::new(Show::new(Look::new(Effect::Rainbow))),
            settings: RefCell::new(Rc::new(settings)),
            path,
            session: RefCell::default(),
            network: RefCell::default(),
            access: Cell::new(None),
            items: RefCell::default(),
            listeners: RefCell::default(),
            tickers: RefCell::default(),
            quiet: Cell::new(false),
            dirty: Cell::new(true),
            save_waiting: Cell::new(false),
            test_line: Cell::new(false),
            narrow: Cell::new(false),
            server: RefCell::default(),
            server_started: Cell::new(None),
            server_restart: Cell::new(false),
            library: Library::new(),
            screen: Screen::new(),
            listener: Listening::default(),
            games: Games::default(),
            home: Home::default(),
            target: RefCell::default(),
            clocks: RefCell::default(),
            in_match: Cell::new(false),
            tray_shown: Cell::new(None),
            checking: Cell::new(false),
            over: Cell::new(0),
            asleep: Cell::new(false),
        });
        state.sync_light();
        crate::accent::follow(&state);
        state.games.follow(&state);
        state.home.follow(&state);

        let (tell, told) = async_channel::unbounded();
        let addr = std::env::var("ILLUMINANT_SERVER").unwrap_or(illuminant_client::DEFAULT_ADDR.into());
        let also = tell.clone();
        let session = Session::start(&addr, state.stage.clone(), move || {
            let _ = tell.try_send(());
        });
        *state.session.borrow_mut() = Some(session);
        let mut net = network::Session::new(state.stage.clone(), move || {
            let _ = also.try_send(());
        });
        net.set(&state.settings().network);
        *state.network.borrow_mut() = Some(net);
        state.check_access();
        let me = Rc::downgrade(&state);
        glib::spawn_future_local(async move {
            while told.recv().await.is_ok() {
                let Some(me) = me.upgrade() else { break };
                me.read_devices();
            }
        });
        // Also catches OpenRGB being closed later on.
        let me = Rc::downgrade(&state);
        glib::timeout_add_local(Duration::from_secs(2), move || {
            let Some(me) = me.upgrade() else { return glib::ControlFlow::Break };
            me.start_server_if_needed();
            me.check_match();
            glib::ControlFlow::Continue
        });
        let me = Rc::downgrade(&state);
        glib::timeout_add_local(Duration::from_secs(3), move || {
            let Some(me) = me.upgrade() else { return glib::ControlFlow::Break };
            me.check_profiles();
            glib::ControlFlow::Continue
        });
        // Shaders are drawn here, whether or not a window is open.
        let me = Rc::downgrade(&state);
        glib::timeout_add_local(Duration::from_millis(16), move || {
            let Some(me) = me.upgrade() else { return glib::ControlFlow::Break };
            let s = me.settings();
            let shader = |c: &Choice| matches!(c, Choice::Custom(id) if s.custom(id).is_some_and(|c| c.kind == CustomKind::Shader));
            if s.lights && shader(&s.effect) {
                me.library.draw("", me.stage.get().clock.now(), library::shader_colors(&s.tuning()), false);
            }
            for (unit, own) in s.own.iter().filter(|(_, o)| s.lights && shader(&o.effect)) {
                let time = me.clocks.borrow().get(unit).map_or(0.0, Clock::now);
                me.library.draw(unit, time, library::shader_colors(&own.tuning), false);
            }
            glib::ControlFlow::Continue
        });

        let me = Rc::downgrade(&state);
        let frame = Cell::new(0u32);
        glib::timeout_add_local(Duration::from_millis(33), move || {
            let Some(me) = me.upgrade() else { return glib::ControlFlow::Break };
            // With animations turned off, previews only change when settings do.
            let animate = gtk::Settings::default().is_none_or(|s| s.is_gtk_enable_animations());
            if me.dirty.replace(false) || animate {
                frame.set(frame.get().wrapping_add(1));
                let tickers = me.tickers.borrow().clone();
                tickers.iter().for_each(|t| t(frame.get()));
            }
            glib::ControlFlow::Continue
        });
        state
    }

    /// A snapshot: safe to hold while widgets react to changes.
    pub fn settings(&self) -> Rc<Settings> {
        self.settings.borrow().clone()
    }

    pub fn items(&self) -> Vec<Item> {
        self.items.borrow().clone()
    }

    pub fn item(&self, key: &str) -> Option<Item> {
        self.items.borrow().iter().find(|i| i.key == key).cloned()
    }

    pub fn status(&self) -> Status {
        self.session.borrow().as_ref().map_or(Status::Offline, |s| s.status())
    }

    pub fn with_session(&self, f: impl FnOnce(&Session)) {
        if let Some(s) = &*self.session.borrow() {
            f(s);
        }
    }

    /// Updates per second, and whether the device sets the limit.
    pub fn rate(&self, device: u32) -> Option<(f32, bool)> {
        if device >= network::FIRST_ID {
            return Some((self.network.borrow().as_ref()?.rate(device)?, false));
        }
        self.session.borrow().as_ref()?.rate(device)
    }

    /// The network light behind a device.
    pub fn net_light(&self, device: u32) -> Option<NetLight> {
        self.settings().network.iter().find(|l| network::device_id(l) == device).cloned()
    }

    /// Why a network light isn't there, or `None` while it is connecting.
    pub fn net_problem(&self, id: &str) -> Option<String> {
        self.network.borrow().as_ref()?.light(id).problem
    }

    /// Changes the list of network lights and connects to the new ones.
    pub fn change_network(self: &Rc<Self>, f: impl FnOnce(&mut Vec<NetLight>)) {
        self.change(Change::Layout, |s| f(&mut s.network));
        if let Some(n) = &mut *self.network.borrow_mut() {
            n.set(&self.settings().network);
        }
        self.read_devices();
    }

    pub fn add_network_light(self: &Rc<Self>, light: NetLight) {
        let mut id = String::new();
        self.change(Change::Layout, |s| id = s.new_id());
        self.change_network(|all| {
            // Added again, it only gets its new address and keys.
            let same = |l: &&mut NetLight| !light.serial.is_empty() && l.protocol == light.protocol && l.serial == light.serial;
            match all.iter_mut().find(same) {
                Some(old) => *old = NetLight { id: old.id.clone(), leds: old.leds, ..light },
                None => all.push(NetLight { id, ..light }),
            }
        });
    }

    pub fn access(&self) -> Option<Access> {
        self.access.get()
    }

    /// Finds out in the background whether devices can be reached.
    pub fn check_access(self: &Rc<Self>) {
        let me = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let access = gio::spawn_blocking(host::access).await.unwrap_or(Access::Ready);
            if let Some(me) = me.upgrade() {
                me.access.set(Some(access));
                me.tell(Change::Devices);
            }
        });
    }

    /// Asks for the password and restarts OpenRGB, so that it looks again.
    pub async fn allow_access(self: &Rc<Self>) -> Result<(), Option<String>> {
        let done = gio::spawn_blocking(host::allow_access).await.unwrap_or(Err(Some("Something went wrong".into())));
        if done.is_ok() {
            // The system needs a moment to apply it.
            glib::timeout_future(Duration::from_millis(1500)).await;
            self.restart_server();
        }
        self.check_access();
        done
    }

    pub fn on_change(&self, f: impl Fn(Change) + 'static) {
        self.listeners.borrow_mut().push(Rc::new(f));
    }

    /// Called about 30 times a second with a running number.
    pub fn on_tick(&self, f: impl Fn(u32) + 'static) {
        self.tickers.borrow_mut().push(Rc::new(f));
    }

    /// True when a widget signal comes from us and not from the user.
    pub fn is_quiet(&self) -> bool {
        self.quiet.get()
    }

    pub fn is_narrow(&self) -> bool {
        self.narrow.get()
    }

    /// Pages leave out what doesn't fit while the window is narrow.
    pub fn set_narrow(&self, narrow: bool) {
        self.narrow.set(narrow);
        self.tell(Change::Light);
    }

    /// Updates widgets without it counting as the user's doing.
    pub fn quietly(&self, f: impl FnOnce()) {
        let before = self.quiet.replace(true);
        f();
        self.quiet.set(before);
    }

    /// Changes settings, passes the result on to the lights and the widgets,
    /// and saves soon after.
    pub fn change(self: &Rc<Self>, what: Change, f: impl FnOnce(&mut Settings)) {
        f(Rc::make_mut(&mut self.settings.borrow_mut()));
        if what == Change::Light {
            self.sync_light();
            self.games.follow(self);
        }
        self.sync_parts();
        self.save_soon();
        self.home.follow(self);
        self.tell(what);
    }

    /// The desktop has a new accent colour.
    pub fn recolor(self: &Rc<Self>) {
        self.sync_light();
        self.sync_parts();
        self.home.follow(self);
        self.tell(Change::Light);
    }

    /// Which device the Effects page changes. `None` stands for all of them.
    pub fn target(&self) -> Option<String> {
        let target = self.target.borrow().clone()?;
        self.unit(&target).map(|_| target)
    }

    pub fn set_target(&self, unit: Option<String>) {
        self.target.replace(unit);
        self.tell(Change::Light);
    }

    /// Effect, its settings and brightness of what the Effects page changes.
    pub fn looks(&self) -> (Choice, Tuning, f64) {
        self.settings().looks(self.target().as_deref())
    }

    pub fn choose(self: &Rc<Self>, effect: Choice) {
        let target = self.target();
        self.change(Change::Light, |s| s.choose(target.as_deref(), effect));
    }

    pub fn tune(self: &Rc<Self>, f: impl FnOnce(&mut Tuning)) {
        let target = self.target();
        self.change(Change::Light, |s| f(s.tune_for(target.as_deref())));
    }

    /// Whether a game has the lights right now.
    pub fn in_match(&self) -> bool {
        self.in_match.get()
    }

    pub fn check_match(self: &Rc<Self>) {
        let on = self.games.is_on();
        if self.in_match.replace(on) != on {
            if on {
                let me = Rc::downgrade(self);
                glib::timeout_add_local(Duration::from_millis(300), move || {
                    let Some(me) = me.upgrade() else { return glib::ControlFlow::Break };
                    me.check_match();
                    if me.in_match.get() {
                        glib::ControlFlow::Continue
                    } else {
                        glib::ControlFlow::Break
                    }
                });
            }
            self.sync_light();
            self.sync_parts();
            self.tell(Change::Light);
        }
    }

    /// The unit with this ID and its device.
    pub fn unit(&self, id: &str) -> Option<(Item, Unit)> {
        let items = self.items.borrow();
        items.iter().find_map(|i| Some((i.clone(), i.units.iter().find(|u| u.id == id)?.clone())))
    }

    /// Moves or changes one unit on the canvas.
    pub fn place(self: &Rc<Self>, id: &str, f: impl Fn(&mut Placement)) {
        self.place_all(&[id.to_string()], |_, p| f(p));
    }

    pub fn place_all(self: &Rc<Self>, ids: &[String], f: impl Fn(&str, &mut Placement)) {
        let mut changed = vec![];
        for item in self.items.borrow_mut().iter_mut() {
            for u in item.units.iter_mut().filter(|u| ids.contains(&u.id)) {
                f(&u.id, &mut u.placement);
                let piece = u.id.strip_prefix(&item.key).and_then(|p| p.strip_prefix('#')).map(str::to_string);
                if piece.is_none() {
                    item.placement = u.placement;
                }
                changed.push((item.key.clone(), piece, u.placement));
            }
        }
        if changed.is_empty() {
            return;
        }
        self.change(Change::Layout, |s| {
            for (key, piece, placement) in changed {
                let d = s.device_mut(&key);
                match piece {
                    Some(p) => {
                        d.pieces.insert(p, placement);
                    }
                    None => d.placement = Some(placement),
                }
            }
        });
    }

    /// Takes a device apart, or puts it back together.
    pub fn separate(self: &Rc<Self>, key: &str, on: bool) {
        self.change(Change::Layout, |s| s.device_mut(key).separate = on);
        self.split_items();
    }

    fn split_items(self: &Rc<Self>) {
        let s = self.settings();
        self.items.borrow_mut().iter_mut().for_each(|i| i.split(&s.device(&i.key)));
        self.sync_parts();
        self.tell(Change::Devices);
    }

    pub fn arrange_all(self: &Rc<Self>) {
        let places = {
            let items = self.items.borrow();
            let devices: Vec<_> = items.iter().map(|i| i.device.clone()).collect();
            let shapes: Vec<_> = items.iter().map(|i| i.shape.clone()).collect();
            layout::arrange(&devices, &shapes)
        };
        for (item, p) in self.items.borrow_mut().iter_mut().zip(places) {
            item.placement = p;
        }
        self.change(Change::Layout, |s| {
            s.devices.values_mut().for_each(|d| {
                d.placement = None;
                d.pieces.clear();
            })
        });
        self.split_items();
    }

    /// Sweeps a white line over the real lights, to check their positions.
    pub fn set_test_line(self: &Rc<Self>, on: bool) {
        if self.test_line.replace(on) != on {
            self.sync_light();
            self.sync_parts();
            self.dirty.set(true);
        }
    }

    pub fn flash(&self, key: &str) {
        if let Some(item) = self.item(key) {
            self.flash_lights(&item, (0..item.device.colors.len()).collect(), vec![], 1200);
        }
    }

    /// Longer, and with red where the lights start, for lining things up.
    pub fn flash_unit(&self, id: &str) {
        if let Some((item, unit)) = self.unit(id) {
            self.flash_lights(&item, unit.leds, unit.starts, 3000);
        }
    }

    fn flash_lights(&self, item: &Item, white: Vec<usize>, red: Vec<usize>, ms: u64) {
        let until = Instant::now() + Duration::from_millis(ms);
        self.stage.update(|show| {
            if let Some(p) = show.parts.get_mut(&item.device.id) {
                p.flash = Some(Flash { until, white, red });
            }
        });
        self.dirty.set(true);
    }

    /// The light of any effect, for small pictures of it.
    pub fn preview(&self, effect: &Choice, tuning: &Tuning) -> Source {
        match effect {
            Choice::Built(e) => tuning.source(*e),
            Choice::Screen => {
                let s = self.settings();
                self.screen.preview(s.plays(|c| *c == Choice::Screen))
            }
            Choice::Music(m) => {
                let playing = self.settings().plays(|c| matches!(c, Choice::Music(_)));
                tuning.music(*m, playing.then(|| self.listener.heard.clone()))
            }
            Choice::Custom(id) => {
                let s = self.settings();
                let live = if s.lights { self.library.live(id, library::shader_colors(tuning)) } else { None };
                live.unwrap_or_else(|| self.library.preview(s.custom(id), tuning))
            }
        }
    }

    /// Runs OpenRGB as a hidden server until the app quits.
    pub fn start_server(self: &Rc<Self>) -> Result<(), glib::Error> {
        self.server_started.set(Some(Instant::now()));
        let flags = gio::SubprocessFlags::STDOUT_SILENCE | gio::SubprocessFlags::STDERR_SILENCE;
        let launcher = gio::SubprocessLauncher::new(flags);
        launcher.setenv("ILLUMINANT_HUB", if self.settings().fast_hub { "fast" } else { "safe" }, true);
        let program = own_openrgb().unwrap_or("openrgb".into());
        let child = launcher.spawn(&[program.as_os_str(), "--server".as_ref()])?;
        *self.server.borrow_mut() = Some(child.clone());
        let me = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let _ = child.wait_future().await;
            if let Some(me) = me.upgrade() {
                me.server.borrow_mut().take_if(|c| *c == child);
                if me.server_restart.take() {
                    if let Err(e) = me.start_server() {
                        eprintln!("Couldn't start OpenRGB again: {e}");
                    }
                }
                me.tell(Change::Devices);
            }
        });
        Ok(())
    }

    /// Starts the server again with new settings, if it is ours.
    pub fn restart_server(&self) {
        if let Some(child) = &*self.server.borrow() {
            self.server_restart.set(true);
            child.send_signal(15);
        }
    }

    /// Whether the OpenRGB in use has our changes and listens to our settings.
    pub fn runs_own_openrgb(&self) -> bool {
        self.has_server() && own_openrgb().is_some()
    }

    /// True while our own OpenRGB should answer any moment.
    pub fn is_starting(&self) -> bool {
        let recent = self.server_started.get().is_some_and(|t| t.elapsed() < Duration::from_secs(20));
        recent && self.server.borrow().is_some()
    }

    /// True once our own OpenRGB runs but didn't answer in time.
    pub fn has_server(&self) -> bool {
        self.server.borrow().is_some()
    }

    /// Never competes with an OpenRGB that is already open, and doesn't keep
    /// trying when it crashes right away.
    fn start_server_if_needed(self: &Rc<Self>) {
        if self.status() != Status::Offline {
            return;
        }
        if self.has_server() {
            if !self.is_starting() && self.server_started.get().is_some_and(|t| t.elapsed() < Duration::from_secs(23)) {
                self.tell(Change::Devices); // to say that it didn't work
            }
            return;
        }
        let wanted = self.settings().start_openrgb && std::env::var_os("ILLUMINANT_SERVER").is_none();
        let recently = self.server_started.get().is_some_and(|t| t.elapsed() < Duration::from_secs(60));
        if wanted && !recently && openrgb_installed() && !openrgb_running() {
            if let Err(e) = self.start_server() {
                eprintln!("Couldn't start OpenRGB: {e}");
            }
            self.tell(Change::Devices);
        }
    }

    /// Turns the lights off before the computer sleeps, and lets network
    /// lights go back to what they did before. Done when that is, or after a
    /// few seconds: the system doesn't wait for long.
    pub async fn sleep(self: &Rc<Self>) {
        if self.asleep.replace(true) {
            return;
        }
        let dark = self.session.borrow().as_ref().map(|s| s.sleep());
        let (done, network) = async_channel::bounded::<()>(1);
        if let Some(mut n) = self.network.borrow_mut().take() {
            let me = self.clone();
            glib::spawn_future_local(async move {
                let stopped = gio::spawn_blocking(move || {
                    n.stop();
                    n
                });
                if let Ok(mut n) = stopped.await {
                    // Woken up already?
                    if !me.asleep.get() {
                        n.set(&me.settings().network);
                    }
                    *me.network.borrow_mut() = Some(n);
                }
                drop(done);
            });
        } else {
            drop(done);
        }
        if let Some(dark) = dark {
            let _ = gio::spawn_blocking(move || dark.recv_timeout(Duration::from_secs(3))).await;
        }
        let _ = glib::future_with_timeout(Duration::from_secs(1), network.recv()).await;
    }

    pub fn wake(&self) {
        if !self.asleep.replace(false) {
            return;
        }
        self.with_session(|s| s.wake());
        if let Some(n) = &mut *self.network.borrow_mut() {
            n.set(&self.settings().network);
        }
    }

    pub fn shut_down(&self) {
        self.save();
        self.home.stop();
        if let Some(mut session) = self.session.borrow_mut().take() {
            session.stop();
        }
        if let Some(mut n) = self.network.borrow_mut().take() {
            n.stop();
        }
        self.server_restart.set(false);
        if let Some(child) = self.server.borrow_mut().take() {
            child.send_signal(15);
        }
    }

    /// Finds out which profile applies now and switches to it.
    pub fn check_profiles(self: &Rc<Self>) {
        let s = self.settings();
        if (s.profiles.is_empty() && s.active_profile.is_none()) || self.checking.replace(true) {
            return;
        }
        if !s.profiles.iter().any(|p| p.on && !p.trigger.is_time()) {
            self.checking.set(false);
            return self.follow_profiles(&[]);
        }
        let me = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let running = gio::spawn_blocking(host::running).await.unwrap_or_default();
            if let Some(me) = me.upgrade() {
                me.checking.set(false);
                me.follow_profiles(&running);
            }
        });
    }

    fn follow_profiles(self: &Rc<Self>, running: &[Program]) {
        let Ok(time) = glib::DateTime::now_local() else { return };
        let now = Now { weekday: time.day_of_week() as usize - 1, minute: (time.hour() * 60 + time.minute()) as u16 };
        let s = self.settings();
        let next = profiles::pick(&s.profiles, |p| s.is_usable(p), now, running);
        let same = match (&s.active_profile, next) {
            (None, None) => true,
            (Some(a), Some(n)) => a.profile == n.id && a.lighting == n.lighting,
            _ => false,
        };
        if same {
            return self.over.set(0);
        }
        // A game's launcher may close a moment before the game opens.
        let old = s.active_profile.as_ref().and_then(|a| s.profiles.iter().find(|p| p.id == a.profile));
        if old.is_some_and(|p| p.on && s.is_usable(p) && !p.trigger.is_time()) && self.over.get() < 1 {
            return self.over.set(self.over.get() + 1);
        }
        self.over.set(0);
        let id = next.map(|p| p.id.clone());
        self.change(Change::Light, |s| s.switch_profile(id.as_deref()));
    }

    pub fn tell(&self, what: Change) {
        self.dirty.set(true);
        let listeners = self.listeners.borrow().clone();
        self.quietly(|| listeners.iter().for_each(|l| l(what)));
    }

    fn read_devices(self: &Rc<Self>) {
        let mut devices = vec![];
        self.with_session(|s| devices = s.devices());
        if let Some(n) = &*self.network.borrow() {
            devices.extend(n.devices());
        }
        let shapes: Vec<_> = devices.iter().map(layout::shape).collect();
        let places = layout::arrange(&devices, &shapes);
        let keys = layout::keys(&devices);
        let titles = layout::titles(&devices);
        let items = devices
            .into_iter()
            .zip(shapes)
            .zip(places)
            .zip(keys.into_iter().zip(titles))
            .map(|(((device, shape), place), (key, title))| Item {
                placement: self.settings().device(&key).placement.unwrap_or(place),
                pieces: Rc::new(layout::pieces(&device, &shape)),
                separate: false,
                units: vec![],
                device,
                key,
                title,
                shape,
            })
            .collect();
        *self.items.borrow_mut() = items;
        self.start_server_if_needed();
        self.split_items();
    }

    fn sync_light(self: &Rc<Self>) {
        let s = self.settings();
        let testing = self.test_line.get();
        self.screen.follow(self, s.plays(|c| *c == Choice::Screen));
        self.listener.follow(self, s.plays(|c| matches!(c, Choice::Music(_))));
        self.library.keep(|slot| if slot.is_empty() { matches!(s.effect, Choice::Custom(_)) } else { s.own.contains_key(slot) });
        let source = match self.in_match.get() {
            _ if testing => Look { palette: [Rgb::WHITE; 3], ..Look::new(Effect::Scan) }.into(),
            true => {
                let items = self.items.borrow();
                let span = game::span(items.iter().filter(|i| i.lit()).flat_map(|i| i.points()));
                Source::Game(self.games.arena.clone(), span, Place::Room)
            }
            false => self.source("", &s.effect, &s.tuning()),
        };
        let testing_or_game = testing || self.in_match.get();
        self.stage.update(|show| {
            show.source = source;
            show.clock = show.clock.with_speed(if testing_or_game { 1.0 } else { s.tuning().rate() });
            show.brightness = if testing { 1.0 } else { (s.brightness / 100.0) as f32 };
            show.lights = s.lights || testing;
        });
    }

    /// The light of an effect, for the lamps. `slot` is the device it is for.
    fn source(&self, slot: &str, effect: &Choice, tuning: &Tuning) -> Source {
        match effect {
            Choice::Built(e) => tuning.source(*e),
            Choice::Screen => self.screen.source(),
            Choice::Music(m) => tuning.music(*m, Some(self.listener.heard.clone())),
            Choice::Custom(id) => self.library.play(slot, self.settings().custom(id), library::shader_colors(tuning)),
        }
    }

    /// The parts of a device that play something of their own.
    fn own_parts(&self, item: &Item, own: &BTreeMap<String, Own>, make: impl Fn(&str, &Own) -> (Source, Clock)) -> Vec<player::Own> {
        let one = |u: &Unit| {
            let key = if own.contains_key(&u.id) { &u.id } else { &item.key };
            let o = own.get(key)?;
            let (source, clock) = make(key, o);
            Some(player::Own { leds: u.leds.clone(), source, clock, level: (o.brightness / 100.0) as f32 })
        };
        item.units.iter().filter_map(one).collect()
    }

    /// What a scene would look like.
    pub fn show_of(&self, scene: &Scene) -> Show {
        let now = self.stage.get();
        let mut show = crate::desk::relit(&now, self.preview(&scene.effect, &scene.tuning), (scene.brightness / 100.0) as f32, scene.lights);
        for item in self.items.borrow().iter() {
            if let Some(p) = show.parts.get_mut(&item.device.id) {
                p.own = self.own_parts(item, &scene.own, |_, o| (self.preview(&o.effect, &o.tuning), now.clock));
            }
        }
        show
    }

    fn sync_parts(&self) {
        let s = self.settings();
        // A match and the test line are for all lights.
        let everywhere = self.in_match.get() || self.test_line.get();
        self.clocks.borrow_mut().retain(|k, _| s.own.contains_key(k));
        let items = self.items.borrow();
        self.stage.update(|show| {
            let old = std::mem::take(&mut show.parts);
            show.parts = items
                .iter()
                .map(|i| {
                    let d = s.device(&i.key);
                    let part = Part {
                        points: Arc::new(i.points()),
                        level: if d.on { (d.level / 100.0) as f32 } else { 0.0 },
                        flash: old.get(&i.device.id).and_then(|p| p.flash.clone()),
                        own: if everywhere {
                            // Games made for lights have a picture for each kind of device.
                            let place = Place::of(i.device.kind);
                            let whole = |n: usize| player::Own {
                                leds: (0..n).collect(),
                                source: Source::Game(self.games.arena.clone(), game::span(i.points()), place),
                                clock: Clock::new(1.0),
                                level: 1.0,
                            };
                            let special = self.in_match.get() && !self.test_line.get() && place != Place::Room;
                            special.then(|| whole(i.points().len())).into_iter().collect()
                        } else {
                            self.own_parts(i, &s.own, |key, o| (self.source(key, &o.effect, &o.tuning), self.clock(key, &o.tuning)))
                        },
                    };
                    (i.device.id, part)
                })
                .collect();
        });
    }

    fn clock(&self, unit: &str, tuning: &Tuning) -> Clock {
        let mut clocks = self.clocks.borrow_mut();
        let clock = clocks.entry(unit.to_string()).or_insert_with(|| Clock::new(tuning.rate()));
        *clock = clock.with_speed(tuning.rate());
        *clock
    }

    fn save_soon(self: &Rc<Self>) {
        if self.save_waiting.replace(true) {
            return;
        }
        let me = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(800), move || {
            if let Some(me) = me.upgrade() {
                me.save();
            }
        });
    }

    fn save(&self) {
        if self.save_waiting.replace(false) {
            if let Err(e) = self.settings().save(&self.path) {
                eprintln!("Couldn't save settings: {e}");
            }
        }
    }
}

pub fn openrgb_installed() -> bool {
    own_openrgb().is_some() || glib::find_program_in_path("openrgb").is_some()
}

/// The copy that belongs to the app, made by `openrgb/build.sh` or a package.
pub fn own_openrgb() -> Option<PathBuf> {
    let beside = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.parent()?.join("lib")));
    let home = glib::home_dir().join(".local/lib");
    let known = [beside, Some(home), Some("/usr/lib".into())].into_iter().flatten().map(|d| d.join("illuminant/openrgb"));
    std::env::var_os("ILLUMINANT_OPENRGB").map(PathBuf::from).into_iter().chain(known).find(|p| p.is_file())
}

/// Whether any OpenRGB is open, with or without its server.
pub fn openrgb_running() -> bool {
    host::running().iter().any(|p| p.names.iter().any(|n| n.starts_with("openrgb")))
}
