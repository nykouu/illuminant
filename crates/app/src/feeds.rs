//! Listens to games. Each one that is switched on gets a thread of its own,
//! and everything stays on this computer.

use gtk::glib;
use illuminant_engine::game::{Arena, Game};
use illuminant_engine::{installed, mood, programs};
use serde_json::Value;
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// Valve's games report here. The others have ports of their own.
pub const VALVE: u16 = 27653;
pub const FORZA: u16 = 27655;
const KITS: u16 = 27656;
const TRUCKS: u16 = 27657;
const CHROMA_WEB: u16 = 54235;
pub const DIRT: u16 = 27658;
const RACE: u16 = 27659;
pub const SENSE: u16 = 27660;

#[derive(Clone)]
pub struct Feed {
    pub arena: Arc<Arena>,
    pub stop: Arc<AtomicBool>,
    /// Told whenever something was heard.
    pub tell: async_channel::Sender<()>,
}

impl Feed {
    fn on(&self) -> bool {
        !self.stop.load(Relaxed)
    }
    fn heard(&self) {
        let _ = self.tell.try_send(());
    }
    /// Sleeps, but notices when it's over.
    fn rest(&self, seconds: f32) {
        let end = Instant::now() + Duration::from_secs_f32(seconds);
        while self.on() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(50).min(end.saturating_duration_since(Instant::now())));
        }
    }
    fn start(&self, f: impl FnOnce(Feed) + Send + 'static) {
        let me = self.clone();
        std::thread::spawn(move || f(me));
    }

    pub fn valve(&self, token: String) {
        self.start(move |f| {
            f.serve(VALVE, |f, r| {
                if f.arena.report(&r.json, &token) {
                    f.heard();
                }
                Some(Value::Null)
            })
        });
    }

    /// Games made for Razer and Logitech lighting, through our stand-ins.
    pub fn kits(&self) {
        self.start(|f| {
            f.packets(KITS, |f, b| {
                f.arena.kit(|k| k.packet(b));
            })
        });
    }

    /// Games made for SteelSeries find this address in a file of ours.
    pub fn sense(&self) {
        self.start(|f| {
            f.serve(SENSE, |f, r| {
                let answer = f.arena.kit(|k| if r.method == "POST" { k.sense.answer(&r.path, &r.json) } else { None });
                f.heard();
                answer
            })
        });
    }

    pub fn chroma_web(&self) {
        let address = format!("localhost:{CHROMA_WEB}");
        self.start(move |f| {
            f.serve(CHROMA_WEB, |f, r| {
                let answer = f.arena.kit(|k| k.web(&r.method, &r.path, &r.json, &address));
                f.heard();
                answer
            })
        });
    }

    pub fn game(&self, game: Game) {
        let udp = |port, read: fn(&mut mood::Mood, &[u8])| self.start(move |f| f.packets(port, |f, b| f.arena.tell(game, |m| read(m, b))));
        match game {
            Game::Cs2 | Game::Dota2 => (),
            Game::Forza => udp(FORZA, mood::forza),
            Game::F1 => udp(20777, mood::f1),
            Game::Beamng => udp(4444, mood::outgauge),
            Game::Dirt => udp(DIRT, mood::dirt),
            Game::Simulators => udp(RACE, mood::race),
            Game::Trucks => udp(TRUCKS, mood::truck),
            Game::Minecraft => udp(39571, |m, b| {
                if let Ok(json) = serde_json::from_slice(b) {
                    mood::minecraft(m, &json);
                }
            }),
            Game::RocketLeague => self.start(rocket_league),
            Game::WarThunder => self.start(|f| {
                f.ask(8111, 0.2, |f, port| {
                    let indicators = get(port, "/indicators")?;
                    let state = get(port, "/state").unwrap_or(Value::Null);
                    f.arena.tell(Game::WarThunder, |m| mood::war_thunder(m, &indicators, &state));
                    Some(())
                })
            }),
            Game::Osu => self.start(|f| {
                f.ask(24050, 0.05, |f, port| {
                    let json = get(port, "/json/v2")?;
                    f.arena.tell(Game::Osu, |m| mood::osu(m, &json));
                    Some(())
                })
            }),
            Game::Elite => self.start(elite),
            Game::Tf2 => self.start(tf2),
        }
    }

    /// Asks over and over. While nobody answers or plays, only now and then.
    fn ask(&self, port: u16, seconds: f32, mut once: impl FnMut(&Feed, u16) -> Option<()>) {
        while self.on() {
            let answered = once(self, port).is_some();
            if answered {
                self.heard();
            }
            self.rest(if answered && self.arena.get().is_on() { seconds } else { 3.0 });
        }
    }

    fn packets(&self, port: u16, mut each: impl FnMut(&Feed, &[u8])) {
        let mut tries = 0;
        while self.on() {
            let socket = match UdpSocket::bind((Ipv4Addr::LOCALHOST, port)) {
                Ok(s) => s,
                Err(e) => {
                    // The one before may still be letting go of it.
                    tries += 1;
                    if tries == 3 {
                        eprintln!("Couldn't listen to games on port {port}: {e}");
                    }
                    self.rest(if tries < 3 { 0.6 } else { 3.0 });
                    continue;
                }
            };
            let _ = socket.set_read_timeout(Some(Duration::from_millis(400)));
            let mut buffer = [0; 4096];
            while self.on() {
                match socket.recv(&mut buffer) {
                    Ok(n) => {
                        each(self, &buffer[..n]);
                        self.heard();
                    }
                    Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => (),
                    Err(_) => break,
                }
            }
        }
    }

    /// Answers requests like a web page, with JSON.
    fn serve(&self, port: u16, mut answer: impl FnMut(&Feed, &Request) -> Option<Value>) {
        let mut tries = 0;
        let server = loop {
            match TcpListener::bind((Ipv4Addr::LOCALHOST, port)) {
                Ok(s) => break s,
                Err(e) if tries == 3 => eprintln!("Couldn't listen to games on port {port}: {e}"),
                Err(_) => (),
            }
            // The one before may still be letting go of it.
            tries += 1;
            self.rest(if tries < 3 { 0.6 } else { 3.0 });
            if !self.on() {
                return;
            }
        };
        let _ = server.set_nonblocking(true);
        while self.on() {
            let Ok((mut stream, _)) = server.accept() else {
                std::thread::sleep(Duration::from_millis(15));
                continue;
            };
            let Some(request) = receive(&mut stream) else { continue };
            let (status, body) = match answer(self, &request) {
                Some(Value::Null) => ("200 OK", String::new()),
                Some(json) => ("200 OK", json.to_string()),
                None => ("404 Not Found", String::new()),
            };
            let head = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = stream.write_all((head + &body).as_bytes());
        }
    }
}

