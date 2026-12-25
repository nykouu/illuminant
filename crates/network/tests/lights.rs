//! Runs every protocol against a stand-in on a loopback address of its own,
//! so that the real ports can be used.

use illuminant_client::Rgb;
use illuminant_engine::effect::{Effect, Look, Point};
use illuminant_engine::player::{Part, Show, Stage};
use illuminant_network::{add, areas, Adding, NetLight, Protocol, Session};
use openssl::ssl::{Ssl, SslContext, SslMethod, SslOptions, SslStream};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Calls = Arc<Mutex<Vec<(String, Value)>>>;

/// A small web server that answers with whatever the function returns.
fn serve(address: &str, answer: impl Fn(&str, &str, &Value) -> (u16, Value) + Send + 'static) -> Calls {
    let listener = TcpListener::bind(address).unwrap();
    let calls = Calls::default();
    let log = calls.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            // Hue is first tried with encryption, which this doesn't speak.
            if reader.read_line(&mut line).is_err() || !line.contains("HTTP/") {
                continue;
            }
            let (mut length, mut header) = (0, String::new());
            while reader.read_line(&mut header).is_ok_and(|n| n > 2) {
                if let Some(v) = header.to_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
                header.clear();
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap_or_default();
            let mut words = line.split(' ');
            let (method, path) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
            let (status, text) = answer(method, path, &body);
            log.lock().unwrap().push((format!("{method} {path}"), body));
            let text = text.to_string();
            let _ = write!(&stream, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len());
        }
    });
    calls
}

fn called(calls: &Calls, what: &str) -> Vec<Value> {
    calls.lock().unwrap().iter().filter(|c| c.0 == what).map(|c| c.1.clone()).collect()
}

fn listen(address: &str) -> UdpSocket {
    let s = UdpSocket::bind(address).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
    s
}

fn done(protocol: Protocol, address: &str) -> NetLight {
    match add(protocol, address).unwrap() {
        Adding::Done(l) => NetLight { id: "7".into(), ..l },
        other => panic!("{other:?}"),
    }
}

