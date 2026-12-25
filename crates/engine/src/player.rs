//! Streams an effect to every device, each on its own thread and at its own
//! pace, so a slow fan hub never holds back a fast graphics card.

use crate::effect::{scale, Point};
use crate::media::Source;
use illuminant_client::{Client, Device, Error, Rgb, COLOR_MODE_PER_LED};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// An idle device accepts a frame well within this.
const HELD: Duration = Duration::from_millis(4);
/// Limits for how long to wait before assuming the server missed a frame.
const PATIENCE: (Duration, Duration) = (Duration::from_millis(80), Duration::from_secs(1));
/// How far back the current rate looks.
const WINDOW: Duration = Duration::from_secs(5);

/// Unchanged colours are sent again this often, in case something else on the
/// computer changed the device.
const REFRESH: Duration = Duration::from_secs(3);
/// Effect time starts over after this many seconds. Past a day or so, single
/// precision would get too coarse for smooth motion.
const LAP: f64 = 4.0 * 3600.0;

/// Effect time, which runs faster or slower with the speed setting. Changing
/// the speed never makes an effect jump.
#[derive(Clone, Copy, Debug)]
pub struct Clock {
    base: f64,
    since: Instant,
    speed: f32,
}

impl Clock {
    pub fn new(speed: f32) -> Clock {
        Clock { base: 0.0, since: Instant::now(), speed }
    }
    fn at(&self, now: Instant) -> f64 {
        let ran = now.saturating_duration_since(self.since).as_secs_f64();
        (self.base + ran * self.speed as f64) % LAP
    }
    pub fn now(&self) -> f32 {
        self.at(Instant::now()) as f32
    }
    pub fn with_speed(&self, speed: f32) -> Clock {
        let now = Instant::now();
        Clock { base: self.at(now), since: now, speed }
    }
}

/// How one device takes part.
#[derive(Clone, Debug)]
pub struct Part {
    pub points: Arc<Vec<Point>>,
    /// 0 to 1, on top of the overall brightness.
    pub level: f32,
    pub flash: Option<Flash>,
    /// Lights with an effect of their own.
    pub own: Vec<Own>,
}

/// Some lights of a device that play something else.
#[derive(Clone, Debug)]
pub struct Own {
    pub leds: Vec<usize>,
    pub source: Source,
    pub clock: Clock,
    /// 0 to 1.
    pub level: f32,
}

/// Lights up part of a device in white, with red where its lights start.
#[derive(Clone, Debug)]
pub struct Flash {
    pub until: Instant,
    pub white: Vec<usize>,
    pub red: Vec<usize>,
}

impl Flash {
    fn frame(&self, len: usize) -> Vec<Rgb> {
        let mut frame = vec![Rgb::BLACK; len];
        for (lights, color) in [(&self.white, Rgb::WHITE), (&self.red, Rgb(255, 0, 0))] {
            for i in lights {
                if let Some(c) = frame.get_mut(*i) {
                    *c = color;
                }
            }
        }
        frame
    }
}

/// Everything the workers need to know. Replaced as a whole on each change.
#[derive(Clone, Debug)]
pub struct Show {
    pub source: Source,
    pub clock: Clock,
    pub brightness: f32,
    pub lights: bool,
    pub fps: f32,
    pub parts: HashMap<u32, Part>,
}

impl Show {
    pub fn new(source: impl Into<Source>) -> Show {
        let clock = Clock::new(1.0);
        Show { source: source.into(), clock, brightness: 1.0, lights: true, fps: 60.0, parts: HashMap::new() }
    }

    /// Current colours of a device, or `None` while it isn't part of the show.
    pub fn frame(&self, device: u32) -> Option<Vec<Rgb>> {
        let part = self.parts.get(&device)?;
        if let Some(flash) = part.flash.as_ref().filter(|f| Instant::now() < f.until) {
            return Some(flash.frame(part.points.len()));
        }
        let k = if self.lights { self.brightness * part.level } else { 0.0 };
        // Every device reads the same clock, so dropped frames never drift.
        let moment = self.source.at_time(self.clock.now());
        let mut frame: Vec<Rgb> = part.points.iter().map(|p| scale(moment.at(*p), k)).collect();
        for own in &part.own {
            let moment = own.source.at_time(own.clock.now());
            for i in &own.leds {
                if let (Some(p), Some(c)) = (part.points.get(*i), frame.get_mut(*i)) {
                    *c = scale(moment.at(*p), k * own.level);
                }
            }
        }
        Some(frame)
    }
}

/// The show, shared between whoever changes it and the workers.
#[derive(Clone)]
pub struct Stage(Arc<RwLock<Arc<Show>>>);

