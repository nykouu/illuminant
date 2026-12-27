//! Lights for games: what is switched on, and the window to do it in.

use crate::feeds::{self, Feed};
use crate::host;
use crate::state::{Change, State};
use adw::prelude::*;
use gtk::{gio, glib};
use illuminant_engine::game::{Arena, Game};
use illuminant_engine::installed::{self, Installed, Made};
use illuminant_engine::settings::{GameSettings, KitGame};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;

#[derive(Default)]
pub struct Games {
    pub arena: Arc<Arena>,
    /// What it runs with, so that it only starts again when that changes.
    run: RefCell<Option<(GameSettings, Arc<AtomicBool>)>>,
    /// What was found out about installed games. Takes a while, so only once.
    known: RefCell<Option<Vec<(Installed, Made)>>>,
}

impl Games {
    pub fn is_on(&self) -> bool {
        self.run.borrow().is_some() && self.arena.get().is_on()
    }

    /// Starts or stops listening to games. Called whenever settings change.
    pub fn follow(&self, state: &Rc<State>) {
        let s = state.settings();
        let any = !s.games.on.is_empty() || !s.games.kits.is_empty() || s.games.web;
        let wanted = any.then(|| s.games.clone());
        if self.run.borrow().as_ref().map(|r| &r.0) == wanted.as_ref() {
            return;
        }
        if let Some((_, stop)) = self.run.take() {
            stop.store(true, Relaxed);
        }
        let Some(games) = wanted else { return };
        let stop = Arc::new(AtomicBool::new(false));
        self.run.replace(Some((games.clone(), stop.clone())));
        let (tell, told) = async_channel::bounded::<()>(1);
        let feed = Feed { arena: self.arena.clone(), stop, tell };
        if games.on.iter().any(|g| matches!(g, Game::Cs2 | Game::Dota2)) && !games.token.is_empty() {
            feed.valve(games.token.clone());
        }
        games.on.iter().for_each(|g| feed.game(*g));
        if !games.kits.is_empty() {
            feed.kits();
            feed.sense();
        }
        if games.web {
            feed.chroma_web();
        }
        let state = Rc::downgrade(state);
        glib::spawn_future_local(async move {
            while told.recv().await.is_ok() {
                let Some(state) = state.upgrade() else { return };
                state.check_match();
            }
        });
    }
}

/// What it shows, and what is left to do in the game itself.
fn words(game: Game) -> String {
    match game {
        Game::Cs2 => "Health, hits, kills, flashbangs, fire and the bomb. Restart the game after changing this.".into(),
        Game::Dota2 => "Health, mana, hits and kills. Needs -gamestateintegration in its launch options on Steam.".into(),
        Game::Tf2 => "Your kills, critical hits and deaths. Needs -condebug in its launch options on Steam.".into(),
        Game::RocketLeague => "Goals, demolitions, the last seconds and who is ahead. Restart the game after changing this.".into(),
        Game::Minecraft => "Your health and what hurts you. Needs the mod “HP Output” from Modrinth.".into(),
        Game::Forza => format!("Revs and when to change gears. In its settings, turn on Data Out to 127.0.0.1, port {}.", feeds::FORZA),
        Game::F1 => "Revs, when to change gears, and flags. Turn on UDP Telemetry in its settings; port 20777.".into(),
        Game::Beamng => "Revs and indicators. In its settings under Other, turn on OutGauge to 127.0.0.1, port 4444.".into(),
        Game::Dirt => "Revs and when to change gears, in DiRT Rally 1 and 2 and DiRT 4. Restart the game after changing this.".into(),
        Game::Simulators => {
            "Revs, when to change gears, and flags, in Assetto Corsa and those after it, Le Mans Ultimate, Automobilista 2, Project CARS 2 and RaceRoom. \
                             After installing another one, switch this off and on again."
                .into()
        }
        Game::Trucks => "Brake lights, indicators and driving too fast. Say OK when the game asks about advanced SDK features.".into(),
        Game::Elite => "Shields, danger, heat, jumps and docking.".into(),
        Game::WarThunder => "Throttle and tight turns in planes, the crew in tanks.".into(),
        Game::Osu => "Health, combos and misses. Needs tosu running alongside.".into(),
    }
}

