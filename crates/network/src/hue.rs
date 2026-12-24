//! Philips Hue: entertainment areas stream over encrypted UDP, about 25
//! times a second. Lights outside of one are set one by one, which is slow.

use crate::*;
use openssl::ssl::{ErrorCode, Ssl, SslContext, SslMethod, SslOptions, SslStream, SslVersion};
use serde_json::json;
use std::io::{self, Read, Write};
use std::net::UdpSocket;
use std::time::Instant;

/// Stands for all lights of the bridge instead of an area.
const ALL: &str = "lights";
/// The bridge takes no more than this many in one area.
const MAX: usize = 20;

/// New bridges insist on HTTPS, very old ones don't have it.
fn call(light: &NetLight, method: &str, path: &str, body: Option<&Value>) -> Res<Value> {
    let secure = http(method, &format!("https://{}/api{path}", light.address), body);
    let answer = match secure {
        Ok(a) if a.status != 404 => a,
        _ => http(method, &format!("http://{}/api{path}", light.address), body)?,
    };
    let error = &answer.body[0]["error"];
    match error["type"].as_i64() {
        None => Ok(answer.body),
        Some(1) => Err("The bridge no longer accepts Illuminant. Remove it and add it again.".into()),
        Some(n) => Err(format!("{n}: {}", text(&error["description"]))),
    }
}

/// False until somebody presses the round button on the bridge.
pub fn pair(light: &mut NetLight) -> Res<bool> {
    let ask = json!({"devicetype": "illuminant#desktop", "generateclientkey": true});
    match call(light, "POST", "", Some(&ask)) {
        Ok(answer) => {
            let given = &answer[0]["success"];
            (light.token, light.key) = (text(&given["username"]), text(&given["clientkey"]));
            if light.token.is_empty() {
                Err("This doesn’t look like a Hue bridge".into())
            } else {
                Ok(true)
            }
        }
        Err(e) if e.starts_with("101:") => Ok(false),
        Err(e) => Err(e),
    }
}

pub fn identify(light: &NetLight) -> Res<(String, String)> {
    let config = call(light, "GET", "/0/config", None)?;
    let id = text(&config["bridgeid"]);
    if id.is_empty() {
        return Err("This doesn’t look like a Hue bridge".into());
    }
    let name = text(&config["name"]);
    Ok((if name.is_empty() { "Philips Hue".into() } else { name }, id))
}

pub fn areas(light: &NetLight) -> Res<Vec<(String, String)>> {
    let groups = call(light, "GET", &format!("/{}/groups", light.token), None)?;
    let mut all: Vec<_> = groups
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, g)| g["type"] == "Entertainment" && g["lights"].as_array().is_some_and(|l| !l.is_empty()))
        .map(|(id, g)| (id.clone(), text(&g["name"])))
        .collect();
    all.push((ALL.into(), "All Lights (Slow)".into()));
    Ok(all)
}

pub fn open(light: &NetLight) -> Res<(Device, Box<dyn Output>)> {
    let lights = call(light, "GET", &format!("/{}/lights", light.token), None)?;
    if light.area == ALL || light.area.is_empty() {
        open_all(light, &lights)
    } else {
        open_area(light, &lights)
    }
}

fn about(count: usize, spots: Vec<(f32, f32)>) -> About {
    About { kind: 11, vendor: "Philips Hue", version: String::new(), zone: strip("Lights", count), spots }
}

/// Puts lights back the way they were in this list.
fn restore(light: &NetLight, before: &[(String, Value)]) {
    for (id, state) in before {
        let mut back = json!({"on": state["on"], "transitiontime": 4});
        if state["on"] == true {
            back["bri"] = state["bri"].clone();
            let mode = state["colormode"].as_str().unwrap_or("");
            if ["xy", "ct"].contains(&mode) {
                back[mode] = state[mode].clone();
            } else if mode == "hs" {
                (back["hue"], back["sat"]) = (state["hue"].clone(), state["sat"].clone());
            }
        }
        let _ = call(light, "PUT", &format!("/{}/lights/{id}/state", light.token), Some(&back));
    }
}

fn states(ids: &[String], lights: &Value) -> Vec<(String, Value)> {
    ids.iter().map(|id| (id.clone(), lights[id]["state"].clone())).collect()
}

struct Area {
    light: NetLight,
    stream: SslStream<Datagrams>,
    ids: Vec<u16>,
    sequence: u8,
    before: Vec<(String, Value)>,
}