impl Stage {
    pub fn new(show: Show) -> Stage {
        Stage(Arc::new(RwLock::new(Arc::new(show))))
    }
    pub fn get(&self) -> Arc<Show> {
        self.0.read().unwrap().clone()
    }
    pub fn update(&self, change: impl FnOnce(&mut Show)) {
        let mut guard = self.0.write().unwrap();
        change(Arc::make_mut(&mut guard));
    }
}

#[derive(Default)]
pub struct Stats {
    pub frames: AtomicU64,
    /// Acknowledgements that took longer than half a second.
    pub late: AtomicU64,
    /// Frames that had to wait for the device to finish the one before.
    pub held: AtomicU64,
    /// When recent frames went out, and whether they were held.
    recent: Mutex<VecDeque<(Instant, bool)>>,
    pub error: Mutex<Option<String>>,
}

impl Stats {
    /// Notes that a frame went out.
    pub fn count(&self, held: bool) {
        self.frames.fetch_add(1, Relaxed);
        self.held.fetch_add(held as u64, Relaxed);
        let now = Instant::now();
        let mut recent = self.recent.lock().unwrap();
        recent.push_back((now, held));
        while recent.front().is_some_and(|f| now - f.0 > WINDOW) {
            recent.pop_front();
        }
    }

    /// Like `shown_fps` and `at_device_limit`, for the last few seconds.
    pub fn current(&self) -> (f32, bool) {
        let recent = self.recent.lock().unwrap();
        let now = Instant::now();
        let mut fresh = recent.iter().filter(|f| now - f.0 <= WINDOW).peekable();
        let Some(oldest) = fresh.peek().map(|f| f.0) else { return (0.0, false) };
        let (mut all, mut held) = (0u32, 0u32);
        fresh.for_each(|f| {
            all += 1;
            held += f.1 as u32;
        });
        let limited = held * 4 >= all;
        let seconds = (now - oldest).as_secs_f32().max(1.0);
        (if limited { held } else { all } as f32 / seconds, limited)
    }

    /// True when the hardware sets the pace instead of our frame limit.
    pub fn at_device_limit(&self) -> bool {
        self.held.load(Relaxed) * 4 >= self.frames.load(Relaxed).max(1)
    }

    /// Estimated frames per second that reach the LEDs. A busy device takes
    /// one held frame per write; frames accepted in between only replace each
    /// other, so counting everything sent would flatter slow hardware.
    pub fn shown_fps(&self, elapsed: Duration) -> f32 {
        let shown = if self.at_device_limit() { &self.held } else { &self.frames };
        shown.load(Relaxed) as f32 / elapsed.as_secs_f32().max(0.001)
    }
}

pub struct Player {
    stop: Arc<AtomicBool>,
    workers: Vec<JoinHandle<()>>,
    pub stats: Vec<(Device, Arc<Stats>)>,
}

/// Mice have a single LED and slow control transfers; nobody sees more than this.
pub fn fps_cap(d: &Device) -> f32 {
    if d.kind == 6 {
        15.0
    } else {
        60.0
    }
}

impl Player {
    pub fn start(client: &Client, devices: Vec<Device>, stage: &Stage) -> Player {
        let stop = Arc::new(AtomicBool::new(false));
        let mut stats = Vec::new();
        let workers = devices
            .into_iter()
            .map(|device| {
                let mine = Arc::new(Stats::default());
                stats.push((device.clone(), mine.clone()));
                let (client, stop, stage) = (client.clone(), stop.clone(), stage.clone());
                std::thread::spawn(move || {
                    if let Err(e) = stream(&client, &device, &stage, &stop, &mine) {
                        *mine.error.lock().unwrap() = Some(e.to_string());
                    }
                })
            })
            .collect();
        Player { stop, workers, stats }
    }

    /// True once every device has stopped, for example after a disconnect.
    pub fn finished(&self) -> bool {
        self.workers.iter().all(|w| w.is_finished())
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Relaxed);
        for w in self.workers.drain(..) {
            let _ = w.join();
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
    }
}

