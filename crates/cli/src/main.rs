use illuminant_client::{Client, Device, Error, Rgb, DEFAULT_ADDR};
use illuminant_engine::effect::{Direction, Effect, Look};
use illuminant_engine::layout;
use illuminant_engine::player::{restore, Clock, Part, Player, Show, Stage};
use std::collections::HashMap;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};

const HELP: &str = "\
illuminant-cli: one effect across all your OpenRGB devices

  illuminant-cli list                       Show devices, zones and LED counts
  illuminant-cli run [options]              Play an effect until Ctrl+C
  illuminant-cli effects                    Show the effects and their settings
  illuminant-cli walk DEVICE [ZONE]         Light one LED at a time, to map positions
  illuminant-cli timing DEVICE              Measure how fast a device takes new colours
  illuminant-cli resize DEVICE ZONE LEDS    Set a zone's LED count (OpenRGB remembers it)

Options for run:
  --effect NAME      Any name from `effects` (default rainbow)
  --colors A,B,C     One to three colours, like ff7800,ed333b
  --direction NAME   right (default), left, up or down
  --speed N          1 is normal
  --brightness N     0 to 100 (default 100)
  --fps N            Upper limit for every device (default 60)
  --device N         Only this device; can be given more than once
  --seconds N        Stop by itself after N seconds

Everywhere:
  --server ADDR      Default 127.0.0.1:6742

Your previous lighting is put back when run or walk stops.";

type Res<T> = Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Copy)]
struct Settings {
    look: Look,
    speed: f32,
    brightness: f32,
    fps: f32,
}

struct Args {
    words: Vec<String>,
    server: String,
    settings: Settings,
    only: Vec<usize>,
    seconds: Option<f32>,
}

fn parse_args() -> Res<Args> {
    let mut a = Args {
        words: vec![],
        server: DEFAULT_ADDR.into(),
        settings: Settings { look: Look::new(Effect::Rainbow), speed: 1.0, brightness: 1.0, fps: 60.0 },
        only: vec![],
        seconds: None,
    };
    let (mut effect, mut colors, mut direction) = (Effect::Rainbow, None, Direction::Right);
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        if matches!(arg.as_str(), "--help" | "-h") {
            a.words = vec!["help".into()];
            return Ok(a);
        }
        if !arg.starts_with("--") {
            a.words.push(arg);
            continue;
        }
        let value = it.next().ok_or_else(|| format!("{arg} needs a value"))?;
        let number = || -> Res<f32> {
            match value.parse::<f32>() {
                Ok(n) if n.is_finite() && n >= 0.0 => Ok(n),
                _ => Err(format!("{arg}: \"{value}\" isn't a number I can use").into()),
            }
        };
        match arg.as_str() {
            "--server" => a.server = value,
            "--effect" => effect = Effect::from_id(&value).ok_or_else(|| format!("unknown effect \"{value}\", see `illuminant-cli effects`"))?,
            "--colors" => {
                let list = value.split(',').map(parse_color).collect::<Res<Vec<_>>>()?;
                if list.len() > 3 {
                    return Err("--colors takes up to three colours".into());
                }
                // Fewer than three repeat, so one colour gives a single-colour effect.
                colors = Some(std::array::from_fn(|i| list[i % list.len()]));
            }
            "--direction" => {
                direction = match value.as_str() {
                    "right" => Direction::Right,
                    "left" => Direction::Left,
                    "up" => Direction::Up,
                    "down" => Direction::Down,
                    _ => return Err("--direction is right, left, up or down".into()),
                }
            }
            "--speed" => a.settings.speed = number()?,
            "--brightness" => a.settings.brightness = number()?.min(100.0) / 100.0,
            "--fps" => a.settings.fps = number()?.clamp(1.0, 240.0),
            "--device" => a.only.push(value.parse().map_err(|_| "--device needs a number from `list`")?),
            "--seconds" => a.seconds = Some(number()?),
            _ => return Err(format!("unknown option {arg}").into()),
        }
    }
    let look = Look::new(effect);
    a.settings.look = Look { palette: colors.unwrap_or(look.palette), direction, ..look };
    Ok(a)
}

