//! Makes the lights a light in Home Assistant, by way of its MQTT broker.

use crate::state::{Change, State};
use adw::prelude::*;
use gtk::glib;
use illuminant_client::Rgb;
use illuminant_engine::effect::{Effect, Look};
use illuminant_engine::music::Music;
use illuminant_engine::settings::{Choice, HomeSettings, Settings};
use illuminant_network::mqtt::{Broker, Event, Message, Mqtt};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

/// Home Assistant says "online" here when it starts.
const BIRTH: &str = "homeassistant/status";

#[derive(Default)]
pub struct Home {
    link: RefCell<Option<(HomeSettings, Mqtt)>>,
    /// The description and the state that Home Assistant knows.
    sent: RefCell<(String, String)>,
    pub status: RefCell<String>,
}

struct Topics {
    config: String,
    state: String,
    set: String,
    here: String,
}

fn topics(id: &str) -> Topics {
    let of = |what: &str| format!("illuminant/{id}/{what}");
    Topics { config: format!("homeassistant/light/illuminant_{id}/config"), state: of("state"), set: of("set"), here: of("status") }
}

impl Home {
    /// Connects, disconnects and passes on what changed.
    pub fn follow(&self, state: &Rc<State>) {
        let s = state.settings();
        let running = self.link.borrow().as_ref().map(|l| l.0.clone());
        if running.as_ref() != Some(&s.home).filter(|h| h.on) {
            if let Some((old, mut link)) = self.link.take() {
                let t = topics(&old.id);
                if !s.home.on {
                    // An empty description takes the light out again.
                    link.send(Message::new(t.config, "", true));
                }
                link.send(Message::new(t.here, "offline", true));
                // Really gone before the next one, or the broker would send its
                // last words after it.
                link.stop();
            }
            self.status.replace(String::new());
            if s.home.on && !s.home.id.is_empty() {
                self.connect(state, &s.home);
            }
        }
        self.send(&s);
    }

    fn connect(&self, state: &Rc<State>, home: &HomeSettings) {
        let t = topics(&home.id);
        let broker = Broker {
            address: home.address.clone(),
            user: home.user.clone(),
            password: home.password.clone(),
            encrypted: home.encrypted,
            client: format!("illuminant-{}", home.id),
            topics: vec![t.set.clone(), BIRTH.into()],
        };
        let (tell, told) = async_channel::unbounded();
        let link = Mqtt::start(broker, Message::new(t.here, "offline", true), move |e| {
            let _ = tell.try_send(e);
        });
        self.status.replace("Connecting…".into());
        self.link.replace(Some((home.clone(), link)));
        let (state, set) = (Rc::downgrade(state), t.set);
        glib::spawn_future_local(async move {
            while let Ok(event) = told.recv().await {
                let Some(state) = state.upgrade() else { return };
                match event {
                    Event::Connected => {
                        state.home.status.replace("Connected".into());
                        state.home.introduce(&state.settings());
                    }
                    Event::Problem(e) => {
                        state.home.status.replace(e);
                    }
                    Event::Message(m) if m.topic == BIRTH && m.text == "online" => state.home.introduce(&state.settings()),
                    // One that was kept is from another time.
                    Event::Message(m) if m.topic == set && !m.keep => obey(&state, &serde_json::from_str(&m.text).unwrap_or_default()),
                    _ => {}
                }
            }
        });
    }

    fn introduce(&self, s: &Settings) {
        self.sent.take();
        self.send(s);
        if let Some((home, link)) = &*self.link.borrow() {
            link.send(Message::new(topics(&home.id).here, "online", true));
        }
    }

    fn send(&self, s: &Settings) {
        let link = self.link.borrow();
        let Some((home, link)) = &*link else { return };
        if *self.status.borrow() != "Connected" {
            return;
        }
        let t = topics(&home.id);
        let (config, now) = (describe(s, &t, &home.id).to_string(), tell(s).to_string());
        let mut sent = self.sent.borrow_mut();
        if sent.0 != config {
            link.send(Message::new(t.config, config.clone(), true));
            sent.0 = config;
        }
        if sent.1 != now {
            link.send(Message::new(t.state, now.clone(), true));
            sent.1 = now;
        }
    }

