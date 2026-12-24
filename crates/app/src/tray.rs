//! The optional tray icon (StatusNotifierItem).

use crate::state::{Change, State};
use crate::APP_ID;
use adw::prelude::*;
use gtk::cairo;
use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::{CheckmarkItem, StandardItem};
use ksni::MenuItem;
use std::cell::RefCell;
use std::rc::Rc;

enum Act {
    Open(Option<String>),
    Toggle(Option<String>),
    Lights(bool),
    Scene(String),
    Quit,
    /// Whether the desktop shows tray icons.
    Shown(bool),
}

/// What the icon and its menu show.
#[derive(Clone, PartialEq)]
struct Look {
    lights: bool,
    effect: String,
    /// ID, name, and whether it is active.
    scenes: Vec<(String, String, bool)>,
}

struct Icon {
    look: Look,
    /// Empty when the app isn't installed and only the picture works.
    name: String,
    picture: Vec<ksni::Icon>,
    tell: async_channel::Sender<Act>,
}

impl Icon {
    fn tell(&self, act: Act) {
        let _ = self.tell.try_send(act);
    }
}

/// Underscores mark shortcuts in menus.
fn plain(text: &str) -> String {
    text.replace('_', "__")
}

impl ksni::Tray for Icon {
    fn id(&self) -> String {
        APP_ID.into()
    }
    fn title(&self) -> String {
        "Illuminant".into()
    }
    fn category(&self) -> ksni::Category {
        ksni::Category::Hardware
    }
    fn icon_name(&self) -> String {
        self.name.clone()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.picture.clone()
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        let description = if self.look.lights { self.look.effect.clone() } else { "Lights are off".into() };
        ksni::ToolTip { title: "Illuminant".into(), description, ..Default::default() }
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        self.tell(Act::Toggle(ksni::current_xdg_activation_token()));
    }
    fn secondary_activate(&mut self, _x: i32, _y: i32) {
        self.tell(Act::Lights(!self.look.lights));
    }
    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut menu = vec![
            StandardItem {
                label: "_Open Illuminant".into(),
                activate: Box::new(|t: &mut Self| t.tell(Act::Open(ksni::current_xdg_activation_token()))),
                ..Default::default()
            }
            .into(),
            CheckmarkItem {
                label: "_Lights".into(),
                checked: self.look.lights,
                activate: Box::new(|t: &mut Self| t.tell(Act::Lights(!t.look.lights))),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
        ];
        for (id, name, active) in &self.look.scenes {
            let id = id.clone();
            menu.push(
                CheckmarkItem {
                    label: plain(name),
                    checked: *active,
                    activate: Box::new(move |t: &mut Self| t.tell(Act::Scene(id.clone()))),
                    ..Default::default()
                }
                .into(),
            );
        }
        if !self.look.scenes.is_empty() {
            menu.push(MenuItem::Separator);
        }
        menu.push(StandardItem { label: "_Quit".into(), activate: Box::new(|t: &mut Self| t.tell(Act::Quit)), ..Default::default() }.into());
        menu
    }
    fn watcher_offline(&self, _reason: ksni::OfflineReason) -> bool {
        self.tell(Act::Shown(false));
        true
    }
    fn watcher_online(&self) {
        self.tell(Act::Shown(true));
    }
}