fn parse_color(s: &str) -> Res<Rgb> {
    let hex = s.trim_start_matches('#');
    if hex.len() == 6 {
        if let Ok(v) = u32::from_str_radix(hex, 16) {
            return Ok(Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8));
        }
    }
    Err(format!("\"{s}\" isn't a colour like ff8800").into())
}

fn main() -> ExitCode {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("illuminant-cli {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    match parse_args().and_then(run_command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run_command(a: Args) -> Res<()> {
    match a.words.first().map(String::as_str) {
        Some("list") => list(&connect(&a.server)?.devices()?),
        Some("effects") => {
            for e in Effect::ALL {
                let colors = if e.default_palette().is_some() { "--colors" } else { "" };
                let direction = if e.has_direction() { "--direction" } else { "" };
                println!("{:<14} {colors:<9} {direction}", e.id());
            }
        }
        Some("run") => return run(&a),
        Some("walk") => return walk(&a),
        Some("timing") => return timing(&a),
        Some("resize") => return resize(&a),
        _ => println!("{HELP}"),
    }
    Ok(())
}

fn connect(server: &str) -> Res<Client> {
    Client::connect(server, "illuminant-cli").map_err(|e| match e {
        Error::Io(e) => format!(
            "can't reach OpenRGB at {server} ({e}).\n\
             Start it with `openrgb --server`, or switch the server on in OpenRGB's SDK Server tab."
        )
        .into(),
        e => e.into(),
    })
}

fn list(devices: &[Device]) {
    for (i, d) in devices.iter().enumerate() {
        let mode = match d.streaming_mode() {
            Some(m) => format!("streams in \"{}\" mode", d.modes[m].name),
            None => "can't be streamed to".into(),
        };
        println!("{i}: {} [{}], {} LEDs, {mode}", d.name, d.kind_name(), d.colors.len());
        for (zi, z) in d.zones.iter().enumerate() {
            let grid = z.matrix.as_ref().map_or(String::new(), |m| format!(", {}x{} grid", m.width, m.height));
            let limit = if z.resizable() { format!(" (up to {})", z.leds_max) } else { String::new() };
            println!("     zone {zi}: {}: {} LEDs{limit}{grid}", z.name, z.leds);
        }
        if layout::is_sl_infinity(d) && d.colors.is_empty() {
            println!(
                "     No fans are set up, so this hub stays dark. Ports use zones in pairs:\n     \
                 0+1, 2+3, 4+5 and 6+7. Give both zones 16 LEDs per fan. For 3 fans on port 1:\n       \
                 illuminant-cli resize {i} 0 48\n       illuminant-cli resize {i} 1 48"
            );
        }
    }
}

fn resize(a: &Args) -> Res<()> {
    let number = |i: usize| -> Res<usize> {
        let word = a.words.get(i).ok_or("usage: illuminant-cli resize DEVICE ZONE LEDS")?;
        Ok(word.parse().map_err(|_| format!("\"{word}\" isn't a whole number"))?)
    };
    let (di, zi, leds) = (number(1)?, number(2)?, number(3)?);
    let client = connect(&a.server)?;
    let devices = client.devices()?;
    let d = devices.get(di).ok_or("no device with that number")?;
    let z = d.zones.get(zi).ok_or("no zone with that number")?;
    if !z.resizable() {
        return Err(format!("{} has a fixed size of {} LEDs", z.name, z.leds).into());
    }
    if leds < z.leds_min as usize || leds > z.leds_max as usize {
        return Err(format!("{} takes {} to {} LEDs", z.name, z.leds_min, z.leds_max).into());
    }
    if layout::is_sl_infinity(d) && leds % layout::SL_INFINITY_FAN != 0 {
        return Err("this hub needs 16 LEDs per fan: 16, 32, 48 or 64".into());
    }
    client.resize_zone(d.id, zi as u32, leds as u32)?;
    let now = client.devices()?;
    let now = now.iter().find(|n| n.id == d.id).ok_or("the device disappeared")?;
    println!("{}, {}: {} -> {} LEDs", d.name, z.name, z.leds, now.zones[zi].leds);
    Ok(())
}

fn on_ctrl_c() -> Res<Arc<AtomicBool>> {
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    ctrlc::set_handler(move || flag.store(true, Relaxed))?;
    Ok(stop)
}

fn run(a: &Args) -> Res<()> {
    let stop = on_ctrl_c()?;
    let epoch = Instant::now();
    let done = || stop.load(Relaxed) || a.seconds.is_some_and(|s| epoch.elapsed().as_secs_f32() >= s);
    let mut before: HashMap<u32, Device> = HashMap::new();
    let mut client = connect(&a.server)?;
    let mut first = true;
    let stage = Stage::new(Show { clock: Clock::new(a.settings.speed), brightness: a.settings.brightness, fps: a.settings.fps, ..Show::new(a.settings.look) });

    // One pass per device list: hotplug and reconnects start a new one.
    while !done() {
        if !client.is_connected() {
            std::thread::sleep(Duration::from_secs(1));
            if let Ok(c) = connect(&a.server) {
                println!("Reconnected.");
                client = c;
                before.clear(); // a restarted server hands out new IDs
            }
            continue;
        }
        let generation = client.list_generation();
        let devices = match client.devices() {
            Ok(d) => d,
            Err(Error::Disconnected | Error::Io(_)) => continue,
            Err(e) => return Err(e.into()),
        };
        if let Some(bad) = a.only.iter().find(|i| first && **i >= devices.len()) {
            return Err(format!("no device {bad}; see `illuminant-cli list`").into());
        }
        let shapes: Vec<_> = devices.iter().map(layout::shape).collect();
        let places = layout::arrange(&devices, &shapes);
        let points: Vec<_> = shapes.iter().zip(&places).map(|(s, p)| p.points(s)).collect();
        let mut playing = Vec::new();
        for (i, (d, p)) in devices.into_iter().zip(points).enumerate() {
            if !a.only.is_empty() && !a.only.contains(&i) {
                continue;
            }
            let problem = if d.colors.is_empty() {
                "no LEDs set up, see `illuminant-cli list`"
            } else if d.streaming_mode().is_none() {
                "it has no direct control mode"
            } else {
                before.entry(d.id).or_insert_with(|| d.clone());
                let part = Part { points: Arc::new(p), level: 1.0, flash: None, own: vec![] };
                stage.update(|show| {
                    show.parts.insert(d.id, part);
                });
                playing.push(d);
                continue;
            };
            println!("Skipping {}: {problem}", d.name);
        }
        if playing.is_empty() && first {
            return Err("nothing to light up".into());
        }
        if first {
            println!("Playing on {} device(s). Press Ctrl+C to stop.", playing.len());
        }
        first = false;
        let started = Instant::now();
        let mut player = Player::start(&client, playing, &stage);
        while !done() && client.is_connected() && client.list_generation() == generation {
            std::thread::sleep(Duration::from_millis(50));
            if player.finished() && !player.stats.is_empty() {
                break;
            }
        }
        player.stop();
        report(&player, started.elapsed());
        if done() {
            break;
        }
        if !client.is_connected() {
            println!("Lost OpenRGB, waiting for it to come back...");
        } else if client.list_generation() != generation {
            println!("Devices changed, starting again.");
            std::thread::sleep(Duration::from_millis(500)); // changes come in bursts
        } else {
            return Err("every device stopped responding".into());
        }
    }
    restore_all(&client, before.values());
    Ok(())
}

fn restore_all<'a>(client: &Client, before: impl Iterator<Item = &'a Device>) {
    for d in before {
        if let Err(e) = restore(client, d) {
            println!("Couldn't restore {}: {e}", d.name);
        }
    }
}

