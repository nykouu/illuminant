//! A small MQTT 3.1.1 client: just enough to be a light in Home Assistant.

use crate::{host, with_port, Res, TIMEOUT};
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// The broker drops us after one and a half of these without a word.
const KEEPALIVE: Duration = Duration::from_secs(30);
const RETRY: (Duration, Duration) = (Duration::from_secs(3), Duration::from_secs(60));
const POLL: Duration = Duration::from_millis(50);

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub topic: String,
    pub text: String,
    /// Kept by the broker for whoever comes later.
    pub keep: bool,
}

impl Message {
    pub fn new(topic: impl Into<String>, text: impl Into<String>, keep: bool) -> Message {
        Message { topic: topic.into(), text: text.into(), keep }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Connected,
    /// Not connected, and why. It keeps trying.
    Problem(String),
    Message(Message),
}

#[derive(Clone, Debug, Default)]
pub struct Broker {
    pub address: String,
    pub user: String,
    pub password: String,
    pub encrypted: bool,
    /// Has to be different for each client.
    pub client: String,
    pub topics: Vec<String>,
}

/// A connection that is kept up in the background. Ends when dropped, after
/// sending what is left.
pub struct Mqtt {
    outbox: Option<Sender<Message>>,
    thread: Option<JoinHandle<()>>,
}

impl Mqtt {
    /// The broker sends `last` for us when the connection breaks.
    pub fn start(broker: Broker, last: Message, tell: impl Fn(Event) + Send + 'static) -> Mqtt {
        let (outbox, inbox) = channel();
        let thread = std::thread::spawn(move || run(&broker, &last, &inbox, &tell));
        Mqtt { outbox: Some(outbox), thread: Some(thread) }
    }

    pub fn send(&self, m: Message) {
        if let Some(o) = &self.outbox {
            let _ = o.send(m);
        }
    }

    /// Ends the connection and waits for that, but not for long.
    pub fn stop(&mut self) {
        self.outbox = None;
        let until = Instant::now() + Duration::from_secs(1);
        while self.thread.as_ref().is_some_and(|t| !t.is_finished()) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        self.thread = None;
    }
}

impl Drop for Mqtt {
    fn drop(&mut self) {
        self.outbox = None;
    }
}

fn run(broker: &Broker, last: &Message, inbox: &Receiver<Message>, tell: &dyn Fn(Event)) {
    let mut wait = RETRY.0;
    loop {
        let started = Instant::now();
        let end = connect(broker, last).and_then(|mut line| {
            // Whatever waited is old. Everything is sent again once connected.
            loop {
                match inbox.try_recv() {
                    Ok(_) => {}
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return Ok(()),
                }
            }
            tell(Event::Connected);
            serve(&mut line, inbox, tell)
        });
        match end {
            Ok(()) => return,
            Err(e) => tell(Event::Problem(e)),
        }
        wait = if started.elapsed() > RETRY.1 { RETRY.0 } else { (wait * 2).min(RETRY.1) };
        let until = Instant::now() + wait;
        while Instant::now() < until {
            match inbox.recv_timeout(POLL) {
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                _ => continue,
            }
        }
    }
}

trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}

struct Line {
    stream: Box<dyn Stream>,
    /// What came in and isn't a whole packet yet.
    pending: Vec<u8>,
}

fn connect(broker: &Broker, last: &Message) -> Res<Line> {
    let address = with_port(broker.address.trim(), if broker.encrypted { 8883 } else { 1883 });
    let unreachable = |_| "The broker can’t be reached".to_string();
    let mut found = address.to_socket_addrs().map_err(|_| "There is nothing at this address".to_string())?.collect::<Vec<_>>();
    // Many home networks only pretend to have IPv6.
    found.sort_by_key(|a| a.is_ipv6());
    let mut tcp = Err(std::io::Error::from(ErrorKind::NotFound));
    for a in found {
        tcp = TcpStream::connect_timeout(&a, TIMEOUT);
        if tcp.is_ok() {
            break;
        }
    }
    let tcp = tcp.map_err(unreachable)?;
    tcp.set_nodelay(true).and_then(|_| tcp.set_write_timeout(Some(TIMEOUT))).and_then(|_| tcp.set_read_timeout(Some(TIMEOUT))).map_err(unreachable)?;
    let control = tcp.try_clone().map_err(unreachable)?;
    let stream: Box<dyn Stream> = if broker.encrypted {
        use openssl::ssl::{SslConnector, SslMethod};
        let tls = SslConnector::builder(SslMethod::tls_client()).map_err(|e| e.to_string())?.build();
        Box::new(tls.connect(host(&address), tcp).map_err(|_| "The encrypted connection failed. The broker’s certificate may not be trusted.".to_string())?)
    } else {
        Box::new(tcp)
    };
    let mut line = Line { stream, pending: vec![] };

    let mut flags = 0b10 | 0b100 | (last.keep as u8) << 5;
    let mut body = vec![];
    if !broker.user.is_empty() {
        flags |= 0x80 | if broker.password.is_empty() { 0 } else { 0x40 };
    }
    text(&mut body, "MQTT");
    body.extend([4, flags]);
    body.extend((KEEPALIVE.as_secs() as u16).to_be_bytes());
    for t in [&broker.client, &last.topic, &last.text] {
        text(&mut body, t);
    }
    if flags & 0x80 != 0 {
        text(&mut body, &broker.user);
    }
    if flags & 0x40 != 0 {
        text(&mut body, &broker.password);
    }
    line.write(0x10, &body)?;
    let until = Instant::now() + TIMEOUT;
    loop {
        match line.read()? {
            Some((0x20, answer)) => match answer.get(1) {
                Some(0) => break,
                Some(4 | 5) => return Err("The broker doesn’t accept this name and password".into()),
                _ => return Err("The broker refused the connection".into()),
            },
            _ if Instant::now() > until => return Err("That isn’t an MQTT broker".into()),
            _ => {}
        }
    }
    if !broker.topics.is_empty() {
        let mut body = vec![0, 1];
        for t in &broker.topics {
            text(&mut body, t);
            body.push(0);
        }
        line.write(0x82, &body)?;
    }
    control.set_read_timeout(Some(POLL)).map_err(unreachable)?;
    Ok(line)
}