struct Request {
    method: String,
    path: String,
    json: Value,
}

fn receive(stream: &mut TcpStream) -> Option<Request> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(Duration::from_millis(500))).ok()?;
    stream.set_write_timeout(Some(Duration::from_millis(500))).ok()?;
    let (mut data, mut chunk) = (vec![], [0; 8192]);
    let mut waiting = true;
    loop {
        let n = stream.read(&mut chunk).ok().filter(|n| *n > 0)?;
        data.extend(&chunk[..n]);
        if data.len() > 1 << 20 {
            return None;
        }
        let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
        let head = String::from_utf8_lossy(&data[..end]).into_owned();
        let small = head.to_lowercase();
        let size: usize = small.lines().find_map(|l| l.strip_prefix("content-length:")?.trim().parse().ok()).unwrap_or(0);
        let body = &data[end + 4..];
        if body.len() >= size {
            let mut words = head.lines().next()?.split(' ');
            let (method, path) = (words.next()?.to_string(), words.next()?.to_string());
            let json = serde_json::from_slice(&body[..size]).unwrap_or(Value::Null);
            return Some(Request { method, path, json });
        }
        // .NET asks whether it may go on.
        if std::mem::take(&mut waiting) && small.contains("expect: 100-continue") {
            stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").ok()?;
        }
    }
}

/// A page on this computer that holds JSON.
fn get(port: u16, path: &str) -> Option<Value> {
    let mut stream = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), Duration::from_millis(300)).ok()?;
    stream.set_read_timeout(Some(Duration::from_millis(800))).ok()?;
    // Version 1.0, so that the answer comes in one piece.
    stream.write_all(format!("GET {path} HTTP/1.0\r\nHost: localhost:{port}\r\nConnection: close\r\n\r\n").as_bytes()).ok()?;
    let (mut data, mut chunk) = (vec![], [0; 16384]);
    loop {
        // Some keep the line open once they are done.
        if let (Some(start), Some(b'}')) = (data.iter().position(|b| *b == b'{'), data.trim_ascii_end().last()) {
            if let Ok(json) = serde_json::from_slice(data[start..].trim_ascii_end()) {
                return Some(json);
            }
        }
        match stream.read(&mut chunk) {
            Ok(n) if n > 0 && data.len() < 4 << 20 => data.extend(&chunk[..n]),
            _ => return None,
        }
    }
}

/// Everything that is there whole. What's left stays for next time.
fn whole(data: &mut Vec<u8>) -> Vec<Value> {
    let mut all = vec![];
    let mut stream = serde_json::Deserializer::from_slice(data).into_iter::<Value>();
    let mut used = 0;
    let mut broken = false;
    loop {
        match stream.next() {
            Some(Ok(v)) => {
                all.push(v);
                used = stream.byte_offset();
            }
            Some(Err(e)) => {
                broken = !e.is_eof();
                break;
            }
            None => break,
        }
    }
    if broken {
        data.clear();
    } else {
        data.drain(..used);
    }
    all
}