fn open_area(light: &NetLight, lights: &Value) -> Res<(Device, Box<dyn Output>)> {
    let group = call(light, "GET", &format!("/{}/groups/{}", light.token, light.area), None)?;
    let ids: Vec<String> = group["lights"].as_array().into_iter().flatten().map(text).take(MAX).collect();
    if ids.is_empty() {
        return Err("The entertainment area is gone or empty".into());
    }
    // Places in the room run from -1 to 1. Height matters most on a wall;
    // without it, near and far become low and high.
    let place = |id: &String, axis: usize| group["locations"][id][axis].as_f64().unwrap_or(0.0) as f32;
    let heights: Vec<f32> = ids.iter().map(|id| place(id, 2)).collect();
    let flat = heights.iter().all(|h| (h - heights[0]).abs() < 0.05);
    let spots = ids.iter().map(|id| (place(id, 0), -place(id, if flat { 1 } else { 2 }))).collect();

    let path = format!("/{}/groups/{}", light.token, light.area);
    let on = call(light, "PUT", &path, Some(&json!({"stream": {"active": true}})));
    on.map_err(|e| format!("The bridge didn’t start the entertainment area. Another app may be using it. ({e})"))?;
    let stream = connect(light).inspect_err(|_| stop(light))?;
    let numbers = ids.iter().filter_map(|i| i.parse().ok()).collect();
    let before = states(&ids, lights);
    Ok((device(light, about(ids.len(), spots)), Box::new(Area { light: light.clone(), stream, ids: numbers, sequence: 0, before })))
}

fn stop(light: &NetLight) {
    let _ = call(light, "PUT", &format!("/{}/groups/{}", light.token, light.area), Some(&json!({"stream": {"active": false}})));
}

fn message(ids: &[u16], colors: &[Rgb], sequence: u8) -> Vec<u8> {
    let mut m = b"HueStream".to_vec();
    // Version 1.0, sequence, reserved, RGB, reserved
    m.extend([1, 0, sequence, 0, 0, 0, 0]);
    for (id, c) in ids.iter().zip(colors) {
        m.push(0);
        m.extend(id.to_be_bytes());
        // 16 bits a colour
        m.extend([c.0, c.0, c.1, c.1, c.2, c.2]);
    }
    m
}

impl Output for Area {
    fn send(&mut self, colors: &[Rgb]) -> Res<()> {
        self.sequence = self.sequence.wrapping_add(1);
        let data = message(&self.ids, colors, self.sequence);
        self.stream.write_all(&data).map_err(|_| "The bridge ended the connection".to_string())
    }
    fn fps(&self) -> f32 {
        25.0
    }
    fn check(&mut self) -> Res<()> {
        let path = format!("/{}/groups/{}", self.light.token, self.light.area);
        match call(&self.light, "GET", &path, None)?["stream"]["active"].as_bool() {
            Some(false) => Err("Another app took over the entertainment area".into()),
            _ => Ok(()),
        }
    }
    fn close(&mut self) {
        let _ = self.stream.shutdown();
        stop(&self.light);
        restore(&self.light, &self.before);
    }
}

/// Lets the encryption read and write whole packets.
#[derive(Debug)]
struct Datagrams(UdpSocket);