fn report(player: &Player, elapsed: Duration) {
    println!("\n{:<42} {:>9}  {:<12} {:>5}", "Device", "real fps", "limited by", "late");
    for (device, s) in &player.stats {
        println!(
            "{:<42} {:>9.0}  {:<12} {:>5}",
            device.name,
            s.shown_fps(elapsed),
            if s.at_device_limit() { "device" } else { "frame limit" },
            s.late.load(Relaxed)
        );
        if let Some(e) = &*s.error.lock().unwrap() {
            println!("  stopped: {e}");
        }
    }
}

/// Sends as fast as the device allows and shows how long each write takes.
fn timing(a: &Args) -> Res<()> {
    let usage = "usage: illuminant-cli timing DEVICE";
    let di: usize = a.words.get(1).ok_or(usage)?.parse().map_err(|_| usage)?;
    let stop = on_ctrl_c()?;
    let client = connect(&a.server)?;
    let devices = client.devices()?;
    let d = devices.get(di).ok_or("no device with that number")?;
    if d.colors.is_empty() || d.streaming_mode().is_none() {
        return Err(format!("{} has nothing to light, see `illuminant-cli list`", d.name).into());
    }
    let zones = d.zones.iter().filter(|z| z.leds > 0).count();
    println!("{}: {} LEDs in {zones} zone(s). Measuring for 10 seconds...", d.name, d.colors.len());
    client.set_custom_mode(d.id)?;
    let mut sender = client.frames(d.id);
    let started = Instant::now();
    let (mut waits, mut missed, mut n) = (Vec::new(), 0, 0u8);
    while started.elapsed() < Duration::from_secs(10) && !stop.load(Relaxed) {
        n = n.wrapping_add(16);
        let sent = Instant::now();
        if sender.send(&vec![Rgb(n, 0, 255 - n); d.colors.len()], Duration::from_secs(3))? {
            waits.push(sent.elapsed().as_secs_f32() * 1000.0);
        } else {
            missed += 1;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    // An idle device takes a frame at once, so only the waits are writes.
    waits.retain(|w| *w > 2.0);
    waits.sort_by(f32::total_cmp);
    match waits.len() {
        0 => println!("Every frame was taken at once: faster than this can measure."),
        n => println!(
            "One full update takes {:.0} ms (fastest {:.0}, slowest {:.0}), about {:.1} a second",
            waits[n / 2],
            waits[0],
            waits[n - 1],
            1000.0 / (waits[n / 2] + 2.0)
        ),
    }
    println!("Frames OpenRGB missed: {missed}");
    restore_all(&client, std::iter::once(d));
    Ok(())
}

fn walk(a: &Args) -> Res<()> {
    let usage = "usage: illuminant-cli walk DEVICE [ZONE]";
    let di: usize = a.words.get(1).ok_or(usage)?.parse().map_err(|_| usage)?;
    let zone: Option<usize> = a.words.get(2).map(|z| z.parse()).transpose().map_err(|_| usage)?;
    let stop = on_ctrl_c()?;
    let client = connect(&a.server)?;
    let devices = client.devices()?;
    let d = devices.get(di).ok_or("no device with that number")?;
    if zone.is_some_and(|z| z >= d.zones.len()) {
        return Err("no zone with that number".into());
    }
    if d.colors.is_empty() || d.streaming_mode().is_none() {
        return Err(format!("{} has nothing to light, see `illuminant-cli list`", d.name).into());
    }
    client.set_custom_mode(d.id)?;
    let mut sender = client.frames(d.id);
    let mut first_led = 0;
    'zones: for (zi, z) in d.zones.iter().enumerate() {
        let range = first_led..first_led + z.leds as usize;
        first_led = range.end;
        if zone.is_some_and(|want| want != zi) {
            continue;
        }
        for led in range.clone() {
            if stop.load(Relaxed) {
                break 'zones;
            }
            println!("zone {zi} ({}), LED {}", z.name, led - range.start);
            let mut frame = vec![Rgb::BLACK; d.colors.len()];
            if let Some(c) = frame.get_mut(led) {
                *c = Rgb::WHITE;
            }
            sender.send(&frame, Duration::from_secs(1))?;
            std::thread::sleep(Duration::from_millis(700));
        }
    }
    restore_all(&client, std::iter::once(d));
    Ok(())
}
