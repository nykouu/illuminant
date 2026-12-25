//! Looks at the screen through the compositor's wlr-screencopy, which pleamar,
//! Hyprland, Sway and others have. It needs no questions and no video stream.

use illuminant_engine::media::Picture;
use rustix::event::{poll, PollFd, PollFlags, Timespec};
use std::fs::File;
use std::os::fd::AsFd;
use std::os::unix::fs::FileExt;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{
    wl_buffer::WlBuffer,
    wl_output::{self, Transform, WlOutput},
    wl_registry::{self, WlRegistry},
    wl_shm::{self, WlShm},
    wl_shm_pool::WlShmPool,
};
use wayland_client::{delegate_noop, Connection, Dispatch, EventQueue, QueueHandle, WEnum};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1::{self as frame, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
};

/// Size of what comes out. A light only shows one blurred spot of it.
pub const SIZE: (usize, usize) = (48, 36);
/// Each picture is read back from the graphics card, so not more than needed.
const INTERVAL: Duration = Duration::from_millis(50);

/// Why it ended.
pub enum End {
    Stopped,
    /// This desktop does it another way.
    Unsupported,
}

struct Output {
    global: u32,
    output: WlOutput,
    name: String,
    transform: Transform,
}

#[derive(Clone, Copy, PartialEq)]
struct Shape {
    format: wl_shm::Format,
    w: u32,
    h: u32,
    stride: u32,
}

#[derive(Default)]
struct State {
    outputs: Vec<Output>,
    offer: Option<Shape>,
    offered: bool,
    upside_down: bool,
    /// Whether the picture was taken.
    done: Option<bool>,
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(s: &mut State, registry: &WlRegistry, event: wl_registry::Event, _: &GlobalListContents, _: &Connection, q: &QueueHandle<State>) {
        match event {
            wl_registry::Event::Global { name, interface, version } if interface == "wl_output" => s.add_output(registry, name, version, q),
            wl_registry::Event::GlobalRemove { name } => s.outputs.retain(|o| o.global != name),
            _ => {}
        }
    }
}

impl State {
    fn add_output(&mut self, registry: &WlRegistry, global: u32, version: u32, q: &QueueHandle<State>) {
        let output = registry.bind(global, version.min(4), q, global);
        self.outputs.push(Output { global, output, name: String::new(), transform: Transform::Normal });
    }
}

