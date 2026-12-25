//! Lights for games: receives their reports and switches games to send them.

use crate::host;
use crate::state::{Change, State};
use adw::prelude::*;
use gtk::{gio, glib};
use illuminant_engine::game::{Arena, Game};
use illuminant_engine::programs;
use serde_json::Value;
use std::cell::RefCell;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration;

/// Only this computer can reach it.
const PORT: u16 = 27653;

#[derive(Default)]
pub struct Games {
    pub arena: Arc<Arena>,
    /// What it runs with, so that it only starts again for another secret.
    run: RefCell<Option<(String, Arc<AtomicBool>)>>,
}

impl Games {
    pub fn is_on(&self) -> bool {
        self.run.borrow().is_some() && self.arena.get().is_on()
    }

    /// Starts or stops listening to games. Called whenever settings change.
    pub fn follow(&self, state: &Rc<State>) {
        let s = state.settings();
        let wanted = (!s.games.on.is_empty() && !s.games.token.is_empty()).then(|| s.games.token.clone());
        if self.run.borrow().as_ref().map(|r| &r.0) == wanted.as_ref() {
            return;
        }
        if let Some((_, stop)) = self.run.take() {
            stop.store(true, Relaxed);
        }
        let Some(token) = wanted else { return };
        let stop = Arc::new(AtomicBool::new(false));
        self.run.replace(Some((token.clone(), stop.clone())));
        let (tell, told) = async_channel::bounded::<()>(1);
        let arena = self.arena.clone();
        std::thread::spawn(move || {
            // The one before may still be letting go of the port.
            let server = loop {
                match TcpListener::bind(("127.0.0.1", PORT)) {
                    Ok(s) => break s,
                    Err(e) => eprintln!("Couldn't listen to games: {e}"),
                }
                std::thread::sleep(Duration::from_secs(3));
                if stop.load(Relaxed) {
                    return;
                }
            };
            let _ = server.set_nonblocking(true);
            while !stop.load(Relaxed) {
                match server.accept() {
                    Ok((stream, _)) => {
                        if receive(stream).is_some_and(|json| arena.report(&json, &token)) {
                            let _ = tell.try_send(());
                        }
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(15)),
                }
            }
        });
        let state = Rc::downgrade(state);
        glib::spawn_future_local(async move {
            while told.recv().await.is_ok() {
                let Some(state) = state.upgrade() else { return };
                state.check_match();
            }
        });
    }
}

/// One report, sent like a form on a web page.
fn receive(mut stream: TcpStream) -> Option<Value> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(Duration::from_millis(500))).ok()?;
    let mut data = vec![];
    let mut chunk = [0; 8192];
    let json = loop {
        let n = stream.read(&mut chunk).ok().filter(|n| *n > 0)?;
        data.extend(&chunk[..n]);
        if data.len() > 1 << 20 {
            return None;
        }
        let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
        let head = String::from_utf8_lossy(&data[..end]).to_lowercase();
        let size: usize = head.lines().find_map(|l| l.strip_prefix("content-length:")?.trim().parse().ok())?;
        if data.len() >= end + 4 + size {
            break serde_json::from_slice(&data[end + 4..end + 4 + size]).ok()?;
        }
    };
    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    Some(json)
}

fn file(game: Game) -> Option<PathBuf> {
    Some(programs::steam_folder(&glib::home_dir(), game.app())?.join(game.folder()).join(Game::FILE))
}

/// The list on the Scenes page.
pub fn section(state: &Rc<State>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title("Games")
        .description("The lights show what happens to you in a match, then go back to what they did before")
        .build();
    for game in Game::ALL {
        let row = adw::SwitchRow::builder().title(game.name()).build();
        group.add(&row);
        let (st, r) = (state.clone(), row.clone());
        glib::spawn_future_local(async move {
            let file = gio::spawn_blocking(move || file(game)).await.ok().flatten();
            let on = st.settings().games.on.contains(&game);
            r.set_active(on);
            r.set_sensitive(file.is_some() || on);
            r.set_subtitle(match (&file, game) {
                (None, _) => "Not found on Steam",
                (_, Game::Cs2) => "Health, hits, kills, flashbangs, fire and the bomb. Restart the game after changing this.",
                (_, Game::Dota2) => "Health, mana, hits and kills. Needs -gamestateintegration in its launch options on Steam.",
            });
            let going_back = Rc::new(std::cell::Cell::new(false));
            r.connect_active_notify(move |r| {
                if going_back.replace(false) {
                    return;
                }
                let on = r.is_active();
                let token = match st.settings().games.token.clone() {
                    t if t.is_empty() => glib::uuid_string_random().to_string(),
                    t => t,
                };
                let (st, r, file, back) = (st.clone(), r.clone(), file.clone(), going_back.clone());
                glib::spawn_future_local(async move {
                    let text = on.then(|| game.config(PORT, &token));
                    let done = match file {
                        Some(f) => gio::spawn_blocking(move || host::set_file(&f, text.as_deref())).await.unwrap_or(Err("something went wrong".into())),
                        None => Ok(()),
                    };
                    if let Err(e) = done {
                        r.set_subtitle(&format!("Couldn’t change the game’s settings: {e}"));
                        if on {
                            back.set(true);
                            r.set_active(false);
                            return;
                        }
                    }
                    st.change(Change::Light, |s| {
                        s.games.token = token.clone();
                        s.games.on.retain(|g| *g != game);
                        if on {
                            s.games.on.push(game);
                        }
                    });
                });
            });
        });
    }
    group
}
