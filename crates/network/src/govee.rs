//! Govee's LAN control, and the Razer mode that lights segments one by one.

use crate::*;
use base64::Engine;
use illuminant_client::Matrix;
use serde_json::json;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::sync::Mutex;
use std::time::Instant;

/// Everything answers to this one port, so only one may ask at a time.
static ANSWERS: Mutex<()> = Mutex::new(());
const GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);

enum Shape {
    Line,
    /// Rows from the bottom up, every other one the other way round.
    Snake(usize),
    /// Two bars with a screen between them, the right one first.
    Bars,
}

/// Models with a known number of segments, as listed in OpenRGB.
const MODELS: [(&str, u32, Shape); 6] = [
    ("H6022", 132, Shape::Snake(12)),
    ("H6046", 20, Shape::Bars),
    ("H612F", 12, Shape::Line),
    ("H619A", 20, Shape::Line),
    ("H70B1", 20, Shape::Line),
    ("H607C", 174, Shape::Line),
];

fn model(name: &str) -> Option<&'static (&'static str, u32, Shape)> {
    MODELS.iter().find(|m| name.contains(m.0))
}

pub fn known_segments(name: &str) -> Option<u32> {
    model(name).map(|m| m.1)
}

fn message(cmd: &str, data: Value) -> Vec<u8> {
    json!({"msg": {"cmd": cmd, "data": data}}).to_string().into_bytes()
}

/// Sends a question to an address and passes answers on until one is enough.
fn ask<T>(to: SocketAddrV4, cmd: &str, data: Value, wait: Duration, mut take: impl FnMut(&Value, Ipv4Addr) -> Option<T>) -> Res<Option<T>> {
    let _one = ANSWERS.lock().unwrap_or_else(|e| e.into_inner());
    let text = |e: std::io::Error| e.to_string();
    let socket = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::DGRAM, None).map_err(text)?;
    socket.set_reuse_address(true).map_err(text)?;
    let any = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 4002);
    socket.bind(&any.into()).map_err(|_| "Another program uses port 4002, which Govee lights answer to".to_string())?;
    let socket: UdpSocket = socket.into();
    socket.send_to(&message(cmd, data), to).map_err(text)?;
    let end = Instant::now() + wait;
    let mut buffer = [0; 4096];
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        socket.set_read_timeout(Some(left.max(Duration::from_millis(1)))).map_err(text)?;
        let Ok((n, from)) = socket.recv_from(&mut buffer) else { continue };
        let answer: Value = serde_json::from_slice(buffer[..n].trim_ascii_end().strip_suffix(b"\0").unwrap_or(&buffer[..n])).unwrap_or_default();
        let std::net::IpAddr::V4(from) = from.ip() else { continue };
        if answer["msg"]["cmd"] == cmd {
            if let Some(t) = take(&answer["msg"]["data"], from) {
                return Ok(Some(t));
            }
        }
    }
}

fn ip(address: &str) -> Res<Ipv4Addr> {
    use std::net::ToSocketAddrs;
    let all = (host(address), 4003).to_socket_addrs().map_err(|_| "It can’t be reached".to_string())?;
    all.filter_map(|a| if let std::net::IpAddr::V4(v) = a.ip() { Some(v) } else { None }).next().ok_or("It can’t be reached".into())
}

/// Calls back for every light that answers in time.
pub fn scan(wait: Duration, mut found: impl FnMut(Found)) -> Res<()> {
    ask(SocketAddrV4::new(GROUP, 4001), "scan", json!({"account_topic": "reserve"}), wait, |data, from| {
        let address = data["ip"].as_str().map_or(from.to_string(), String::from);
        found(Found { protocol: Protocol::Govee, address, name: format!("Govee {}", text(&data["sku"])).trim().into() });
        None::<()>
    })
    .map(|_| ())
}

pub fn identify(light: &NetLight) -> Res<(String, String)> {
    let to = SocketAddrV4::new(ip(&light.address)?, 4001);
    ask(to, "scan", json!({"account_topic": "reserve"}), TIMEOUT, |data, from| {
        (from == *to.ip()).then(|| (format!("Govee {}", text(&data["sku"])).trim().to_string(), text(&data["device"])))
    })?
    .ok_or("It doesn’t answer. LAN Control has to be on in the light’s settings in the Govee app.".into())
}

struct Govee {
    ip: Ipv4Addr,
    socket: UdpSocket,
    leds: usize,
    on: bool,
    before: Value,
}

fn zone(light: &NetLight) -> Zone {
    let model = model(&light.name);
    let n = if light.leds > 0 { light.leds } else { model.map_or(1, |m| m.1) }.min(255) as usize;
    let mut zone = strip("Segments", n);
    // A number set by hand means that the listed shape doesn't fit.
    match model.filter(|m| m.1 as usize == n).map(|m| &m.2) {
        Some(Shape::Snake(width)) => {
            let (width, height) = (*width, n / width);
            let led = |x: usize, y: usize| {
                let row = height - 1 - y;
                row * width + if row % 2 == 1 { x } else { width - 1 - x }
            };
            let cells = (0..height).flat_map(|y| (0..width).map(move |x| Some(led(x, y) as u32))).collect();
            zone.kind = ZoneKind::Matrix;
            zone.matrix = Some(Matrix { width, height, cells });
        }
        Some(Shape::Bars) => {
            let (width, height) = (12, n / 2);
            let led = |x: usize, y: usize| match x {
                0 => Some((height + y) as u32),
                11 => Some(y as u32),
                _ => None,
            };
            let cells = (0..height).flat_map(|y| (0..width).map(move |x| led(x, y))).collect();
            zone.kind = ZoneKind::Matrix;
            zone.matrix = Some(Matrix { width, height, cells });
        }
        _ => {}
    }
    zone
}

