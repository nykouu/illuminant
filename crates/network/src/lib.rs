//! Lights on the local network, driven without OpenRGB.
//!
//! Each one shows up as a `Device` like any other. `open` connects to it,
//! `Session` keeps it supplied with colours.

mod discover;
mod govee;
mod hue;
pub mod mqtt;
mod nanoleaf;
mod session;
mod wled;

pub use discover::{discover, Found};
pub use session::{Light, Session};

use illuminant_client::{Device, Mode, Rgb, Zone, ZoneKind, COLOR_MODE_PER_LED};
pub use illuminant_engine::settings::{NetLight, Protocol};
use serde_json::Value;
use std::time::Duration;

pub type Res<T> = Result<T, String>;

/// Device IDs from here on belong to network lights.
pub const FIRST_ID: u32 = 1 << 30;

const TIMEOUT: Duration = Duration::from_secs(3);

/// A connected light. Dropping it without `close` leaves the last colours.
pub(crate) trait Output {
    fn send(&mut self, colors: &[Rgb]) -> Res<()>;
    fn fps(&self) -> f32;
    /// Unchanged colours have to be sent again this often.
    fn keepalive(&self) -> Duration {
        Duration::from_secs(1)
    }
    /// Most lights don't confirm colours, so this asks whether they're there.
    fn check(&mut self) -> Res<()> {
        Ok(())
    }
    /// Puts back what the light showed before.
    fn close(&mut self) {}
}

pub(crate) fn open(light: &NetLight) -> Res<(Device, Box<dyn Output>)> {
    match light.protocol {
        Protocol::Wled => wled::open(light),
        Protocol::Govee => govee::open(light),
        Protocol::Nanoleaf => nanoleaf::open(light),
        Protocol::Hue => hue::open(light),
    }
}

pub fn device_id(light: &NetLight) -> u32 {
    FIRST_ID + light.id.parse::<u32>().unwrap_or(0) % FIRST_ID
}

/// How far adding a light got.
#[derive(Clone, Debug, PartialEq)]
pub enum Adding {
    /// Somebody has to press the button on the light first.
    PressButton,
    Done(NetLight),
}

/// Tries to add the light at an address. Takes up to a few seconds.
pub fn add(protocol: Protocol, address: &str) -> Res<Adding> {
    let address = address.trim().trim_start_matches("http://").trim_start_matches("https://").trim_end_matches('/');
    if address.is_empty() || address.contains(['/', ' ', '?', '#', '@']) {
        return Err("That isn’t an address".into());
    }
    let mut light = NetLight { protocol, address: address.into(), ..Default::default() };
    let paired = match protocol {
        Protocol::Nanoleaf => nanoleaf::pair(&mut light)?,
        Protocol::Hue => hue::pair(&mut light)?,
        _ => true,
    };
    if !paired {
        return Ok(Adding::PressButton);
    }
    (light.name, light.serial) = match protocol {
        Protocol::Wled => wled::identify(&light)?,
        Protocol::Govee => govee::identify(&light)?,
        Protocol::Nanoleaf => nanoleaf::identify(&light)?,
        Protocol::Hue => hue::identify(&light)?,
    };
    if protocol == Protocol::Hue {
        light.area = areas(&light)?.first().map(|a| a.0.clone()).unwrap_or_default();
    }
    Ok(Adding::Done(light))
}

/// What a Hue bridge can play on: its entertainment areas, then all lights.
pub fn areas(light: &NetLight) -> Res<Vec<(String, String)>> {
    hue::areas(light)
}

/// How many separately lit parts a light has, if that is known.
pub fn known_segments(light: &NetLight) -> Option<u32> {
    govee::known_segments(&light.name)
}

pub(crate) struct About {
    pub kind: i32,
    pub vendor: &'static str,
    pub version: String,
    pub zone: Zone,
    pub spots: Vec<(f32, f32)>,
}