/// The app icon's colour wheel, for running without being installed.
fn draw(size: i32) -> Option<ksni::Icon> {
    let mut image = cairo::ImageSurface::create(cairo::Format::ARgb32, size, size).ok()?;
    let cr = cairo::Context::new(&image).ok()?;
    let half = size as f64 / 2.0;
    let third = std::f64::consts::TAU / 3.0;
    cr.translate(half, half);
    for (i, (r, g, b)) in [(0.21, 0.52, 0.89), (1.0, 0.47, 0.0), (0.75, 0.38, 0.8)].into_iter().enumerate() {
        let start = -third * 0.75 + (i as f64 - 1.0) * third;
        cr.set_source_rgb(r, g, b);
        cr.move_to(0.0, 0.0);
        cr.arc(0.0, 0.0, half - 1.0, start, start + third);
        cr.fill().ok()?;
    }
    cr.set_operator(cairo::Operator::Clear);
    cr.arc(0.0, 0.0, half * 0.6, 0.0, third * 3.0);
    cr.fill().ok()?;
    cr.set_operator(cairo::Operator::Over);
    cr.set_source_rgb(0.98, 0.94, 0.42);
    cr.arc(0.0, 0.0, half * 0.4, 0.0, third * 3.0);
    cr.fill().ok()?;
    drop(cr);
    let stride = image.stride() as usize;
    let rows = image.data().ok()?;
    let data =
        rows.chunks(stride).flat_map(|r| r[..size as usize * 4].chunks(4)).flat_map(|p| u32::from_ne_bytes([p[0], p[1], p[2], p[3]]).to_be_bytes()).collect();
    Some(ksni::Icon { width: size, height: size, data })
}

fn look(state: &State) -> Look {
    let s = state.settings();
    let active = s.scenes.iter().position(|x| s.is_active(x));
    Look {
        lights: s.lights,
        effect: s.effect_name(&s.effect),
        scenes: s.scenes.iter().enumerate().map(|(i, x)| (x.id.clone(), x.name.clone(), active == Some(i))).collect(),
    }
}

/// Shows and hides the icon as the settings say.
pub fn follow(state: &Rc<State>, app: &adw::Application, window: &adw::ApplicationWindow) {
    let (tell, told) = async_channel::unbounded();
    let (st, app, win) = (state.clone(), app.clone(), window.clone());
    gtk::glib::spawn_future_local(async move {
        while let Ok(act) = told.recv().await {
            let open = |token: Option<String>| {
                if let Some(t) = token {
                    win.set_startup_id(&t); // lets Wayland give it the focus
                }
                win.present();
            };
            match act {
                Act::Toggle(_) if win.is_active() => win.close(),
                Act::Open(token) | Act::Toggle(token) => open(token),
                Act::Lights(on) => st.change(Change::Light, |s| s.lights = on),
                Act::Scene(id) => st.change(Change::Light, |s| {
                    if let Some(scene) = s.scene(&id).cloned() {
                        s.apply(&scene);
                    }
                }),
                Act::Quit => app.quit(),
                Act::Shown(yes) => st.tray_shown.set(Some(yes)),
            }
        }
    });

    let icon: RefCell<Option<(Look, Handle<Icon>)>> = RefCell::default();
    let st = state.clone();
    let update = move || {
        let new = look(&st);
        let mut icon = icon.borrow_mut();
        match (&mut *icon, st.settings().tray) {
            (None, true) => {
                let known = gtk::gdk::Display::default().is_some_and(|d| gtk::IconTheme::for_display(&d).has_icon(APP_ID));
                let tray = Icon {
                    look: new.clone(),
                    name: if known { APP_ID.into() } else { String::new() },
                    picture: [22, 32, 48].into_iter().filter_map(draw).collect(),
                    tell: tell.clone(),
                };
                st.tray_shown.set(Some(true));
                // At login the app may well be there before the tray is.
                match tray.assume_sni_available(true).disable_dbus_name(crate::host::in_flatpak()).spawn() {
                    Ok(handle) => *icon = Some((new, handle)),
                    Err(e) => {
                        eprintln!("No tray icon: {e}");
                        st.tray_shown.set(Some(false));
                    }
                }
            }
            (Some((_, handle)), false) => {
                handle.shutdown();
                *icon = None;
                st.tray_shown.set(None);
            }
            (Some((old, handle)), true) if *old != new => {
                handle.update(|t| t.look = new.clone());
                *old = new;
            }
            _ => {}
        }
    };
    update();
    state.on_change(move |_| update());
}