/// Files that make a game talk: where, and what is in them.
fn files(game: Game, token: &str) -> Vec<(PathBuf, Vec<u8>)> {
    let mut all: Vec<(PathBuf, Vec<u8>)> = vec![];
    for g in feeds::places(game) {
        match game {
            Game::Cs2 | Game::Dota2 => all.push((g.folder.join(game.folder()).join(Game::FILE), game.config(feeds::VALVE, token).into_bytes())),
            Game::RocketLeague => {
                let text = b"[TAGame.MatchStatsExporter_TA]\r\nPort=49123\r\nPacketSendRate=10\r\n".to_vec();
                let config = "TAGame/Config/TAStatsAPI.ini";
                all.push((g.folder.join(config), text.clone()));
                if let Some(p) = g.prefix {
                    let folder = p.join("drive_c/users/steamuser/Documents/My Games/Rocket League");
                    if folder.is_dir() {
                        all.push((folder.join(config), text));
                    }
                }
            }
            Game::Trucks => {
                for (bin, name, file) in [
                    ("bin/linux_x64", "illuminant.so", &include_bytes!("../../../kits/bin/truck.so")[..]),
                    ("bin/win_x64", "illuminant.dll", &include_bytes!("../../../kits/bin/truck64.dll")[..]),
                ] {
                    if g.folder.join(bin).is_dir() {
                        all.push((g.folder.join(bin).join("plugins").join(name), file.to_vec()));
                    }
                }
            }
            _ => (),
        }
    }
    all
}

fn set_files(game: Game, token: &str, on: bool) -> Result<(), String> {
    match game {
        Game::Dirt => return set_dirt(on),
        Game::Simulators => return set_simulators(on),
        _ => (),
    }
    for (path, content) in files(game, token) {
        // Another program may have set up the same thing already.
        let old = std::fs::read(&path).ok();
        let theirs = game == Game::RocketLeague && old.as_ref().is_some_and(|o| *o != content);
        if theirs && !on {
            continue;
        }
        if theirs && old.is_some_and(|o| speaks(&String::from_utf8_lossy(&o))) {
            continue;
        }
        host::set_file(&path, on.then_some(&content[..]))?;
    }
    Ok(())
}

/// The simulators get a helper into their Windows.
fn set_simulators(on: bool) -> Result<(), String> {
    let prefixes: Vec<PathBuf> = feeds::places(Game::Simulators).into_iter().filter_map(|g| g.prefix).collect();
    if on && prefixes.is_empty() {
        return Err("start one of the games with Proton once first".into());
    }
    prefixes.iter().try_for_each(|p| host::set_race(p, on))
}

/// The DiRT games have it in a settings file that is there after the first
/// start.
fn set_dirt(on: bool) -> Result<(), String> {
    let mut any = false;
    for documents in feeds::places(Game::Dirt).into_iter().filter_map(|g| g.prefix).map(|p| p.join("drive_c/users/steamuser/Documents/My Games")) {
        for game in std::fs::read_dir(documents).into_iter().flatten().flatten().map(|d| d.path()) {
            for name in ["hardware_settings_config.xml", "hardware_settings_config_vr.xml"] {
                let path = game.join("hardwaresettings").join(name);
                let Ok(old) = std::fs::read_to_string(&path) else { continue };
                let new = dirt_settings(&old, on)?;
                any = true;
                if new != old {
                    host::set_file(&path, Some(new.as_bytes()))?;
                }
            }
        }
    }
    if on && !any {
        return Err("start the game once first".into());
    }
    Ok(())
}

