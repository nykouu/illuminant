//! A small OpenRGB SDK client for protocol 6 (OpenRGB 1.0 and later).
//!
//! One background thread reads everything the server sends, so hotplug
//! notices and acknowledgements arrive while frames are being streamed.

mod model;
pub use model::*;

use std::collections::{HashMap, VecDeque};
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub const DEFAULT_ADDR: &str = "127.0.0.1:6742";
const PROTOCOL: u32 = 6;
const REPLY_TIMEOUT: Duration = Duration::from_secs(5);
/// Far above any real device description; guards against a corrupt header.
const MAX_PACKET: u32 = 16 * 1024 * 1024;

mod id {
    pub const CONTROLLER_COUNT: u32 = 0;
    pub const CONTROLLER_DATA: u32 = 1;
    pub const ACK: u32 = 10;
    pub const PROTOCOL_VERSION: u32 = 40;
    pub const SET_CLIENT_NAME: u32 = 50;
    pub const DEVICE_LIST_UPDATED: u32 = 100;
    pub const RESCAN_DEVICES: u32 = 140;
    pub const RESIZE_ZONE: u32 = 1000;
    pub const UPDATE_LEDS: u32 = 1050;
    pub const SET_CUSTOM_MODE: u32 = 1100;
    pub const UPDATE_MODE: u32 = 1101;
}

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Parse(ParseError),
    TooOld(u32),
    Disconnected,
    Timeout(&'static str),
    Refused(&'static str, u32),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Parse(e) => write!(f, "{e}"),
            Error::TooOld(v) => write!(f, "this OpenRGB speaks protocol {v}; version 1.0 or later (protocol 6) is needed"),
            Error::Disconnected => write!(f, "OpenRGB closed the connection"),
            Error::Timeout(what) => write!(f, "OpenRGB did not answer: {what}"),
            Error::Refused(what, code) => write!(f, "OpenRGB refused: {what} (status {code})"),
        }
    }
}
impl std::error::Error for Error {}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}
impl From<ParseError> for Error {
    fn from(e: ParseError) -> Self {
        Error::Parse(e)
    }
}
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Default)]
struct State {
    replies: VecDeque<(u32, u32, Vec<u8>)>,
    /// Per (device, packet id): acknowledgements received and the last status.
    acks: HashMap<(u32, u32), (u64, u32)>,
    list_generation: u64,
    closed: bool,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    writer: Mutex<TcpStream>,
    /// Requests with a reply are made one at a time.
    request: Mutex<()>,
}

/// Cheap to clone; every clone uses the same connection.
#[derive(Clone)]
pub struct Client {
    shared: Arc<Shared>,
    _close: Arc<CloseOnDrop>,
}

struct CloseOnDrop(TcpStream);
impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

