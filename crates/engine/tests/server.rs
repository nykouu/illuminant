//! Needs a running OpenRGB server whose devices may be changed:
//! ILLUMINANT_SERVER=127.0.0.1:6742 cargo test -p illuminant-engine -- --ignored

use illuminant_client::{Client, Rgb, DEFAULT_ADDR};
use illuminant_engine::effect::{Effect, Look, Point};
use illuminant_engine::player::{Part, Show, Stage};
use illuminant_engine::session::{Session, Status};
use std::sync::Arc;
use std::time::Duration;

#[test]
#[ignore]
fn lights_change_and_come_back() {
    let addr = std::env::var("ILLUMINANT_SERVER").unwrap_or(DEFAULT_ADDR.into());
    let look = || {
        let client = Client::connect(&addr, "test").unwrap();
        let devices = client.devices().unwrap();
        devices.into_iter().filter(|d| d.streaming_mode().is_some() && !d.colors.is_empty()).collect::<Vec<_>>()
    };
    // Something recognisable to come back to.
    let client = Client::connect(&addr, "test").unwrap();
    for d in look() {
        client.set_custom_mode(d.id).unwrap();
        client.frames(d.id).send(&vec![Rgb(1, 200, 3); d.colors.len()], Duration::from_secs(1)).unwrap();
    }
    std::thread::sleep(Duration::from_millis(500));
    let before = look();
    assert!(!before.is_empty());

    let palette = [Rgb(250, 0, 0); 3];
    let stage = Stage::new(Show::new(Look { palette, ..Look::new(Effect::Solid) }));
    let mut session = Session::start(&addr, stage.clone(), || {});
    for d in &before {
        let points = Arc::new(vec![Point { x: 0.5, y: 0.5 }; d.colors.len()]);
        stage.update(|s| {
            s.parts.insert(d.id, Part { points, level: 1.0, flash: None, own: vec![] });
        });
    }
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(session.status(), Status::Online);
    for d in look() {
        assert!(d.colors.iter().all(|c| *c == Rgb(250, 0, 0)), "{} did not change", d.name);
    }

    // Dark by the time it says so, and staying that way until it wakes up.
    session.sleep().recv_timeout(Duration::from_secs(5)).unwrap();
    for _ in 0..2 {
        for d in look() {
            assert!(d.colors.iter().all(|c| *c == Rgb::BLACK), "{} stayed on", d.name);
        }
        std::thread::sleep(Duration::from_secs(4));
    }
    session.wake();
    std::thread::sleep(Duration::from_secs(1));
    for d in look() {
        assert!(d.colors.iter().all(|c| *c == Rgb(250, 0, 0)), "{} did not wake up", d.name);
    }
    session.stop();
    std::thread::sleep(Duration::from_millis(500));
    for (d, old) in look().iter().zip(&before) {
        assert_eq!((d.active_mode, &d.colors), (old.active_mode, &old.colors), "{} did not come back", d.name);
    }
}
