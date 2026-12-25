//! Keeps the lights going in the background: connects to OpenRGB, follows
//! device changes, reconnects, and puts everything back at the end.

use crate::player::{darken, restore, Player, Stage, Stats};
use illuminant_client::{Client, Device, Error};
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const RETRY: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Connecting,
    /// Nothing answers at the address.
    Offline,
    /// Something answers, but it can't be used. The text says why.
    Failed(String),
    Online,
}

enum Command {
    Resize(u32, Vec<(u32, u32)>),
    Rescan,
    Retry,
    /// Dropped or answered once the lights are off.
    Sleep(Sender<()>),
    Wake,
    Quit,
}

struct Shared {
    status: Mutex<Status>,
    devices: Mutex<Vec<Device>>,
    stats: Mutex<HashMap<u32, Arc<Stats>>>,
    notify: Box<dyn Fn() + Send + Sync>,
}

pub struct Session {
    shared: Arc<Shared>,
    commands: Sender<Command>,
    thread: Option<JoinHandle<()>>,
}

impl Session {
    /// `notify` is called from another thread whenever the status or the
    /// device list changed.
    pub fn start(addr: &str, stage: Stage, notify: impl Fn() + Send + Sync + 'static) -> Session {
        let shared = Arc::new(Shared { status: Mutex::new(Status::Connecting), devices: Mutex::default(), stats: Mutex::default(), notify: Box::new(notify) });
        let (commands, inbox) = channel();
        let (addr, for_thread) = (addr.to_string(), shared.clone());
        let thread = std::thread::spawn(move || work(&addr, &stage, &for_thread, &inbox));
        Session { shared, commands, thread: Some(thread) }
    }

    pub fn status(&self) -> Status {
        self.shared.status.lock().unwrap().clone()
    }

    pub fn devices(&self) -> Vec<Device> {
        self.shared.devices.lock().unwrap().clone()
    }

    /// Estimated updates per second that reach a device, and whether the
    /// device itself is what limits them.
    pub fn rate(&self, device: u32) -> Option<(f32, bool)> {
        let stats = self.shared.stats.lock().unwrap();
        Some(stats.get(&device)?.current())
    }

    /// Sets LED counts for zones of a device. OpenRGB remembers them.
    pub fn resize(&self, device: u32, zones: Vec<(u32, u32)>) {
        let _ = self.commands.send(Command::Resize(device, zones));
    }

    pub fn rescan(&self) {
        let _ = self.commands.send(Command::Rescan);
    }

    /// Tries to connect now instead of waiting.
    pub fn retry(&self) {
        let _ = self.commands.send(Command::Retry);
    }

    /// Turns the lights off until `wake`, for when the computer sleeps: some
    /// devices, like memory, stay powered and would keep the last colours.
    /// The receiver hears back, or is closed, when that's done.
    pub fn sleep(&self) -> Receiver<()> {
        let (done, wait) = channel();
        let _ = self.commands.send(Command::Sleep(done));
        wait
    }

    /// Goes on after `sleep`.
    pub fn wake(&self) {
        let _ = self.commands.send(Command::Wake);
    }