pub fn open(light: &NetLight) -> Res<(Device, Box<dyn Output>)> {
    let ip = ip(&light.address)?;
    let before = status(ip)?;
    let zone = zone(light);
    let leds = zone.leds as usize;
    let about = About { kind: 11, vendor: "Govee", version: String::new(), zone, spots: vec![] };
    let govee = Govee { ip, socket: udp(format!("{ip}:4003"))?, leds, on: true, before };
    govee.tell("turn", json!({"value": 1}))?;
    govee.tell("brightness", json!({"value": 100}))?;
    if leds > 1 {
        govee.razer(&[0xb1, 1])?;
    }
    Ok((device(light, about), Box::new(govee)))
}

fn status(ip: Ipv4Addr) -> Res<Value> {
    let answer = ask(SocketAddrV4::new(ip, 4003), "devStatus", json!({}), Duration::from_secs(2), |data, from| (from == ip).then(|| data.clone()))?;
    answer.ok_or("It doesn’t answer".into())
}

/// Wraps a command for the Razer mode, with its length and a checksum.
fn wrapped(command: &[u8]) -> Vec<u8> {
    let length = command.len() as u16 - 1;
    let mut p = vec![0xbb];
    p.extend(length.to_be_bytes());
    p.extend(command);
    p.push(p.iter().fold(0, |x, b| x ^ b));
    p
}

fn colors_command(colors: &[Rgb]) -> Vec<u8> {
    let mut c = vec![0xb0, 1, colors.len() as u8];
    c.extend(colors.iter().flat_map(|c| [c.0, c.1, c.2]));
    c
}

impl Govee {
    fn tell(&self, cmd: &str, data: Value) -> Res<()> {
        push(&self.socket, &message(cmd, data))
    }
    fn razer(&self, command: &[u8]) -> Res<()> {
        let packed = base64::engine::general_purpose::STANDARD.encode(wrapped(command));
        self.tell("razer", json!({"pt": packed}))
    }
}

impl Output for Govee {
    fn send(&mut self, colors: &[Rgb]) -> Res<()> {
        if self.leds > 1 {
            return self.razer(&colors_command(colors));
        }
        // Black means off here: many of these lights ignore it as a colour.
        let c = colors.first().copied().unwrap_or(Rgb::BLACK);
        let on = c != Rgb::BLACK;
        if on != self.on {
            self.tell("turn", json!({"value": on as u8}))?;
            self.on = on;
        }
        if on {
            self.tell("colorwc", json!({"color": {"r": c.0, "g": c.1, "b": c.2}, "colorTemInKelvin": 0}))?;
        }
        Ok(())
    }
    fn fps(&self) -> f32 {
        if self.leds > 1 {
            25.0
        } else {
            8.0
        }
    }
    fn check(&mut self) -> Res<()> {
        status(self.ip).map(|_| ())
    }
    fn close(&mut self) {
        let pause = || std::thread::sleep(Duration::from_millis(60));
        if self.leds > 1 {
            let _ = self.razer(&[0xb1, 0]);
            pause();
        }
        let b = &self.before;
        let kelvin = b["colorTemInKelvin"].as_u64().unwrap_or(0);
        let _ = self.tell("colorwc", json!({"color": b["color"], "colorTemInKelvin": kelvin}));
        pause();
        let _ = self.tell("brightness", json!({"value": b["brightness"].as_u64().unwrap_or(100)}));
        pause();
        let _ = self.tell("turn", json!({"value": b["onOff"].as_u64().unwrap_or(1)}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn razer_packets_match_known_ones() {
        assert_eq!(wrapped(&[0xb1, 1]), [0xbb, 0, 1, 0xb1, 1, 0x0a]);
        assert_eq!(wrapped(&[0xb1, 0]), [0xbb, 0, 1, 0xb1, 0, 0x0b]);
        let p = wrapped(&colors_command(&[Rgb(255, 0, 1), Rgb(2, 3, 4)]));
        assert_eq!(p[..6], [0xbb, 0, 8, 0xb0, 1, 2]);
        assert_eq!((p.len(), p.iter().fold(0, |x, b| x ^ b)), (13, 0));
    }

    #[test]
    fn known_shapes_use_every_segment_once() {
        for (name, n, _) in &MODELS {
            let z = zone(&NetLight { name: format!("Govee {name}"), ..Default::default() });
            assert_eq!(z.leds, *n);
            if let Some(m) = z.matrix {
                let mut all: Vec<_> = m.cells.iter().flatten().copied().collect();
                all.sort_unstable();
                assert_eq!(all, (0..*n).collect::<Vec<_>>());
            }
        }
        assert_eq!(zone(&NetLight { name: "Govee H9999".into(), ..Default::default() }).leds, 1);
        assert_eq!(zone(&NetLight { name: "Govee H6022".into(), leds: 15, ..Default::default() }).leds, 15);
    }
}