/// Changes where the game reports to. Fails if that is somebody else already.
fn dirt_settings(text: &str, on: bool) -> Result<String, String> {
    let start = text.find("<udp ").ok_or("its settings file looks different")?;
    let end = start + text[start..].find("/>").ok_or("its settings file looks different")? + 2;
    let old = &text[start..end];
    let ours = old.contains(&format!("port=\"{}\"", feeds::DIRT));
    let busy = old.contains("enabled=\"true\"") && !ours;
    let new = match on {
        true if busy => return Err("another program gets its telemetry already".into()),
        true => format!("<udp enabled=\"true\" extradata=\"3\" ip=\"127.0.0.1\" port=\"{}\" delay=\"1\" />", feeds::DIRT),
        // As the game makes it
        false if ours => "<udp enabled=\"false\" extradata=\"0\" ip=\"127.0.0.1\" port=\"20777\" delay=\"1\" />".into(),
        false => old.into(),
    };
    Ok(format!("{}{new}{}", &text[..start], &text[end..]))
}

/// Whether Rocket League's settings make it report already, where we listen.
fn speaks(text: &str) -> bool {
    let value = |key: &str| text.lines().find_map(|l| l.split_once('=').filter(|(k, _)| k.trim().eq_ignore_ascii_case(key))).map(|(_, v)| v.trim());
    value("PacketSendRate").and_then(|v| v.parse::<f32>().ok()).is_some_and(|v| v > 0.0) && value("Port").is_none_or(|p| p == "49123")
}

/// The row on the Scenes page.
pub fn section(state: &Rc<State>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::new();
    let row = adw::ActionRow::builder().title("Games").activatable(true).build();
    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    group.add(&row);
    let (st, r) = (state.clone(), row.clone());
    let update = move || {
        let s = st.settings();
        let n = s.games.on.len() + s.games.kits.len();
        r.set_subtitle(&match n {
            0 if !s.games.web => "Let the lights show what happens to you in a game".to_string(),
            0 => "Lighting made for Razer Chroma".to_string(),
            1 => "On for 1 game".to_string(),
            n => format!("On for {n} games"),
        });
    };
    update();
    state.on_change(move |c| {
        if c == Change::Light {
            update();
        }
    });
    let st = state.clone();
    row.connect_activated(move |r| open(&st, r));
    group
}

fn open(state: &Rc<State>, parent: &impl IsA<gtk::Widget>) {
    let page = adw::PreferencesPage::new();
    let here = adw::PreferencesGroup::builder().title("Games").description("The lights show what happens to you, then go back to what they did before").build();
    let more = adw::PreferencesGroup::new();
    let others = adw::ExpanderRow::builder().title("Not Found on Steam or Heroic").build();
    more.add(&others);
    page.add(&here);
    page.add(&more);
    page.add(&kits(state));

    let (st, waiting) = (state.clone(), adw::ActionRow::builder().title("Looking for games…").build());
    here.add(&waiting);
    glib::spawn_future_local(async move {
        let installed = gio::spawn_blocking(|| installed::games(&glib::home_dir())).await.unwrap_or_default();
        here.remove(&waiting);
        // Those that are there come first. Others may be from somewhere else.
        let found = |g: &Game| installed.iter().any(|i| g.is_called(&i.name));
        for game in Game::ALL {
            let row = switch(&st, game, found(&game));
            if found(&game) || st.settings().games.on.contains(&game) {
                here.add(&row);
            } else {
                others.add_row(&row);
            }
        }
        here.set_visible(Game::ALL.iter().any(|g| found(g) || st.settings().games.on.contains(g)));
        more.set_visible(!Game::ALL.iter().all(found));
        more.set_title(if here.is_visible() { "" } else { "Games" });
    });

    let view = adw::ToolbarView::builder().content(&page).build();
    view.add_top_bar(&adw::HeaderBar::new());
    adw::Dialog::builder().title("Games").content_width(560).content_height(680).child(&view).build().present(Some(parent));
}