    /// Puts the previous lighting back and ends the connection.
    pub fn stop(&mut self) {
        let _ = self.commands.send(Command::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Shared {
    fn set(&self, status: Status, devices: Vec<Device>) {
        let same = |a: &[Device], b: &[Device]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.id == b.id && a.colors.len() == b.colors.len());
        let mut old = self.devices.lock().unwrap();
        let changed = !same(&old, &devices) || *self.status.lock().unwrap() != status;
        *old = devices;
        drop(old);
        *self.status.lock().unwrap() = status;
        if changed {
            (self.notify)();
        }
    }
}

fn work(addr: &str, stage: &Stage, shared: &Shared, inbox: &Receiver<Command>) {
    loop {
        match Client::connect(addr, "Illuminant") {
            Ok(client) => {
                if serve(&client, stage, shared, inbox) {
                    return;
                }
                shared.set(Status::Connecting, vec![]);
            }
            Err(Error::Io(_)) => shared.set(Status::Offline, vec![]),
            Err(e) => shared.set(Status::Failed(e.to_string()), vec![]),
        }
        shared.stats.lock().unwrap().clear();
        match inbox.recv_timeout(RETRY) {
            Ok(Command::Quit) | Err(RecvTimeoutError::Disconnected) => return,
            _ => {}
        }
    }
}

enum Morning {
    Awake,
    Lost,
    Quit,
}

/// Waits for `Session::wake`.
fn asleep(client: &Client, inbox: &Receiver<Command>) -> Morning {
    loop {
        match inbox.recv_timeout(RETRY) {
            Ok(Command::Wake) => return Morning::Awake,
            Ok(Command::Quit) | Err(RecvTimeoutError::Disconnected) => return Morning::Quit,
            _ if !client.is_connected() => return Morning::Lost,
            _ => {}
        }
    }
}

fn put_back(client: &Client, before: &HashMap<u32, Device>) {
    for d in before.values() {
        if let Err(e) = restore(client, d) {
            eprintln!("Couldn't restore {}: {e}", d.name);
        }
    }
}

/// Runs until the connection is lost, or returns true to quit.
fn serve(client: &Client, stage: &Stage, shared: &Shared, inbox: &Receiver<Command>) -> bool {
    let mut before: HashMap<u32, Device> = HashMap::new();
    loop {
        let generation = client.list_generation();
        let devices = match client.devices() {
            Ok(d) => d,
            Err(_) if !client.is_connected() => return false,
            Err(e) => {
                shared.set(Status::Failed(e.to_string()), vec![]);
                match inbox.recv_timeout(RETRY) {
                    Ok(Command::Quit) | Err(RecvTimeoutError::Disconnected) => return true,
                    _ => continue,
                }
            }
        };
        let playing: Vec<Device> = devices.iter().filter(|d| !d.colors.is_empty() && d.streaming_mode().is_some()).cloned().collect();
        for d in &playing {
            // A device that changed size can't take its old colours back.
            let known = before.entry(d.id).or_insert_with(|| d.clone());
            known.colors.resize(d.colors.len(), illuminant_client::Rgb::BLACK);
        }
        shared.set(Status::Online, devices);

        let mut player = Player::start(client, playing.clone(), stage);
        let started = Instant::now();
        *shared.stats.lock().unwrap() = player.stats.iter().map(|(d, s)| (d.id, s.clone())).collect();

        loop {
            match inbox.recv_timeout(Duration::from_millis(100)) {
                Ok(Command::Quit) | Err(RecvTimeoutError::Disconnected) => {
                    player.stop();
                    put_back(client, &before);
                    return true;
                }
                Ok(Command::Sleep(done)) => {
                    player.stop();
                    darken(client, &playing);
                    let _ = done.send(());
                    match asleep(client, inbox) {
                        // Starts over, as devices can forget their mode.
                        Morning::Awake => break,
                        Morning::Lost => return false,
                        Morning::Quit => {
                            put_back(client, &before);
                            return true;
                        }
                    }
                }
                Ok(Command::Resize(device, zones)) => {
                    player.stop();
                    for (zone, leds) in zones {
                        if let Err(e) = client.resize_zone(device, zone, leds) {
                            eprintln!("Couldn't resize zone {zone}: {e}");
                        }
                    }
                    break;
                }
                Ok(Command::Rescan) => {
                    let _ = client.rescan();
                }
                Ok(Command::Retry | Command::Wake) | Err(RecvTimeoutError::Timeout) => {}
            }
            if !client.is_connected() {
                return false;
            }
            if client.list_generation() != generation {
                player.stop();
                std::thread::sleep(Duration::from_millis(300)); // changes come in bursts
                break;
            }
            // Workers that gave up get another try.
            if started.elapsed() > RETRY && player.stats.iter().any(|(_, s)| s.error.lock().unwrap().is_some()) {
                player.stop();
                break;
            }
        }
    }
}