/// Plays plain red on the light and hands the session to the test.
fn play(light: NetLight, leds: usize, test: impl FnOnce(&mut Session)) {
    let look = Look { palette: [Rgb(255, 0, 0); 3], ..Look::new(Effect::Solid) };
    let stage = Stage::new(Show::new(look));
    let mut session = Session::new(stage.clone(), || {});
    session.set(std::slice::from_ref(&light));
    let end = Instant::now() + Duration::from_secs(8);
    let device = loop {
        let l = session.light(&light.id);
        if let Some(d) = l.device {
            break d;
        }
        assert!(Instant::now() < end, "{:?}", l.problem);
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(device.colors.len(), leds);
    assert!(device.streaming_mode().is_some());
    let points = Arc::new(vec![Point { x: 0.5, y: 0.5 }; leds]);
    stage.update(|s| {
        s.parts.insert(device.id, Part { points, level: 1.0, flash: None, own: vec![] });
    });
    test(&mut session);
    let started = Instant::now();
    session.stop();
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn wled() {
    let info = json!({"name": "Desk", "ver": "0.15.0", "mac": "aabb", "leds": {"count": 600}});
    let calls = serve("127.0.0.21:8080", move |_, path, _| match path {
        "/json/info" => (200, info.clone()),
        _ => (200, json!({"success": true})),
    });
    let udp = listen("127.0.0.21:4048");
    let light = done(Protocol::Wled, " http://127.0.0.21:8080/ ");
    assert_eq!((light.name.as_str(), light.serial.as_str()), ("Desk", "aabb"));
    play(light, 600, |session| {
        let mut b = [0; 2000];
        let n = udp.recv(&mut b).unwrap();
        assert_eq!((n, b[0], &b[10..16]), (1450, 0x40, &[255, 0, 0, 255, 0, 0][..]));
        let n = udp.recv(&mut b).unwrap();
        assert_eq!((n, b[0]), (10 + 360, 0x41));
        // Repeated before WLED would give up on us, although nothing changes.
        let started = Instant::now();
        udp.recv(&mut b).unwrap();
        assert!(started.elapsed() < Duration::from_millis(1500));
        assert!(session.rate(illuminant_network::FIRST_ID + 7).is_some());
    });
    assert_eq!(called(&calls, "POST /json/state"), [json!({"live": false})]);
}

/// All Govee lights share one answer port, so both cases run in one test.
#[test]
fn govee() {
    fn fake(ip: &'static str, sku: &'static str) -> Arc<Mutex<Vec<Value>>> {
        let got: Arc<Mutex<Vec<Value>>> = Arc::default();
        for port in [4001, 4003] {
            let (socket, got) = (UdpSocket::bind((ip, port)).unwrap(), got.clone());
            std::thread::spawn(move || {
                let mut b = [0; 4096];
                while let Ok((n, from)) = socket.recv_from(&mut b) {
                    let v: Value = serde_json::from_slice(&b[..n]).unwrap();
                    let cmd = v["msg"]["cmd"].as_str().unwrap().to_string();
                    let data = match cmd.as_str() {
                        "scan" => json!({"ip": ip, "device": "AA:BB", "sku": sku}),
                        "devStatus" => json!({"onOff": 0, "brightness": 40, "color": {"r": 9, "g": 8, "b": 7}, "colorTemInKelvin": 0}),
                        _ => {
                            got.lock().unwrap().push(v["msg"].clone());
                            continue;
                        }
                    };
                    let text = json!({"msg": {"cmd": cmd, "data": data}}).to_string();
                    socket.send_to(text.as_bytes(), (from.ip(), 4002)).unwrap();
                }
            });
        }
        got
    }
    let got = fake("127.0.0.22", "H9999");
    let light = done(Protocol::Govee, "127.0.0.22");
    assert_eq!((light.name.as_str(), light.serial.as_str()), ("Govee H9999", "AA:BB"));
    play(light, 1, |_| std::thread::sleep(Duration::from_millis(500)));
    std::thread::sleep(Duration::from_millis(100));
    let seen = got.lock().unwrap().clone();
    let find = |cmd: &str| seen.iter().filter(|m| m["cmd"] == cmd).map(|m| m["data"].clone()).collect::<Vec<_>>();
    assert_eq!(find("colorwc")[0]["color"], json!({"r": 255, "g": 0, "b": 0}));
    // Everything goes back to how it was, which was off.
    assert_eq!(find("colorwc").last().unwrap()["color"], json!({"r": 9, "g": 8, "b": 7}));
    assert_eq!(find("brightness").last().unwrap()["value"], 40);
    assert_eq!((find("turn")[0]["value"].clone(), find("turn").last().unwrap()["value"].clone()), (json!(1), json!(0)));
    assert!(find("razer").is_empty());

    let got = fake("127.0.0.23", "H619A");
    play(done(Protocol::Govee, "127.0.0.23"), 20, |_| std::thread::sleep(Duration::from_millis(500)));
    std::thread::sleep(Duration::from_millis(100));
    let razer: Vec<_> = got.lock().unwrap().iter().filter(|m| m["cmd"] == "razer").map(|m| m["data"]["pt"].clone()).collect();
    assert_eq!((&razer[0], razer.last().unwrap()), (&json!("uwABsQEK"), &json!("uwABsQAL")));
    assert!(razer.len() >= 3 && razer[1].as_str().unwrap().len() == 92);
}

#[test]
fn nanoleaf() {
    let pressed = Arc::new(Mutex::new(false));
    let button = pressed.clone();
    let info = json!({"name": "Shapes", "serialNo": "S1", "model": "NL42", "firmwareVersion": "9",
        "state": {"on": {"value": false}, "brightness": {"value": 30}, "colorMode": "effect"},
        "effects": {"select": "Northern Lights"},
        "panelLayout": {"globalOrientation": {"value": 0}, "layout": {"positionData": [
            {"panelId": 0, "x": 0, "y": 0, "shapeType": 12},
            {"panelId": 101, "x": 0, "y": 0, "shapeType": 7},
            {"panelId": 102, "x": 67, "y": 38, "shapeType": 7}]}}});
    let calls = serve("127.0.0.24:16021", move |method, path, _| match (method, path) {
        ("POST", "/api/v1/new") if *button.lock().unwrap() => (200, json!({"auth_token": "tok"})),
        ("POST", _) => (403, Value::Null),
        ("GET", "/api/v1/tok") => (200, info.clone()),
        ("PUT", _) => (204, Value::Null),
        _ => (401, Value::Null),
    });
    let udp = listen("127.0.0.24:60222");
    assert_eq!(add(Protocol::Nanoleaf, "127.0.0.24").unwrap(), Adding::PressButton);
    *pressed.lock().unwrap() = true;
    play(done(Protocol::Nanoleaf, "127.0.0.24"), 2, |_| {
        let mut b = [0; 100];
        let n = udp.recv(&mut b).unwrap();
        assert_eq!(b[..n], [0, 2, 0, 101, 255, 0, 0, 0, 0, 1, 0, 102, 255, 0, 0, 0, 0, 1]);
    });
    assert_eq!(called(&calls, "PUT /api/v1/tok/effects").last().unwrap(), &json!({"select": "Northern Lights"}));
    assert_eq!(called(&calls, "PUT /api/v1/tok/state").last().unwrap(), &json!({"on": {"value": false}}));
}

struct Packets(UdpSocket);
impl Read for Packets {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        self.0.recv(b)
    }
}
impl Write for Packets {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.send(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn hue() {
    let key = "00112233445566778899AABBCCDDEEFF";
    let lamp = |on: bool| json!({"state": {"on": on, "bri": 77, "xy": [0.3, 0.4], "colormode": "xy", "reachable": true}});
    let lights = json!({"4": lamp(true), "5": lamp(false), "6": {"state": {"on": true, "bri": 1}}});
    let area = json!({"type": "Entertainment", "name": "TV", "lights": ["4", "5"], "stream": {"active": true},
        "locations": {"4": [-1.0, 0.0, 0.5], "5": [1.0, 0.0, -0.5]}});
    let groups = json!({"1": {"type": "Room", "name": "Den", "lights": ["4"]}, "2": area});
    let calls = serve("127.0.0.25:8080", move |method, path, body| match (method, path) {
        ("POST", "/api") => {
            assert_eq!(body["generateclientkey"], true);
            (200, json!([{"success": {"username": "me", "clientkey": key}}]))
        }
        ("GET", "/api/0/config") => (200, json!({"name": "Bridge", "bridgeid": "001"})),
        ("GET", "/api/me/lights") => (200, lights.clone()),
        ("GET", "/api/me/groups") => (200, groups.clone()),
        ("GET", "/api/me/groups/2") => (200, groups["2"].clone()),
        ("PUT", _) => (200, json!([{"success": {}}])),
        _ => (200, json!([{"error": {"type": 3, "description": "not available"}}])),
    });
    // The encrypted side of the bridge
    let udp = listen("127.0.0.25:2100");
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let from = udp.peek_from(&mut [0; 2000]).unwrap().1;
        udp.connect(from).unwrap();
        let mut c = SslContext::builder(SslMethod::dtls_server()).unwrap();
        c.set_cipher_list("PSK-AES128-GCM-SHA256").unwrap();
        c.set_options(SslOptions::NO_QUERY_MTU);
        c.set_psk_server_callback(|_, who, secret| {
            assert_eq!(who, Some(&b"me"[..]));
            let key: Vec<u8> = (0..16).map(|i| i * 0x11).collect();
            secret[..16].copy_from_slice(&key);
            Ok(16)
        });
        let mut ssl = Ssl::new(&c.build()).unwrap();
        ssl.set_mtu(1200).unwrap();
        let mut s = SslStream::new(ssl, Packets(udp)).unwrap();
        s.accept().unwrap();
        let mut b = [0; 500];
        while let Ok(n) = s.read(&mut b) {
            if n == 0 || tell.send(b[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let light = done(Protocol::Hue, "127.0.0.25:8080");
    assert_eq!((light.area.as_str(), light.key.as_str()), ("2", key));
    let names: Vec<_> = areas(&light).unwrap().into_iter().map(|a| a.1).collect();
    assert_eq!(names, ["TV", "All Lights (Slow)"]);
    play(light.clone(), 2, |_| {
        let m = told.recv_timeout(Duration::from_secs(4)).unwrap();
        assert_eq!((&m[..9], m.len()), (&b"HueStream"[..], 34));
        assert_eq!(m[16..], [0, 0, 4, 255, 255, 0, 0, 0, 0, 0, 0, 5, 255, 255, 0, 0, 0, 0]);
    });
    let stream: Vec<_> = called(&calls, "PUT /api/me/groups/2").iter().map(|b| b["stream"]["active"].clone()).collect();
    assert_eq!(stream, [true, false]);
    assert_eq!(called(&calls, "PUT /api/me/lights/4/state").last().unwrap()["bri"], 77);
    assert_eq!(called(&calls, "PUT /api/me/lights/5/state").last().unwrap()["on"], false);

    // Without an area: only colour lights, one after the other
    calls.lock().unwrap().clear();
    play(NetLight { area: "lights".into(), ..light }, 2, |_| std::thread::sleep(Duration::from_millis(600)));
    let first = &called(&calls, "PUT /api/me/lights/5/state")[0];
    assert_eq!((&first["on"], &first["bri"]), (&json!(true), &json!(254)));
    assert!(called(&calls, "PUT /api/me/lights/6/state").is_empty());
}

#[test]
fn problems_are_reported() {
    assert_eq!(add(Protocol::Wled, "127.0.0.26").unwrap_err(), "It refused the connection");
    let light = NetLight { id: "9".into(), address: "127.0.0.26".into(), ..Default::default() };
    let mut session = Session::new(Stage::new(Show::new(Look::new(Effect::Solid))), || {});
    session.set(&[light]);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(session.light("9").problem.as_deref(), Some("It refused the connection"));
    assert!(session.devices().is_empty());
    session.set(&[]);
    assert!(session.light("9").problem.is_none());
}
