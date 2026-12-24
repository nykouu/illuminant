//! WLED: JSON over HTTP to ask, DDP over UDP for colours.

use crate::*;
use illuminant_client::Matrix;
use serde_json::json;
use std::net::UdpSocket;

/// 480 lights, which fits a network packet.
const CHUNK: usize = 1440;

struct Wled {
    url: String,
    socket: UdpSocket,
    sequence: u8,
}

fn info(light: &NetLight) -> Res<Value> {
    let info = http("GET", &format!("http://{}/json/info", light.address), None)?.body;
    if info["leds"]["count"].as_u64().is_none() {
        return Err("This doesn’t look like WLED".into());
    }
    Ok(info)
}

pub fn identify(light: &NetLight) -> Res<(String, String)> {
    let info = info(light)?;
    let name = text(&info["name"]);
    Ok((if name.is_empty() { "WLED".into() } else { name }, text(&info["mac"])))
}

pub fn open(light: &NetLight) -> Res<(Device, Box<dyn Output>)> {
    let info = info(light)?;
    let count = info["leds"]["count"].as_u64().unwrap_or(0).min(20_000) as usize;
    if count == 0 {
        return Err("WLED has no lights set up".into());
    }
    let mut zone = strip("Lights", count);
    let matrix = &info["leds"]["matrix"];
    if let (Some(w), Some(h)) = (matrix["w"].as_u64(), matrix["h"].as_u64()) {
        let (width, height) = (w as usize, h as usize);
        if width > 0 && width.checked_mul(height).is_some_and(|n| n <= count) {
            let cells = (0..(width * height) as u32).map(Some).collect();
            zone.kind = ZoneKind::Matrix;
            zone.matrix = Some(Matrix { width, height, cells });
        }
    }
    let about = About { kind: 4, vendor: "WLED", version: text(&info["ver"]), zone, spots: vec![] };
    let socket = udp(with_port(host(&light.address), 4048))?;
    Ok((device(light, about), Box::new(Wled { url: format!("http://{}/json", light.address), socket, sequence: 0 })))
}

/// The packets of one frame. Only the last one makes it visible.
fn packets(colors: &[Rgb], sequence: u8) -> Vec<Vec<u8>> {
    let data: Vec<u8> = colors.iter().flat_map(|c| [c.0, c.1, c.2]).collect();
    let last = data.len().div_ceil(CHUNK).max(1) - 1;
    data.chunks(CHUNK)
        .enumerate()
        .map(|(i, chunk)| {
            // Version 1, sequence, 8-bit RGB, default output
            let mut p = vec![0x40 | (i == last) as u8, sequence, 0x0b, 1];
            p.extend(((i * CHUNK) as u32).to_be_bytes());
            p.extend((chunk.len() as u16).to_be_bytes());
            p.extend(chunk);
            p
        })
        .collect()
}

impl Output for Wled {
    fn send(&mut self, colors: &[Rgb]) -> Res<()> {
        self.sequence = self.sequence % 15 + 1;
        packets(colors, self.sequence).iter().try_for_each(|p| push(&self.socket, p))
    }
    fn fps(&self) -> f32 {
        40.0
    }
    fn check(&mut self) -> Res<()> {
        http("GET", &format!("{}/info", self.url), None).map(|_| ())
    }
    fn close(&mut self) {
        // Otherwise WLED waits a moment before it takes over again.
        let _ = http("POST", &format!("{}/state", self.url), Some(&json!({"live": false})));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_strips_take_several_packets() {
        let p = packets(&vec![Rgb(1, 2, 3); 500], 7);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0][..13], [0x40, 7, 0x0b, 1, 0, 0, 0, 0, 0x05, 0xa0, 1, 2, 3]);
        assert_eq!(p[1][..10], [0x41, 7, 0x0b, 1, 0, 0, 0x05, 0xa0, 0, 60]);
        assert_eq!(packets(&[Rgb(9, 9, 9)], 1)[0].len(), 13);
    }
}
