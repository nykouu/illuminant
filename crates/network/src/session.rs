//! Keeps network lights supplied with colours, each on its own thread.

use crate::{open, NetLight, Output, Res};
use illuminant_client::Device;
use illuminant_engine::player::{Stage, Stats};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const RETRY: Duration = Duration::from_secs(10);
const CHECK: Duration = Duration::from_secs(20);

/// How a light is doing.
#[derive(Clone, Default)]
pub struct Light {
    /// Set while it is connected.
    pub device: Option<Device>,
    /// Why it isn't.
    pub problem: Option<String>,
    stats: Arc<Stats>,
}

struct Shared {
    lights: Mutex<HashMap<String, Light>>,
    notify: Box<dyn Fn() + Send + Sync>,
}

struct Worker {
    light: NetLight,
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

pub struct Session {
    stage: Stage,
    shared: Arc<Shared>,
    workers: Vec<Worker>,
}

impl Session {
    /// `notify` is called from other threads whenever a light comes or goes.
    pub fn new(stage: Stage, notify: impl Fn() + Send + Sync + 'static) -> Session {
        Session { stage, shared: Arc::new(Shared { lights: Mutex::default(), notify: Box::new(notify) }), workers: vec![] }
    }

    /// Starts and stops lights to match the list. Never waits.
    pub fn set(&mut self, lights: &[NetLight]) {
        let mut old = std::mem::take(&mut self.workers);
        for light in lights {
            if let Some(i) = old.iter().position(|w| w.light == *light) {
                self.workers.push(old.swap_remove(i));
                continue;
            }
            // With new settings, the light has to be let go of first.
            let before = old.iter().position(|w| w.light.id == light.id).map(|i| old.swap_remove(i));
            if let Some(b) = &before {
                b.stop.store(true, Relaxed);
            }
            let stop = Arc::new(AtomicBool::new(false));
            self.shared.lights.lock().unwrap().insert(light.id.clone(), Light::default());
            let (l, s, stage, shared) = (light.clone(), stop.clone(), self.stage.clone(), self.shared.clone());
            let thread = std::thread::spawn(move || {
                if let Some(b) = before {
                    let _ = b.thread.join();
                }
                run(&l, &stage, &shared, &s);
            });
            self.workers.push(Worker { light: light.clone(), stop, thread });
        }
        for w in old {
            w.stop.store(true, Relaxed);
            self.shared.lights.lock().unwrap().remove(&w.light.id);
        }
    }

    pub fn light(&self, id: &str) -> Light {
        self.shared.lights.lock().unwrap().get(id).cloned().unwrap_or_default()
    }

    /// Connected lights, in the order of the list.
    pub fn devices(&self) -> Vec<Device> {
        let lights = self.shared.lights.lock().unwrap();
        self.workers.iter().filter_map(|w| lights.get(&w.light.id)?.device.clone()).collect()
    }

    /// Colours sent per second, by device.
    pub fn rate(&self, device: u32) -> Option<f32> {
        let lights = self.shared.lights.lock().unwrap();
        let light = lights.values().find(|l| l.device.as_ref().is_some_and(|d| d.id == device))?;
        Some(light.stats.current().0)
    }

    /// Puts all lights back the way they were.
    pub fn stop(&mut self) {
        let workers = std::mem::take(&mut self.workers);
        workers.iter().for_each(|w| w.stop.store(true, Relaxed));
        for w in workers {
            let _ = w.thread.join();
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run(light: &NetLight, stage: &Stage, shared: &Shared, stop: &AtomicBool) {
    let stats = Arc::new(Stats::default());
    let publish = |device: Option<Device>, problem: Option<String>| {
        if stop.load(Relaxed) {
            return;
        }
        let mut lights = shared.lights.lock().unwrap();
        let Some(l) = lights.get_mut(&light.id) else { return };
        let same = l.device.is_some() == device.is_some() && l.problem == problem;
        *l = Light { device, problem, stats: stats.clone() };
        drop(lights);
        if !same {
            (shared.notify)();
        }
    };
    while !stop.load(Relaxed) {
        match open(light) {
            Ok((device, mut output)) => {
                publish(Some(device.clone()), None);
                let result = stream(&device, &mut *output, stage, &stats, stop);
                output.close();
                if let Err(e) = result {
                    publish(None, Some(e));
                }
            }
            Err(e) => publish(None, Some(e)),
        }
        let again = Instant::now() + RETRY;
        while !stop.load(Relaxed) && Instant::now() < again {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

fn stream(device: &Device, output: &mut dyn Output, stage: &Stage, stats: &Stats, stop: &AtomicBool) -> Res<()> {
    let (mut next, mut checked) = (Instant::now(), Instant::now());
    let mut last: Option<(Vec<illuminant_client::Rgb>, Instant)> = None;
    while !stop.load(Relaxed) {
        let show = stage.get();
        if let Some(frame) = show.frame(device.id).filter(|f| f.len() == device.colors.len()) {
            if last.as_ref().is_none_or(|(old, sent)| *old != frame || sent.elapsed() >= output.keepalive()) {
                output.send(&frame)?;
                stats.count(false);
                last = Some((frame, Instant::now()));
            }
        }
        if checked.elapsed() > CHECK {
            output.check()?;
            checked = Instant::now();
        }
        let interval = Duration::from_secs_f32(1.0 / output.fps().min(show.fps).max(1.0));
        next = (next + interval).max(Instant::now());
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
    }
    Ok(())
}