impl Client {
    pub fn connect(addr: &str, client_name: &str) -> Result<Client> {
        let addr = addr.to_socket_addrs()?.next().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "address not found"))?;
        let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(3))?;
        stream.set_nodelay(true)?;
        stream.set_write_timeout(Some(REPLY_TIMEOUT))?;
        let shared = Arc::new(Shared { state: Mutex::default(), changed: Condvar::new(), writer: Mutex::new(stream.try_clone()?), request: Mutex::new(()) });
        let reader = stream.try_clone()?;
        let for_thread = shared.clone();
        std::thread::spawn(move || {
            let _ = read_loop(reader, &for_thread);
            for_thread.state.lock().unwrap().closed = true;
            for_thread.changed.notify_all();
        });
        let client = Client { shared, _close: Arc::new(CloseOnDrop(stream)) };

        let reply = client.request(0, id::PROTOCOL_VERSION, &PROTOCOL.to_le_bytes())?;
        let version = Reader::new(&reply).u32("the protocol version")?;
        if version < PROTOCOL {
            return Err(Error::TooOld(version));
        }
        let mut name = client_name.as_bytes().to_vec();
        name.push(0);
        client.send(0, id::SET_CLIENT_NAME, &name)?;
        Ok(client)
    }

    fn send(&self, device: u32, packet: u32, body: &[u8]) -> Result<()> {
        let mut out = Vec::with_capacity(16 + body.len());
        out.extend(b"ORGB");
        out.extend(device.to_le_bytes());
        out.extend(packet.to_le_bytes());
        out.extend((body.len() as u32).to_le_bytes());
        out.extend(body);
        self.shared.writer.lock().unwrap().write_all(&out)?;
        Ok(())
    }

    fn request(&self, device: u32, packet: u32, body: &[u8]) -> Result<Vec<u8>> {
        let _one_at_a_time = self.shared.request.lock().unwrap();
        self.shared.state.lock().unwrap().replies.clear();
        // The 1.1 server can miss the wake-up for a queued request, which
        // leaves it waiting until the next one. Asking again nudges it.
        for _ in 0..5 {
            self.send(device, packet, body)?;
            let deadline = Instant::now() + REPLY_TIMEOUT / 5;
            let mut st = self.shared.state.lock().unwrap();
            loop {
                while let Some((d, p, data)) = st.replies.pop_front() {
                    if d == device && p == packet {
                        return Ok(data);
                    }
                }
                if st.closed {
                    return Err(Error::Disconnected);
                }
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                st = self.shared.changed.wait_timeout(st, left).unwrap().0;
            }
        }
        Err(Error::Timeout("no reply to a request"))
    }

    pub fn devices(&self) -> Result<Vec<Device>> {
        let reply = self.request(0, id::CONTROLLER_COUNT, &[])?;
        let mut r = Reader::new(&reply);
        let count = r.u32("the device list")?;
        let ids = (0..count).map(|_| r.u32("the device list")).collect::<std::result::Result<Vec<_>, _>>()?;
        ids.into_iter()
            .map(|dev| {
                let data = self.request(dev, id::CONTROLLER_DATA, &[])?;
                Ok(Reader::new(&data).device(dev)?)
            })
            .collect()
    }

    fn ack_count(&self, device: u32, packet: u32) -> u64 {
        let st = self.shared.state.lock().unwrap();
        st.acks.get(&(device, packet)).map_or(0, |a| a.0)
    }

    /// Waits until `target` acknowledgements have arrived. `Ok(false)` on timeout.
    fn wait_ack(&self, device: u32, packet: u32, target: u64, timeout: Duration) -> Result<bool> {
        let deadline = Instant::now() + timeout;
        let mut st = self.shared.state.lock().unwrap();
        loop {
            if let Some((n, status)) = st.acks.get(&(device, packet)).copied() {
                if n >= target {
                    return match status {
                        0 => Ok(true),
                        code => Err(Error::Refused("a lighting command", code)),
                    };
                }
            }
            if st.closed {
                return Err(Error::Disconnected);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(false);
            }
            st = self.shared.changed.wait_timeout(st, left).unwrap().0;
        }
    }

    fn command(&self, device: u32, packet: u32, body: &[u8], what: &'static str) -> Result<()> {
        let target = self.ack_count(device, packet) + 1;
        self.send(device, packet, body)?;
        match self.wait_ack(device, packet, target, Duration::from_secs(1)) {
            Ok(true) => Ok(()),
            Ok(false) => {
                // Same missed wake-up as in `request`.
                self.send(device, packet, body)?;
                match self.wait_ack(device, packet, target, REPLY_TIMEOUT)? {
                    true => Ok(()),
                    false => Err(Error::Timeout(what)),
                }
            }
            Err(Error::Refused(_, code)) => Err(Error::Refused(what, code)),
            Err(e) => Err(e),
        }
    }

    /// Puts the device in its per-LED streaming mode.
    pub fn set_custom_mode(&self, device: u32) -> Result<()> {
        self.command(device, id::SET_CUSTOM_MODE, &[], "switching to direct control")
    }

    /// Applies a mode without saving it to the device's memory.
    pub fn update_mode(&self, device: u32, index: usize, mode: &Mode) -> Result<()> {
        self.command(device, id::UPDATE_MODE, &encode_mode(index, mode), "changing the mode")
    }

    /// Sets a zone's LED count. OpenRGB remembers it.
    pub fn resize_zone(&self, device: u32, zone: u32, leds: u32) -> Result<()> {
        let mut body = zone.to_le_bytes().to_vec();
        body.extend(leds.to_le_bytes());
        self.command(device, id::RESIZE_ZONE, &body, "resizing the zone")
    }

    /// Asks the server to look for devices again. The list-changed notice follows.
    pub fn rescan(&self) -> Result<()> {
        self.send(0, id::RESCAN_DEVICES, &[])
    }

    pub fn frames(&self, device: u32) -> FrameSender {
        FrameSender { client: self.clone(), device, due: self.ack_count(device, id::UPDATE_LEDS) }
    }

    /// Goes up each time the server says its device list changed.
    pub fn list_generation(&self) -> u64 {
        self.shared.state.lock().unwrap().list_generation
    }

    pub fn is_connected(&self) -> bool {
        !self.shared.state.lock().unwrap().closed
    }
}

/// Sends frames to one device with at most one in flight.
///
/// The server cannot accept new colours while it is still writing the last
/// ones to the hardware, so waiting for each acknowledgement makes every
/// device run at the speed it can really manage, and frames never pile up.
pub struct FrameSender {
    client: Client,
    device: u32,
    due: u64,
}

impl FrameSender {
    /// `Ok(false)` means the acknowledgement is late. Sending the next frame
    /// also nudges a server that missed its wake-up.
    pub fn send(&mut self, colors: &[Rgb], ack_timeout: Duration) -> Result<bool> {
        self.client.send(self.device, id::UPDATE_LEDS, &encode_leds(colors))?;
        self.due += 1;
        self.client.wait_ack(self.device, id::UPDATE_LEDS, self.due, ack_timeout)
    }

    /// Frames sent but not acknowledged yet.
    pub fn outstanding(&self) -> u64 {
        self.due.saturating_sub(self.client.ack_count(self.device, id::UPDATE_LEDS))
    }

    /// Waits for everything sent so far.
    pub fn settle(&mut self, timeout: Duration) -> Result<bool> {
        self.client.wait_ack(self.device, id::UPDATE_LEDS, self.due, timeout)
    }
}

fn read_loop(mut stream: TcpStream, shared: &Shared) -> io::Result<()> {
    let mut header = [0u8; 16];
    loop {
        stream.read_exact(&mut header)?;
        let field = |i: usize| u32::from_le_bytes(header[i..i + 4].try_into().unwrap());
        let (device, packet, size) = (field(4), field(8), field(12));
        if &header[..4] != b"ORGB" || size > MAX_PACKET {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "bad packet header"));
        }
        let mut body = vec![0; size as usize];
        stream.read_exact(&mut body)?;

        let mut st = shared.state.lock().unwrap();
        match packet {
            id::ACK if body.len() >= 8 => {
                let acked = u32::from_le_bytes(body[..4].try_into().unwrap());
                let status = u32::from_le_bytes(body[4..8].try_into().unwrap());
                let entry = st.acks.entry((device, acked)).or_default();
                *entry = (entry.0 + 1, status);
            }
            id::DEVICE_LIST_UPDATED => st.list_generation += 1,
            id::CONTROLLER_COUNT | id::CONTROLLER_DATA | id::PROTOCOL_VERSION => st.replies.push_back((device, packet, body)),
            _ => continue, // other notifications aren't used yet
        }
        drop(st);
        shared.changed.notify_all();
    }
}