pub(crate) fn device(light: &NetLight, about: About) -> Device {
    let count = about.zone.leds as usize;
    Device {
        id: device_id(light),
        kind: about.kind,
        name: light.name.clone(),
        vendor: about.vendor.into(),
        description: String::new(),
        version: about.version,
        serial: light.serial.clone(),
        location: light.address.clone(),
        active_mode: 0,
        modes: vec![Mode { name: "Direct".into(), color_mode: COLOR_MODE_PER_LED, ..Default::default() }],
        zones: vec![about.zone],
        led_names: vec![],
        colors: vec![Rgb::BLACK; count],
        spots: about.spots,
    }
}

pub(crate) fn strip(name: &str, leds: usize) -> Zone {
    let kind = if leds == 1 { ZoneKind::Single } else { ZoneKind::Linear };
    let n = leds as u32;
    Zone { name: name.into(), kind, leds_min: n, leds_max: n, leds: n, matrix: None }
}

/// The address without a port.
pub(crate) fn host(address: &str) -> &str {
    match address.rsplit_once(':') {
        Some((h, port)) if port.bytes().all(|b| b.is_ascii_digit()) && !h.contains(':') => h,
        _ => address,
    }
}

/// The address with a port, unless it already has one.
pub(crate) fn with_port(address: &str, port: u16) -> String {
    if host(address) == address {
        format!("{address}:{port}")
    } else {
        address.into()
    }
}

pub(crate) struct Answer {
    pub status: u16,
    pub body: Value,
}

/// One request with JSON both ways. An error means that nothing answered.
pub(crate) fn http(method: &str, url: &str, body: Option<&Value>) -> Res<Answer> {
    use ureq::tls::{TlsConfig, TlsProvider};
    // Hue bridges sign their own certificates, so there is nothing to check
    // them against. Everything here stays on the local network.
    let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).disable_verification(true).build();
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder().timeout_global(Some(TIMEOUT)).http_status_as_error(false).max_redirects(0).proxy(None).tls_config(tls).build(),
    );
    let request = ureq::http::Request::builder().method(method).uri(url).header("content-type", "application/json");
    let text = body.map_or(String::new(), Value::to_string);
    let request = request.body(text).map_err(|_| "That isn’t an address".to_string())?;
    let mut answer = agent.run(request).map_err(|e| match e {
        ureq::Error::Timeout(_) => "It doesn’t answer".to_string(),
        ureq::Error::Io(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => "It refused the connection".to_string(),
        ureq::Error::Io(_) | ureq::Error::HostNotFound => "It can’t be reached".to_string(),
        e => format!("It can’t be reached: {e}"),
    })?;
    let text = answer.body_mut().with_config().limit(4 << 20).read_to_string().map_err(|e| e.to_string())?;
    Ok(Answer { status: answer.status().as_u16(), body: serde_json::from_str(&text).unwrap_or(Value::Null) })
}

pub(crate) fn udp(address: String) -> Res<std::net::UdpSocket> {
    let text = |e: std::io::Error| e.to_string();
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").map_err(text)?;
    socket.connect(address).map_err(text)?;
    Ok(socket)
}

/// Sends and shrugs off "nobody is listening" answers, which come late and
/// belong to an earlier packet.
pub(crate) fn push(socket: &std::net::UdpSocket, data: &[u8]) -> Res<()> {
    match socket.send(data) {
        Err(e) if e.kind() != std::io::ErrorKind::ConnectionRefused => Err(e.to_string()),
        _ => Ok(()),
    }
}

pub(crate) fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        assert_eq!((host("10.0.0.2:80"), host("wled.local"), host("fe80::1")), ("10.0.0.2", "wled.local", "fe80::1"));
        assert_eq!(with_port("a", 16021), "a:16021");
        assert_eq!(with_port("a:9", 16021), "a:9");
        for bad in ["", "a b", "x/../y", "u@h"] {
            assert!(add(Protocol::Wled, bad).is_err());
        }
    }
}