impl Read for Datagrams {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.recv(buffer)
    }
}
impl Write for Datagrams {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.send(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn hex(text: &str) -> Option<Vec<u8>> {
    if !text.is_ascii() || text.is_empty() || text.len() % 2 == 1 {
        return None;
    }
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok()).collect()
}

fn connect(light: &NetLight) -> Res<SslStream<Datagrams>> {
    let failed = |_| "The encryption couldn’t be set up".to_string();
    let key = hex(&light.key).ok_or("The key for this bridge is missing. Remove it and add it again.")?;
    let user = light.token.clone();
    let mut context = SslContext::builder(SslMethod::dtls_client()).map_err(failed)?;
    context.set_min_proto_version(Some(SslVersion::DTLS1_2)).map_err(failed)?;
    context.set_cipher_list("PSK-AES128-GCM-SHA256").map_err(failed)?;
    context.set_options(SslOptions::NO_QUERY_MTU);
    context.set_psk_client_callback(move |_, _, identity, secret| {
        // The identity ends with a zero byte.
        if user.len() + 1 > identity.len() || key.len() > secret.len() {
            return Ok(0);
        }
        identity[..user.len()].copy_from_slice(user.as_bytes());
        identity[user.len()] = 0;
        secret[..key.len()].copy_from_slice(&key);
        Ok(key.len())
    });
    let mut ssl = Ssl::new(&context.build()).map_err(failed)?;
    ssl.set_mtu(1200).map_err(failed)?;
    let socket = udp(format!("{}:2100", host(&light.address)))?;
    socket.set_read_timeout(Some(Duration::from_millis(300))).map_err(|e| e.to_string())?;
    let mut stream = SslStream::new(ssl, Datagrams(socket)).map_err(failed)?;
    // Packets can get lost, and the bridge needs a moment to get ready.
    let end = Instant::now() + Duration::from_secs(6);
    loop {
        match stream.connect() {
            Ok(()) => return Ok(stream),
            Err(e) if Instant::now() < end => {
                let refused = e.io_error().is_some_and(|e| e.kind() == io::ErrorKind::ConnectionRefused);
                if refused {
                    std::thread::sleep(Duration::from_millis(100));
                } else if e.code() != ErrorCode::WANT_READ && e.io_error().is_none() {
                    return Err("The bridge refused the key. Remove it and add it again.".into());
                }
            }
            Err(_) => return Err("The bridge didn’t open the entertainment connection".into()),
        }
    }
}

struct All {
    light: NetLight,
    ids: Vec<String>,
    shown: Vec<Option<Rgb>>,
    before: Vec<(String, Value)>,
}

fn open_all(light: &NetLight, lights: &Value) -> Res<(Device, Box<dyn Output>)> {
    let ids: Vec<String> = lights
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, l)| l["state"]["xy"].is_array() && l["state"]["reachable"] != false)
        .map(|(id, _)| id.clone())
        .collect();
    if ids.is_empty() {
        return Err("The bridge has no color lights in reach".into());
    }
    let about = about(ids.len(), vec![]);
    let (shown, before) = (vec![None; ids.len()], states(&ids, lights));
    Ok((device(light, about), Box::new(All { light: light.clone(), ids, shown, before })))
}

/// Hue's colour space, from screen colours.
fn xy(c: Rgb) -> (f32, f32) {
    let l = |v: u8| {
        let v = v as f32 / 255.0;
        if v > 0.04045 {
            ((v + 0.055) / 1.055).powf(2.4)
        } else {
            v / 12.92
        }
    };
    let (r, g, b) = (l(c.0), l(c.1), l(c.2));
    let x = r * 0.4124 + g * 0.3576 + b * 0.1805;
    let y = r * 0.2126 + g * 0.7152 + b * 0.0722;
    let z = r * 0.0193 + g * 0.1192 + b * 0.9505;
    let sum = (x + y + z).max(1e-6);
    (x / sum, y / sum)
}

impl Output for All {
    /// Sets the one light that is furthest off, since the bridge only
    /// manages about ten a second.
    fn send(&mut self, colors: &[Rgb]) -> Res<()> {
        let off = |a: Option<Rgb>, b: Rgb| match a {
            None => 1000,
            Some(a) => [(a.0, b.0), (a.1, b.1), (a.2, b.2)].iter().map(|(a, b)| a.abs_diff(*b) as u32).sum(),
        };
        let worst = (0..self.ids.len().min(colors.len())).max_by_key(|i| off(self.shown[*i], colors[*i]));
        let Some(i) = worst.filter(|i| off(self.shown[*i], colors[*i]) > 3) else { return Ok(()) };
        let c = colors[i];
        let bright = c.0.max(c.1).max(c.2);
        let state = if bright == 0 {
            json!({"on": false, "transitiontime": 1})
        } else {
            let (x, y) = xy(c);
            json!({"on": true, "bri": bright.min(254), "xy": [x, y], "transitiontime": 1})
        };
        call(&self.light, "PUT", &format!("/{}/lights/{}/state", self.light.token, self.ids[i]), Some(&state))?;
        self.shown[i] = Some(c);
        Ok(())
    }
    fn fps(&self) -> f32 {
        10.0
    }
    fn keepalive(&self) -> Duration {
        Duration::ZERO
    }
    fn close(&mut self) {
        restore(&self.light, &self.before);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_message() {
        let m = message(&[1, 300], &[Rgb(255, 0, 16), Rgb(1, 2, 3)], 9);
        assert_eq!(m.len(), 16 + 18);
        assert_eq!(&m[..16], b"HueStream\x01\x00\x09\0\0\0\0");
        assert_eq!(m[16..25], [0, 0, 1, 255, 255, 0, 0, 16, 16]);
        assert_eq!(m[25..28], [0, 1, 44]);
    }

    #[test]
    fn colours_convert() {
        let near = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01;
        assert!(near(xy(Rgb(255, 0, 0)), (0.64, 0.33)));
        assert!(near(xy(Rgb(255, 255, 255)), (0.3127, 0.329)));
        assert_eq!(hex("00ff1"), None);
        assert_eq!(hex("00FF"), Some(vec![0, 255]));
        assert_eq!(hex("zz"), None);
    }
}