    pub fn stop(&self) {
        if let Some((home, mut link)) = self.link.take() {
            link.send(Message::new(topics(&home.id).here, "offline", true));
            link.stop();
        }
    }
}

/// Scenes first, then all effects. The first one of a name counts.
fn choices(s: &Settings) -> Vec<(String, Result<usize, Choice>)> {
    let mut all: Vec<(String, Result<usize, Choice>)> = s.scenes.iter().enumerate().map(|(i, x)| (x.name.clone(), Ok(i))).collect();
    let effects =
        s.custom.iter().map(|c| Choice::Custom(c.id.clone())).chain([Choice::Screen]).chain(Music::ALL.map(Choice::Music)).chain(Effect::ALL.map(Choice::from));
    for e in effects {
        let mut name = s.effect_name(&e);
        if all.iter().any(|a| a.0 == name) {
            name += " (Effect)";
        }
        all.push((name, Err(e)));
    }
    let mut seen = std::collections::HashSet::new();
    all.retain(|a| seen.insert(a.0.clone()));
    all
}

fn describe(s: &Settings, t: &Topics, id: &str) -> Value {
    json!({
        "schema": "json",
        "name": null,
        "unique_id": format!("illuminant_{id}"),
        "state_topic": t.state,
        "command_topic": t.set,
        "availability_topic": t.here,
        "brightness": true,
        "supported_color_modes": ["rgb"],
        "effect": true,
        "effect_list": choices(s).into_iter().map(|c| c.0).collect::<Vec<_>>(),
        "icon": "mdi:led-strip-variant",
        "device": {
            "identifiers": [format!("illuminant_{id}")],
            "name": "Illuminant",
            "model": format!("Lights of {}", glib::host_name()),
            "manufacturer": "Illuminant",
            "sw_version": env!("CARGO_PKG_VERSION"),
        },
        "origin": {"name": "Illuminant", "sw_version": env!("CARGO_PKG_VERSION"), "support_url": "https://github.com/nykouu/illuminant"},
    })
}

fn tell(s: &Settings) -> Value {
    let scene = s.scenes.iter().position(|x| x.lights && s.is_active(x));
    let playing = choices(s).into_iter().find(|c| match &c.1 {
        Ok(i) => Some(*i) == scene,
        Err(e) => scene.is_none() && *e == s.effect,
    });
    let own = match &s.effect {
        Choice::Built(e) => e.default_palette().map(|_| Look::new(*e).palette[0]),
        Choice::Music(m) => Some(m.default_palette()[0]),
        _ => None,
    };
    let c = own.map_or(Rgb::WHITE, |own| s.tuning().palette().map_or(own, |p| p[0]));
    json!({
        "state": if s.lights { "ON" } else { "OFF" },
        "brightness": (s.brightness * 2.55).round() as u8,
        "color_mode": "rgb",
        "color": {"r": c.0, "g": c.1, "b": c.2},
        "effect": playing.map(|p| p.0),
    })
}

fn obey(state: &Rc<State>, order: &Value) {
    state.change(Change::Light, |s| {
        if let Some(name) = order["effect"].as_str() {
            match choices(s).into_iter().find(|c| c.0 == name) {
                Some((_, Ok(i))) => {
                    let scene = s.scenes[i].clone();
                    s.apply(&scene);
                }
                Some((_, Err(e))) => s.choose(None, e),
                None => {}
            }
        }
        let part = |k: &str| order["color"][k].as_f64().map(|v| v.clamp(0.0, 255.0).round() as u8);
        if let (Some(r), Some(g), Some(b)) = (part("r"), part("g"), part("b")) {
            s.choose(None, Effect::Solid.into());
            s.tune().set_palette([Rgb(r, g, b); 3]);
        }
        if let Some(b) = order["brightness"].as_f64() {
            s.brightness = (b / 2.55).clamp(1.0, 100.0);
        }
        match order["state"].as_str() {
            Some("OFF") => s.lights = false,
            Some("ON") => s.lights = true,
            _ => {}
        }
    });
}