fn stream(client: &Client, device: &Device, stage: &Stage, stop: &AtomicBool, stats: &Stats) -> Result<(), Error> {
    client.set_custom_mode(device.id)?;
    let mut sender = client.frames(device.id);
    let mut next = Instant::now();
    let mut last: Vec<Rgb> = Vec::new();
    let mut last_sent = Instant::now();
    let mut usual = Duration::from_millis(5);
    while !stop.load(Relaxed) {
        let show = stage.get();
        let interval = Duration::from_secs_f32(1.0 / show.fps.min(fps_cap(device)).max(1.0));
        let frame = match show.frame(device.id) {
            Some(f) if f.len() == device.colors.len() => f,
            _ => {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
        };
        if frame != last || last_sent.elapsed() > REFRESH {
            // OpenRGB 1.1 can miss a frame that arrives just as its queue goes
            // to sleep. A new frame wakes it up, so don't wait much longer
            // than usual, but never let more than a few pile up either.
            if sender.outstanding() >= 3 && !sender.settle(PATIENCE.1)? {
                stats.late.fetch_add(1, Relaxed);
            }
            let sent = Instant::now();
            let accepted = sender.send(&frame, (usual * 3 / 2).clamp(PATIENCE.0, PATIENCE.1))?;
            let waited = sent.elapsed();
            if accepted {
                usual = (usual * 7 + waited) / 8;
            } else {
                stats.late.fetch_add(1, Relaxed);
                // It may just be slow, so give it more time each round.
                usual = (usual.max(PATIENCE.0) * 5 / 4).min(PATIENCE.1);
            }
            stats.count(accepted && waited > HELD);
            if waited > HELD {
                // Gives the queue time to reach its sleep, avoiding the miss.
                std::thread::sleep(Duration::from_millis(1));
            }
            last = frame;
            last_sent = sent;
        }
        next = (next + interval).max(Instant::now());
        std::thread::sleep(next - Instant::now().min(next));
    }
    Ok(())
}

/// Turns devices off and returns once they have written it. Their player has
/// to be stopped.
pub fn darken(client: &Client, devices: &[Device]) {
    std::thread::scope(|all| {
        for d in devices {
            all.spawn(move || {
                let mut sender = client.frames(d.id);
                let dark = vec![Rgb::BLACK; d.colors.len()];
                // A frame is only taken once the one before is written, so
                // when the third is, the first has reached the lights. It also
                // gets past a queue that missed one.
                for _ in 0..3 {
                    if let Err(e) = sender.send(&dark, Duration::from_millis(600)) {
                        eprintln!("Couldn't turn off {}: {e}", d.name);
                        return;
                    }
                }
            });
        }
    });
}

/// Puts back the mode and colours a device had when it was read.
pub fn restore(client: &Client, before: &Device) -> Result<(), Error> {
    let Some(mode) = before.modes.get(before.active_mode) else { return Ok(()) };
    client.update_mode(before.id, before.active_mode, mode)?;
    if mode.color_mode == COLOR_MODE_PER_LED && !before.colors.is_empty() {
        client.frames(before.id).send(&before.colors, Duration::from_secs(1))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_speed_does_not_jump() {
        let clock = Clock { base: 100.0, since: Instant::now(), speed: 1.0 };
        let faster = clock.with_speed(10.0);
        assert!((faster.now() - clock.now()).abs() < 0.1);
    }

    #[test]
    fn clock_starts_over_before_it_gets_coarse() {
        let clock = Clock { base: LAP - 0.001, since: Instant::now() - Duration::from_secs(1), speed: 1.0 };
        assert!((0.9..1.5).contains(&clock.now()));
    }

    #[test]
    fn lights_off_and_flash() {
        use crate::effect::{Effect, Look};
        let mut show = Show::new(crate::effect::Look::new(Effect::Solid));
        assert_eq!(show.frame(1), None);
        let points = Arc::new(vec![Point { x: 0.5, y: 0.5 }; 2]);
        show.parts.insert(1, Part { points, level: 1.0, flash: None, own: vec![] });
        assert_ne!(show.frame(1).unwrap(), [Rgb::BLACK; 2]);
        show.lights = false;
        assert_eq!(show.frame(1).unwrap(), [Rgb::BLACK; 2]);
        // One light with an effect of its own, at half brightness.
        show.lights = true;
        let white = Look { palette: [Rgb::WHITE; 3], ..Look::new(Effect::Solid) };
        let own = Own { leds: vec![1, 7], source: white.into(), clock: Clock::new(1.0), level: 0.5 };
        show.parts.get_mut(&1).unwrap().own.push(own);
        let frame = show.frame(1).unwrap();
        assert_eq!(frame[1], Rgb(128, 128, 128));
        assert_ne!(frame[0], frame[1]);
        show.lights = false;
        assert_eq!(show.frame(1).unwrap(), [Rgb::BLACK; 2]);
        let until = Instant::now() + Duration::from_secs(5);
        show.parts.get_mut(&1).unwrap().flash = Some(Flash { until, white: vec![0, 1, 9], red: vec![0] });
        assert_eq!(show.frame(1).unwrap(), [Rgb(255, 0, 0), Rgb::WHITE]);
    }
}