/// Until the connection breaks, or everybody who could send is gone.
fn serve(line: &mut Line, inbox: &Receiver<Message>, tell: &dyn Fn(Event)) -> Res<()> {
    let (mut heard, mut asked) = (Instant::now(), Instant::now());
    loop {
        loop {
            match inbox.try_recv() {
                Ok(m) => {
                    let mut body = vec![];
                    text(&mut body, &m.topic);
                    body.extend(m.text.as_bytes());
                    line.write(0x30 | m.keep as u8, &body)?;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    let _ = line.write(0xe0, &[]);
                    return Ok(());
                }
            }
        }
        if asked.elapsed() > KEEPALIVE / 2 {
            line.write(0xc0, &[])?;
            asked = Instant::now();
        }
        while let Some((kind, body)) = line.read()? {
            heard = Instant::now();
            if kind & 0xf0 == 0x30 {
                tell(Event::Message(message(kind, &body).ok_or("The broker sent something odd")?));
            }
        }
        if heard.elapsed() > KEEPALIVE * 2 {
            return Err("The broker went quiet".into());
        }
    }
}

fn message(kind: u8, body: &[u8]) -> Option<Message> {
    let size = u16::from_be_bytes([*body.first()?, *body.get(1)?]) as usize;
    let topic = String::from_utf8(body.get(2..2 + size)?.to_vec()).ok()?;
    // Only asked for messages without a receipt, but skip one's number.
    let rest = if kind & 0b110 != 0 { size + 4 } else { size + 2 };
    Some(Message { topic, text: String::from_utf8_lossy(body.get(rest..)?).into_owned(), keep: kind & 1 != 0 })
}

fn text(out: &mut Vec<u8>, t: &str) {
    let mut end = t.len().min(u16::MAX as usize);
    while !t.is_char_boundary(end) {
        end -= 1;
    }
    out.extend((end as u16).to_be_bytes());
    out.extend(&t.as_bytes()[..end]);
}

impl Line {
    fn write(&mut self, kind: u8, body: &[u8]) -> Res<()> {
        let mut out = vec![kind];
        let mut n = body.len();
        loop {
            out.push((n % 128) as u8 | if n > 127 { 0x80 } else { 0 });
            n /= 128;
            if n == 0 {
                break;
            }
        }
        out.extend(body);
        self.stream.write_all(&out).and_then(|_| self.stream.flush()).map_err(|_| "The connection to the broker broke".to_string())
    }

    /// The next whole packet, or `None` if there isn't one yet.
    fn read(&mut self) -> Res<Option<(u8, Vec<u8>)>> {
        if let Some(p) = self.take()? {
            return Ok(Some(p));
        }
        let mut chunk = [0; 4096];
        match self.stream.read(&mut chunk) {
            Ok(0) => Err("The broker closed the connection".into()),
            Ok(n) => {
                self.pending.extend(&chunk[..n]);
                self.take()
            }
            Err(e) if [ErrorKind::WouldBlock, ErrorKind::TimedOut, ErrorKind::Interrupted].contains(&e.kind()) => Ok(None),
            Err(_) => Err("The connection to the broker broke".into()),
        }
    }

    fn take(&mut self) -> Res<Option<(u8, Vec<u8>)>> {
        let (mut size, mut at) = (0usize, 1);
        loop {
            let Some(b) = self.pending.get(at) else { return Ok(None) };
            size |= ((b & 0x7f) as usize) << (7 * (at - 1));
            at += 1;
            if b & 0x80 == 0 {
                break;
            }
            if at > 4 {
                return Err("The broker sent something odd".into());
            }
        }
        if size > 1 << 20 {
            return Err("The broker sent something odd".into());
        }
        if self.pending.len() < at + size {
            return Ok(None);
        }
        let kind = self.pending[0];
        let body = self.pending[at..at + size].to_vec();
        self.pending.drain(..at + size);
        Ok(Some((kind, body)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn puts_packets_together() {
        // A long message, arriving in pieces, with the start of another.
        let long = "x".repeat(300);
        let mut body = vec![];
        text(&mut body, "a/b");
        body.extend(long.as_bytes());
        let mut bytes = vec![0x31, 0xb1, 0x02];
        bytes.extend(&body);
        bytes.extend([0xd0, 0x00, 0x30]);
        let mut line = Line { stream: Box::new(std::io::Cursor::new(vec![])), pending: vec![] };
        line.pending.extend(&bytes[..200]);
        assert_eq!(line.take(), Ok(None));
        line.pending.extend(&bytes[200..]);
        let (kind, body) = line.take().unwrap().unwrap();
        assert_eq!(message(kind, &body), Some(Message::new("a/b", long, true)));
        assert_eq!(line.take(), Ok(Some((0xd0, vec![]))));
        assert_eq!(line.take(), Ok(None));
        assert_eq!(message(0x30, &[0, 9, 1]), None);
    }
}