impl Dispatch<WlOutput, u32> for State {
    fn event(s: &mut State, _: &WlOutput, event: wl_output::Event, global: &u32, _: &Connection, _: &QueueHandle<State>) {
        let Some(o) = s.outputs.iter_mut().find(|o| o.global == *global) else { return };
        match event {
            wl_output::Event::Name { name } => o.name = name,
            wl_output::Event::Geometry { transform: WEnum::Value(t), .. } => o.transform = t,
            _ => {}
        }
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, ()> for State {
    fn event(s: &mut State, frame: &ZwlrScreencopyFrameV1, event: frame::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {
        match event {
            frame::Event::Buffer { format: WEnum::Value(format), width: w, height: h, stride } => {
                s.offer = Some(Shape { format, w, h, stride });
                s.offered |= wayland_client::Proxy::version(frame) < 3;
            }
            frame::Event::BufferDone => s.offered = true,
            frame::Event::Flags { flags: WEnum::Value(f) } => s.upside_down = f.contains(frame::Flags::YInvert),
            frame::Event::Ready { .. } => s.done = Some(true),
            frame::Event::Failed => s.done = Some(false),
            _ => {}
        }
    }
}

delegate_noop!(State: ignore WlShm);
delegate_noop!(State: WlShmPool);
delegate_noop!(State: ignore WlBuffer);
delegate_noop!(State: ZwlrScreencopyManagerV1);

struct Buffer {
    shape: Shape,
    file: File,
    buffer: WlBuffer,
}

impl Buffer {
    fn new(shm: &WlShm, shape: Shape, q: &QueueHandle<State>) -> Option<Buffer> {
        let size = i32::try_from(shape.stride as u64 * shape.h as u64).ok()?;
        let file = File::from(rustix::fs::memfd_create("illuminant-screen", rustix::fs::MemfdFlags::CLOEXEC).ok()?);
        file.set_len(size as u64).ok()?;
        let pool = shm.create_pool(file.as_fd(), size, q, ());
        let buffer = pool.create_buffer(0, shape.w as i32, shape.h as i32, shape.stride as i32, shape.format, q, ());
        pool.destroy();
        Some(Buffer { shape, file, buffer })
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        self.buffer.destroy();
    }
}

type Decode = fn(&[u8]) -> [u8; 3];

/// Bytes per pixel, and how to read one.
fn decoder(format: wl_shm::Format) -> Option<(usize, Decode)> {
    use wl_shm::Format::*;
    fn word(p: &[u8]) -> u32 {
        u32::from_le_bytes([p[0], p[1], p[2], p[3]])
    }
    Some(match format {
        Argb8888 | Xrgb8888 => (4, |p| [p[2], p[1], p[0]]),
        Abgr8888 | Xbgr8888 => (4, |p| [p[0], p[1], p[2]]),
        Rgba8888 | Rgbx8888 => (4, |p| [p[3], p[2], p[1]]),
        Bgra8888 | Bgrx8888 => (4, |p| [p[1], p[2], p[3]]),
        Argb2101010 | Xrgb2101010 => (4, |p| [22, 12, 2].map(|n| (word(p) >> n) as u8)),
        Abgr2101010 | Xbgr2101010 => (4, |p| [2, 12, 22].map(|n| (word(p) >> n) as u8)),
        Rgb888 => (3, |p| [p[2], p[1], p[0]]),
        Bgr888 => (3, |p| [p[0], p[1], p[2]]),
        _ => return None,
    })
}

/// Averages a full picture down, reading only some of its lines.
fn shrink(
    shape: Shape,
    (tw, th): (usize, usize),
    decode: (usize, Decode),
    mut read: impl FnMut(u64, &mut [u8]) -> std::io::Result<()>,
) -> std::io::Result<Picture> {
    const LINES: usize = 6;
    let (w, h) = (shape.w as usize, shape.h as usize);
    let mut line = vec![0; w * decode.0];
    let mut out = Picture::black(tw, th);
    for y in 0..th {
        let mut sums = vec![[0u32; 4]; tw];
        for n in 0..LINES {
            let row = (y * LINES + n) * h / (th * LINES);
            read(row as u64 * shape.stride as u64, &mut line)?;
            for (x, sum) in sums.iter_mut().enumerate() {
                let (a, b) = (x * w / tw, ((x + 1) * w / tw).max(x * w / tw + 1).min(w));
                for i in (a..b).step_by(((b - a) / 12).max(1)) {
                    let c = decode.1(&line[i * decode.0..]);
                    (0..3).for_each(|k| sum[k] += c[k] as u32);
                    sum[3] += 1;
                }
            }
        }
        for (x, sum) in sums.iter().enumerate() {
            (0..3).for_each(|k| out.rgb[(y * tw + x) * 3 + k] = (sum[k] / sum[3].max(1)) as u8);
        }
    }
    Ok(out)
}

/// Whether width and height trade places on a turned monitor.
fn sideways(t: Transform) -> bool {
    matches!(t, Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270)
}

/// Pictures come the way the monitor itself has them. This turns them the way
/// the user sees them.
fn upright(p: Picture, t: Transform, upside_down: bool) -> Picture {
    let (w, h) = if sideways(t) { (p.h, p.w) } else { (p.w, p.h) };
    let mut out = Picture::black(w, h);
    for y in 0..h {
        for x in 0..w {
            let fx = if matches!(t, Transform::Flipped | Transform::Flipped90 | Transform::Flipped180 | Transform::Flipped270) { w - 1 - x } else { x };
            let (sx, mut sy) = match t {
                Transform::_90 | Transform::Flipped90 => (y, p.h - 1 - fx),
                Transform::_180 | Transform::Flipped180 => (p.w - 1 - fx, p.h - 1 - y),
                Transform::_270 | Transform::Flipped270 => (p.w - 1 - y, fx),
                _ => (fx, y),
            };
            if upside_down {
                sy = p.h - 1 - sy;
            }
            out.rgb[(y * w + x) * 3..][..3].copy_from_slice(&p.rgb[(sy * p.w + sx) * 3..][..3]);
        }
    }
    out
}

/// Handles events until something is true. False when it's time to stop or
/// the connection is gone.
fn wait(queue: &mut EventQueue<State>, state: &mut State, stop: &AtomicBool, until: impl Fn(&State) -> bool) -> bool {
    loop {
        if queue.dispatch_pending(state).is_err() || stop.load(Relaxed) {
            return false;
        }
        if until(state) {
            return true;
        }
        if queue.flush().is_err() {
            return false;
        }
        let Some(reading) = queue.prepare_read() else { continue };
        let fd = reading.connection_fd();
        let limit = Timespec { tv_sec: 0, tv_nsec: 100_000_000 };
        let ready = poll(&mut [PollFd::new(&fd, PollFlags::IN)], Some(&limit)).unwrap_or(0) > 0;
        if ready && reading.read().is_err() {
            return false;
        }
    }
}

/// Watches one monitor until `stop`. An unknown name means the first one.
pub fn watch(monitor: &str, stop: &AtomicBool, show: impl Fn(Picture)) -> End {
    let Ok(connection) = Connection::connect_to_env() else { return End::Unsupported };
    let Ok((globals, mut queue)) = registry_queue_init::<State>(&connection) else { return End::Unsupported };
    let q = queue.handle();
    let Ok(manager) = globals.bind::<ZwlrScreencopyManagerV1, _, _>(&q, 1..=3, ()) else { return End::Unsupported };
    let Ok(shm) = globals.bind::<WlShm, _, _>(&q, 1..=1, ()) else { return End::Unsupported };
    let mut state = State::default();
    globals
        .contents()
        .with_list(|all| all.iter().filter(|g| g.interface == "wl_output").for_each(|g| state.add_output(globals.registry(), g.name, g.version, &q)));
    if queue.roundtrip(&mut state).is_err() {
        return End::Unsupported;
    }

    let mut buffer: Option<Buffer> = None;
    // The first picture is wanted right away, later ones when something moved.
    let mut last = 0;
    let (mut worked, mut failures) = (false, 0);
    while !stop.load(Relaxed) {
        let started = Instant::now();
        let found = state.outputs.iter().find(|o| o.name == monitor).or(state.outputs.first());
        let took = found.map(|o| (o.global, o.output.clone())).and_then(|(global, output)| {
            (state.offer, state.offered, state.upside_down, state.done) = (None, false, false, None);
            let frame = manager.capture_output(0, &output, &q, ());
            let picture = (|| {
                if !wait(&mut queue, &mut state, stop, |s| s.offered || s.done.is_some()) {
                    return None;
                }
                let shape = state.offer.filter(|s| state.offered && s.w > 0 && s.h > 0)?;
                let decode = decoder(shape.format).filter(|d| shape.stride as usize >= shape.w as usize * d.0)?;
                if buffer.as_ref().is_none_or(|b| b.shape != shape) {
                    buffer = Some(Buffer::new(&shm, shape, &q)?);
                    last = 0;
                }
                let b = buffer.as_ref()?;
                if last == global && wayland_client::Proxy::version(&frame) >= 2 {
                    frame.copy_with_damage(&b.buffer);
                } else {
                    frame.copy(&b.buffer);
                }
                if !wait(&mut queue, &mut state, stop, |s| s.done.is_some()) || state.done != Some(true) {
                    return None;
                }
                // Only now: it may have been turned while waiting.
                let transform = state.outputs.iter().find(|o| o.global == global)?.transform;
                let size = if sideways(transform) { (SIZE.1, SIZE.0) } else { SIZE };
                let small = shrink(shape, size, decode, |at, line| b.file.read_exact_at(line, at)).ok()?;
                last = global;
                Some(upright(small, transform, state.upside_down))
            })();
            frame.destroy();
            picture
        });
        match took {
            Some(p) => {
                show(p);
                (worked, failures) = (true, 0);
                std::thread::sleep(INTERVAL.saturating_sub(started.elapsed()));
            }
            // A monitor that is off or being changed is back soon enough.
            None => {
                last = 0;
                failures += 1;
                if connection.protocol_error().is_some() || (!worked && failures > 5) {
                    return End::Unsupported;
                }
                let since = Instant::now();
                while since.elapsed() < Duration::from_millis(500) && !stop.load(Relaxed) {
                    let _ = queue.roundtrip(&mut state);
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
    }
    End::Stopped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrinks_and_decodes() {
        // Left half red, right half blue, in the usual layout, with padding.
        let shape = Shape { format: wl_shm::Format::Xrgb8888, w: 100, h: 60, stride: 420 };
        let mut data = vec![9u8; 420 * 60];
        for y in 0..60 {
            for x in 0..100 {
                let c = if x < 50 { [0, 0, 255, 0] } else { [255, 0, 0, 0] };
                data[y * 420 + x * 4..][..4].copy_from_slice(&c);
            }
        }
        let p = shrink(shape, (2, 2), decoder(shape.format).unwrap(), |at, line| {
            line.copy_from_slice(&data[at as usize..][..line.len()]);
            Ok(())
        });
        assert_eq!(p.unwrap().rgb, [255, 0, 0, 0, 0, 255, 255, 0, 0, 0, 0, 255]);
        let ten_bit = decoder(wl_shm::Format::Xrgb2101010).unwrap().1;
        assert_eq!(ten_bit(&(1023u32 << 20 | 512 << 10).to_le_bytes()), [255, 128, 0]);
    }

    #[test]
    fn turns_pictures() {
        let p = Picture { w: 2, h: 1, rgb: vec![1, 1, 1, 2, 2, 2] };
        let first = |t, down| {
            let p = upright(p.clone(), t, down);
            (p.w, p.h, p.rgb[0])
        };
        assert_eq!(first(Transform::Normal, false), (2, 1, 1));
        assert_eq!(first(Transform::_180, false), (2, 1, 2));
        assert_eq!(first(Transform::Flipped, false), (2, 1, 2));
        assert_eq!(first(Transform::_90, false), (1, 2, 1));
        assert_eq!(first(Transform::_270, false), (1, 2, 2));
    }
}