/// Does something slow when switched, and goes back if that fails.
pub fn slow_switch<F>(row: &adw::SwitchRow, act: impl Fn(bool) -> F + 'static)
where
    F: std::future::Future<Output = Result<(), String>> + 'static,
{
    let going_back = Rc::new(Cell::new(false));
    let words = row.subtitle().unwrap_or_default();
    row.connect_active_notify(move |r| {
        if going_back.replace(false) {
            return;
        }
        let (r, back, words, on) = (r.clone(), going_back.clone(), words.clone(), r.is_active());
        r.set_sensitive(false);
        let work = act(on);
        glib::spawn_future_local(async move {
            let done = work.await;
            r.set_sensitive(true);
            match done {
                Ok(()) => r.set_subtitle(&words),
                Err(e) => {
                    r.set_subtitle(&format!("Couldn’t change this: {e}"));
                    back.set(true);
                    r.set_active(!on);
                }
            }
        });
    });
}

async fn off_main<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    gio::spawn_blocking(f).await.unwrap_or(Err("something went wrong".into()))
}

fn switch(state: &Rc<State>, game: Game, found: bool) -> adw::SwitchRow {
    let on = state.settings().games.on.contains(&game);
    let row = adw::SwitchRow::builder().title(game.name()).subtitle(words(game)).active(on).build();
    // These need a file, or are read from one.
    let file = matches!(game, Game::Cs2 | Game::Dota2 | Game::Tf2 | Game::RocketLeague | Game::Dirt | Game::Simulators | Game::Trucks | Game::Elite);
    row.set_sensitive(found || on || !file);
    let st = state.clone();
    slow_switch(&row, move |on| {
        let st = st.clone();
        async move {
            let token = match st.settings().games.token.clone() {
                t if t.is_empty() => glib::uuid_string_random().to_string(),
                t => t,
            };
            let secret = token.clone();
            off_main(move || set_files(game, &secret, on)).await?;
            st.change(Change::Light, |s| {
                s.games.token = token;
                s.games.on.retain(|g| *g != game);
                if on {
                    s.games.on.push(game);
                }
            });
            Ok(())
        }
    });
    row
}

/// Games made for Razer Chroma or Logitech.
fn kits(state: &Rc<State>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title("Lighting Brands")
        .description(
            "Windows games with lighting for Razer, Logitech, SteelSeries or Alienware can use yours instead. Illuminant puts files into the game’s Proton folder. \
             Only do this for games you play alone: games with protection against cheating may take it for a cheat.",
        )
        .build();
    let web = adw::SwitchRow::builder()
        .title("Chroma Without Files")
        .subtitle("Some games reach Razer’s software like a web page. Illuminant answers in its place.")
        .active(state.settings().games.web)
        .build();
    let st = state.clone();
    web.connect_active_notify(move |r| st.change(Change::Light, |s| s.games.web = r.is_active()));
    group.add(&web);

    let look = gtk::Button::builder().label("Look for Games").valign(gtk::Align::Center).build();
    group.set_header_suffix(Some(&look));
    let rows: Rc<RefCell<Vec<gtk::Widget>>> = Rc::default();
    let (st, g, all) = (state.clone(), group.clone(), rows.clone());
    let show = Rc::new(move |games: Vec<(Installed, Made)>, looked: bool| {
        all.take().iter().for_each(|r| g.remove(r));
        let add = |r: gtk::Widget| {
            g.add(&r);
            all.borrow_mut().push(r);
        };
        let kept = st.settings().games.kits.clone();
        for (game, made) in games.iter().filter(|g| g.1.any()) {
            add(kit_row(&st, game, made));
        }
        // Switched on, but gone or not looked for again
        for k in kept.iter().filter(|k| !games.iter().any(|(g, m)| m.any() && g.prefix.as_ref() == Some(&k.prefix))) {
            let made = Made::default();
            add(kit_row(&st, &Installed { name: k.name.clone(), folder: PathBuf::new(), prefix: Some(k.prefix.clone()) }, &made));
        }
        if looked && !games.iter().any(|g| g.1.any()) {
            add(adw::ActionRow::builder().title("None of your games have this lighting").build().upcast());
        }
    });
    let known = state.games.known.borrow().clone();
    show(known.clone().unwrap_or_default(), known.is_some());
    let st = state.clone();
    look.connect_clicked(move |look| {
        let (st, show, look) = (st.clone(), show.clone(), look.clone());
        look.set_sensitive(false);
        look.set_label("Looking…");
        glib::spawn_future_local(async move {
            let games = gio::spawn_blocking(|| {
                let games = installed::games(&glib::home_dir());
                games.into_iter().map(|g| (installed::look_into(&g.folder), g)).map(|(m, g)| (g, m)).collect::<Vec<_>>()
            });
            let games = games.await.unwrap_or_default();
            st.games.known.replace(Some(games.clone()));
            show(games, true);
            look.set_label("Look Again");
            look.set_sensitive(true);
        });
    });
    group
}