fn rocket_league(f: Feed) {
    while f.on() {
        let Ok(mut stream) = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, 49123)), Duration::from_millis(300)) else {
            f.rest(3.0);
            continue;
        };
        let _ = stream.set_read_timeout(Some(Duration::from_millis(400)));
        let (mut data, mut chunk) = (vec![], [0; 16384]);
        while f.on() {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => data.extend(&chunk[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => continue,
                Err(_) => break,
            }
            for event in whole(&mut data) {
                f.arena.tell(Game::RocketLeague, |m| mood::rocket_league(m, &event));
            }
            if data.len() > 4 << 20 {
                data.clear();
            }
            f.heard();
        }
        f.arena.tell(Game::RocketLeague, |m| m.end());
        f.heard();
        f.rest(2.0);
    }
}

/// Folders of a game, and of the Windows it runs in.
pub fn places(game: Game) -> Vec<installed::Installed> {
    installed::games(&glib::home_dir()).into_iter().filter(|g| game.is_called(&g.name)).collect()
}

/// Notices when a game that only writes files is gone, like after a crash.
struct Closing(Game, &'static [&'static str], u32, Instant);

impl Closing {
    fn check(&mut self, f: &Feed) {
        if self.3.elapsed() < Duration::from_secs(10) || !f.arena.get().is_on_for(self.0) {
            return;
        }
        self.3 = Instant::now();
        let ours = |p: &programs::Program| p.steam == Some(self.2) || p.names.iter().any(|n| self.1.iter().any(|s| n.starts_with(s)));
        if !crate::host::running().iter().any(ours) {
            f.arena.tell(self.0, |m| m.end());
            f.heard();
        }
    }
}

fn elite(f: Feed) {
    let mut closing = Closing(Game::Elite, &["elitedangerous"], 359320, Instant::now());
    let files: Vec<PathBuf> = places(Game::Elite)
        .into_iter()
        .filter_map(|g| g.prefix)
        .map(|p| p.join("drive_c/users/steamuser/Saved Games/Frontier Developments/Elite Dangerous/Status.json"))
        .collect();
    let time = |p: &PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    // One from last week says nothing about today.
    let mut seen: Vec<Option<SystemTime>> = files.iter().map(time).collect();
    while f.on() && !files.is_empty() {
        closing.check(&f);
        for (file, seen) in files.iter().zip(&mut seen) {
            let now = time(file);
            if now.is_none() || now == *seen {
                continue;
            }
            // It may be half written; then it's read again next time.
            if let Some(json) = std::fs::read(file).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) {
                *seen = now;
                f.arena.tell(Game::Elite, |m| mood::elite(m, &json));
                f.heard();
            }
        }
        f.rest(if f.arena.get().is_on() { 0.1 } else { 1.0 });
    }
}

fn tf2(f: Feed) {
    let me = programs::steam_name(&glib::home_dir()).unwrap_or_default();
    let Some(path) = places(Game::Tf2).into_iter().next().map(|g| g.folder.join("tf/console.log")) else { return };
    let size = |p: &PathBuf| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    let mut at = size(&path);
    let mut rest = vec![];
    let mut closing = Closing(Game::Tf2, &["tf_", "hl2"], 440, Instant::now());
    while f.on() {
        closing.check(&f);
        let now = size(&path);
        if now < at {
            // It started over.
            (at, rest) = (0, vec![]);
        }
        if now > at {
            let mut new = vec![];
            let read = std::fs::File::open(&path).and_then(|mut file| {
                file.seek(SeekFrom::Start(at))?;
                file.take(1 << 20).read_to_end(&mut new)
            });
            at += read.unwrap_or(0) as u64;
            rest.extend(new);
            while let Some(end) = rest.iter().position(|b| *b == b'\n') {
                let line = String::from_utf8_lossy(&rest[..end]).into_owned();
                rest.drain(..=end);
                f.arena.tell(Game::Tf2, |m| mood::tf2(m, &line, &me));
            }
            f.heard();
        }
        f.rest(if f.arena.get().is_on() { 0.1 } else { 1.0 });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_json_out_of_a_stream() {
        let mut data = br#"{"Event":"A","Data":"{\"x\":\"}{\"}"}{"Event":"B"}
{"Event":"#
            .to_vec();
        let events = whole(&mut data);
        assert_eq!(events.iter().map(|e| e["Event"].as_str().unwrap()).collect::<Vec<_>>(), ["A", "B"]);
        data.extend(br#""C"}"#);
        assert_eq!(whole(&mut data)[0]["Event"], "C");
        assert!(data.is_empty());
        data.extend(b"nonsense");
        assert!(whole(&mut data).is_empty() && data.is_empty());
    }
}