/// For the preferences.
pub fn section(state: &Rc<State>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title("Home Assistant").build();
    let home = state.settings().home.clone();
    let row = adw::ExpanderRow::builder().title("Show as a Light").show_enable_switch(true).enable_expansion(home.on).expanded(home.on).build();
    let address = adw::EntryRow::builder().title("Address of the MQTT Broker").text(&home.address).show_apply_button(true).build();
    let user = adw::EntryRow::builder().title("Username").text(&home.user).show_apply_button(true).build();
    let password = adw::PasswordEntryRow::builder().title("Password").text(&home.password).show_apply_button(true).build();
    let encrypted = adw::SwitchRow::builder().title("Encrypted").active(home.encrypted).build();
    row.add_row(&address);
    row.add_row(&user);
    row.add_row(&password);
    row.add_row(&encrypted);
    group.add(&row);

    let save = {
        let (st, row, a, u, p, e) = (state.clone(), row.downgrade(), address.downgrade(), user.downgrade(), password.downgrade(), encrypted.downgrade());
        move || {
            let (Some(row), Some(a), Some(u), Some(p), Some(e)) = (row.upgrade(), a.upgrade(), u.upgrade(), p.upgrade(), e.upgrade()) else { return };
            let id = match st.settings().home.id.clone() {
                i if i.is_empty() => glib::uuid_string_random()[..8].to_string(),
                i => i,
            };
            let new = HomeSettings {
                on: row.enables_expansion(),
                address: a.text().trim().into(),
                user: u.text().trim().into(),
                password: p.text().into(),
                encrypted: e.is_active(),
                id,
            };
            st.change(Change::Layout, |s| s.home = new.clone());
        }
    };
    let s = save.clone();
    row.connect_enable_expansion_notify(move |r| {
        r.set_expanded(r.enables_expansion());
        s()
    });
    let s = save.clone();
    address.connect_apply(move |_| s());
    let s = save.clone();
    user.connect_apply(move |_| s());
    let s = save.clone();
    password.connect_apply(move |_| s());
    encrypted.connect_active_notify(move |_| save());

    // Runs while the preferences are open.
    let (st, r) = (state.clone(), row.downgrade());
    let show = move || {
        let Some(r) = r.upgrade() else { return glib::ControlFlow::Break };
        let status = st.home.status.borrow().clone();
        let text = if status.is_empty() { "Lets it switch the lights, scenes and effects. Needs its MQTT integration." } else { &status };
        r.set_subtitle(&glib::markup_escape_text(text));
        if r.root().is_some() {
            glib::ControlFlow::Continue
        } else {
            glib::ControlFlow::Break
        }
    };
    show();
    glib::timeout_add_local(Duration::from_millis(500), show);
    group
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_scenes_and_effects_apart() {
        let mut s = Settings { effect: Effect::Lava.into(), brightness: 40.0, ..Default::default() };
        s.add_scene("Aurora");
        let names: Vec<String> = choices(&s).into_iter().map(|c| c.0).collect();
        assert_eq!(names[0], "Aurora");
        assert!(names.contains(&"Aurora (Effect)".to_string()) && names.contains(&"Beat".to_string()));
        assert_eq!((tell(&s)["effect"].as_str(), tell(&s)["brightness"].as_u64()), (Some("Aurora"), Some(102)));
        s.effect = Effect::Aurora.into();
        assert_eq!(tell(&s)["effect"], "Aurora (Effect)");
        s.tune().set_palette([Rgb(1, 2, 3); 3]);
        assert_eq!(tell(&s)["color"], json!({"r": 1, "g": 2, "b": 3}));
    }
}