fn kit_row(state: &Rc<State>, game: &Installed, made: &Made) -> gtk::Widget {
    let on = game.prefix.as_ref().is_some_and(|p| state.settings().games.kits.iter().any(|k| k.prefix == *p));
    let all = [(made.razer, "Razer Chroma"), (made.logitech, "Logitech"), (made.steelseries, "SteelSeries"), (made.alienware, "Alienware")];
    let brands = all.iter().filter(|b| b.0).map(|b| b.1).collect::<Vec<_>>().join(", ");
    let file = made.by_file();
    let (words, can) = match (made, &game.prefix) {
        (m, _) if m.guarded && file => (format!("{brands}. Has protection against cheating, so this stays off."), false),
        (_, None) if file => (format!("{brands}. Start it once with Proton first, then look again."), false),
        _ if game.folder.as_os_str().is_empty() => ("Restart the game after changing this.".to_string(), true),
        _ if file => (format!("{brands}. Restart the game after changing this."), true),
        (m, _) if m.razer_web => ("Razer Chroma. Works with Chroma Without Files.".to_string(), false),
        _ => ("Razer Chroma. Only accepts Razer’s own file, so it can’t be used.".to_string(), false),
    };
    let row = adw::SwitchRow::builder().title(glib::markup_escape_text(&game.name)).subtitle(words).active(on).sensitive(can || on).build();
    let (st, name) = (state.clone(), game.name.clone());
    let prefix = game.prefix.clone().unwrap_or_default();
    slow_switch(&row, move |on| {
        let (st, name, prefix) = (st.clone(), name.clone(), prefix.clone());
        async move {
            let p = prefix.clone();
            off_main(move || host::set_kits(&p, &format!("127.0.0.1:{}", feeds::SENSE), on)).await?;
            st.change(Change::Light, |s| {
                s.games.kits.retain(|k| k.prefix != prefix);
                if on {
                    s.games.kits.push(KitGame { name, prefix });
                }
            });
            Ok(())
        }
    });
    row.upcast()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_where_dirt_reports_to() {
        let old = "<motion_platform>\n  <dbox enabled=\"true\" />\n  <udp enabled=\"false\" extradata=\"0\" ip=\"127.0.0.1\" port=\"20777\" delay=\"1\" />\n</motion_platform>\n";
        let new = dirt_settings(old, true).unwrap();
        assert!(new.contains("<udp enabled=\"true\" extradata=\"3\" ip=\"127.0.0.1\" port=\"27658\"") && new.contains("<dbox enabled=\"true\" />"));
        assert_eq!((dirt_settings(&new, true).unwrap(), dirt_settings(&new, false).unwrap()), (new.clone(), old.to_string()));
        let theirs = old.replace("<udp enabled=\"false\"", "<udp enabled=\"true\"");
        assert!(dirt_settings(&theirs, true).is_err());
        assert_eq!(dirt_settings(&theirs, false).unwrap(), theirs);
        assert!(dirt_settings("", true).is_err());
    }

    #[test]
    fn respects_what_others_set_up() {
        assert!(speaks("[TAGame.MatchStatsExporter_TA]\r\nPacketSendRate=30\r\n"));
        assert!(!speaks("[TAGame.MatchStatsExporter_TA]\nPacketSendRate=0\nPort=49123\n"));
        assert!(!speaks("PacketSendRate=30\nPort=5000\n"));
    }
}
