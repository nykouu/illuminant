//! What each device looks like and where it sits. Shapes are drawn around
//! their own centre in canvas pixels; placements put them on the canvas.

use crate::effect::Point;
use illuminant_client::{Device, ZoneKind};
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;

/// The SL Infinity driver addresses fans in blocks of 16.
pub const SL_INFINITY_FAN: usize = 16;
pub const SL_INFINITY_PORTS: usize = 4;
pub const SL_INFINITY_FANS_PER_PORT: usize = 4;
/// Size of the layout canvas. Effects run from 0 to 1 across it.
pub const CANVAS: (f32, f32) = (740.0, 560.0);

mod kind {
    pub const MOTHERBOARD: i32 = 0;
    pub const RAM: i32 = 1;
    pub const GPU: i32 = 2;
    pub const KEYBOARD: i32 = 5;
    pub const MOUSE: i32 = 6;
    pub const LIGHT: i32 = 11;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outline {
    /// Centre, size, corner radius.
    Box {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
    },
    Ring {
        x: f32,
        y: f32,
        r: f32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Led {
    pub x: f32,
    pub y: f32,
    pub r: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shape {
    pub w: f32,
    pub h: f32,
    pub outlines: Vec<Outline>,
    /// In the device's own LED order.
    pub leds: Vec<Led>,
}

pub fn is_sl_infinity(d: &Device) -> bool {
    d.name.contains("SL Infinity") && d.zones.len() >= SL_INFINITY_PORTS * 2
}

/// Fans set up on each port of the hub.
pub fn fans(d: &Device) -> [usize; SL_INFINITY_PORTS] {
    std::array::from_fn(|port| {
        let zones = d.zones.iter().skip(port * 2).take(2);
        zones.map(|z| (z.leds as usize).div_ceil(SL_INFINITY_FAN)).max().unwrap_or(0)
    })
}

/// Zone sizes that set up the given number of fans per port.
pub fn fan_zones(fans: [usize; SL_INFINITY_PORTS]) -> Vec<(u32, u32)> {
    let size = |n: usize| (n.min(SL_INFINITY_FANS_PER_PORT) * SL_INFINITY_FAN) as u32;
    (0..SL_INFINITY_PORTS * 2).map(|z| (z as u32, size(fans[z / 2]))).collect()
}

pub fn shape(d: &Device) -> Shape {
    let mut shape = match d.kind {
        _ if is_sl_infinity(d) => fan_hub(d),
        _ if !d.spots.is_empty() => spread(d),
        kind::MOTHERBOARD => boxed(d, 230.0, 264.0, 9.0, true),
        kind::RAM => boxed(d, 18.0, 136.0, 4.0, true),
        kind::GPU => {
            let mut s = boxed(d, 256.0, 52.0, 9.0, false);
            // Lights sit along the lower edge, below the fans.
            s.leds.iter_mut().for_each(|l| l.y = l.y * 0.3 + 17.0);
            s.outlines.extend([-70.0, 0.0, 70.0].map(|x| Outline::Ring { x, y: -4.0, r: 16.0 }));
            s
        }
        kind::MOUSE => {
            let mut s = boxed(d, 54.0, 90.0, 27.0, true);
            if s.leds.len() == 1 {
                s.leds[0] = Led { x: 0.0, y: 18.0, r: 13.0 };
            }
            s
        }
        _ => {
            let zones = d.zones.iter().filter(|z| z.leds > 0);
            let cols = zones.clone().map(|z| z.matrix.as_ref().map_or(z.leds as usize, |m| m.width));
            let rows = zones.map(|z| z.matrix.as_ref().map_or(1, |m| m.height)).sum::<usize>();
            let w = (cols.max().unwrap_or(1) as f32 * 16.0 + 14.0).clamp(46.0, 420.0);
            boxed(d, w, (rows as f32 * 16.0 + 14.0).clamp(30.0, 220.0), 9.0, false)
        }
    };
    // Whatever a device reports, every LED has a place.
    shape.leds.resize(d.colors.len(), Led { x: 0.0, y: 0.0, r: 3.0 });
    shape
}

/// Lights at places of their own, like wall panels or lamps in a room.
fn spread(d: &Device) -> Shape {
    let range = |axis: fn(&(f32, f32)) -> f32| {
        let all = d.spots.iter().map(axis);
        (all.clone().fold(f32::MAX, f32::min), all.fold(f32::MIN, f32::max))
    };
    let ((x0, x1), (y0, y1)) = (range(|s| s.0), range(|s| s.1));
    let size = 34.0;
    let zoom = (260.0 / (x1 - x0).max(1e-3)).min(200.0 / (y1 - y0).max(1e-3));
    // Few lights stay close together instead of filling the space.
    let zoom = zoom.min(d.spots.len() as f32 * 40.0 / (x1 - x0).max(y1 - y0).max(1e-3));
    let place = |s: &(f32, f32)| ((s.0 - (x0 + x1) / 2.0) * zoom, (s.1 - (y0 + y1) / 2.0) * zoom);
    Shape {
        w: (x1 - x0) * zoom + size,
        h: (y1 - y0) * zoom + size,
        outlines: d.spots.iter().map(place).map(|(x, y)| Outline::Box { x, y, w: size - 2.0, h: size - 2.0, r: 9.0 }).collect(),
        leds: d.spots.iter().map(place).map(|(x, y)| Led { x, y, r: 6.0 }).collect(),
    }
}

/// A box with one row (or column) of lights for each zone.
fn boxed(d: &Device, w: f32, h: f32, r: f32, upright: bool) -> Shape {
    let used: Vec<_> = d.zones.iter().filter(|z| z.leds > 0).collect();
    let mut leds = Vec::new();
    for (i, z) in used.iter().enumerate() {
        let n = z.leds as usize;
        let lane = (i as f32 + 0.5) / used.len() as f32;
        let (iw, ih) = (w - 12.0, h - 12.0);
        let long = if upright { ih } else { iw };
        let size = (long / n as f32 * 0.32).clamp(1.5, 4.0);
        let place = |u: f32, v: f32, r: f32| Led { x: (u - 0.5) * iw, y: (v - 0.5) * ih, r };
        let mut zone: Vec<Led> = (0..n)
            .map(|k| {
                let along = (k as f32 + 0.5) / n as f32;
                if upright {
                    place(lane, along, size)
                } else {
                    place(along, lane, size)
                }
            })
            .collect();
        if let (ZoneKind::Matrix, Some(m)) = (z.kind, &z.matrix) {
            let r = (iw / m.width as f32).min(ih / m.height as f32) * 0.3;
            for (cell, led) in m.cells.iter().enumerate() {
                if let Some(l) = led.and_then(|l| zone.get_mut(l as usize)) {
                    let u = ((cell % m.width) as f32 + 0.5) / m.width as f32;
                    let v = ((cell / m.width) as f32 + 0.5) / m.height as f32;
                    *l = place(u, (i as f32 + v) / used.len() as f32, r.clamp(1.5, 6.0));
                }
            }
        }
        leds.extend(zone);
    }
    Shape { w: w + 6.0, h: h + 6.0, outlines: vec![Outline::Box { x: 0.0, y: 0.0, w, h, r }], leds }
}

const FAN: f32 = 116.0;

fn fan_outline(x: f32, y: f32) -> [Outline; 2] {
    [Outline::Box { x, y, w: 110.0, h: 110.0, r: 14.0 }, Outline::Ring { x, y, r: 34.0 }]
}

/// Centre of a fan when the whole hub is drawn in one.
fn ring_center(fans: &[usize; SL_INFINITY_PORTS], port: usize, fan: usize) -> (f32, f32) {
    let cols = fans.iter().filter(|n| **n > 0).count().max(1);
    let col = fans[..port].iter().filter(|n| **n > 0).count();
    let count = fans[port].max(1);
    ((col as f32 - (cols - 1) as f32 / 2.0) * FAN, (fan as f32 - (count - 1) as f32 / 2.0) * FAN)
}

/// One column of fans for each port in use. Each port is two zones, one for
/// the fan centres and one for the edges.
///
/// Which LED sits at which angle is a guess until it is checked on real
/// hardware with `illuminant-cli walk`.
fn fan_hub(d: &Device) -> Shape {
    let fans = fans(d);
    let used: Vec<usize> = (0..SL_INFINITY_PORTS).filter(|p| fans[*p] > 0).collect();
    let cols = used.len().max(1);
    let rows = fans.into_iter().max().unwrap_or(0).max(1);
    let mut outlines = Vec::new();
    if used.is_empty() {
        outlines.extend(fan_outline(0.0, 0.0));
    }
    for port in &used {
        for fan in 0..fans[*port] {
            let (x, y) = ring_center(&fans, *port, fan);
            outlines.extend(fan_outline(x, y));
        }
    }
    let mut leds = Vec::new();
    for (zi, z) in d.zones.iter().enumerate() {
        let (radius, r) = if zi % 2 == 0 { (20.0, 2.7) } else { (47.0, 3.4) };
        for led in 0..z.leds as usize {
            let (x, y) = ring_center(&fans, (zi / 2).min(SL_INFINITY_PORTS - 1), led / SL_INFINITY_FAN);
            let angle = (led % SL_INFINITY_FAN) as f32 / SL_INFINITY_FAN as f32 * TAU;
            leds.push(Led { x: x + radius * angle.sin(), y: y - radius * angle.cos(), r });
        }
    }
    Shape { w: FAN * cols as f32, h: FAN * rows as f32, outlines, leds }
}

/// Where a device sits on the canvas.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    pub x: f32,
    pub y: f32,
    /// 1 is the shape's own size.
    pub size: f32,
    /// Degrees, clockwise.
    pub rotation: f32,
    /// Devices taken off the canvas show the colour of its middle.
    pub placed: bool,
    /// Mirrored left to right, for lights that run the other way round.
    #[serde(default)]
    pub flipped: bool,
}

impl Placement {
    pub fn new(x: f32, y: f32) -> Placement {
        Placement { x, y, size: 1.0, rotation: 0.0, placed: true, flipped: false }
    }

    /// Moves a point from the shape onto the canvas.
    pub fn on_canvas(&self, x: f32, y: f32) -> (f32, f32) {
        let (sin, cos) = self.rotation.to_radians().sin_cos();
        let x = if self.flipped { -x } else { x };
        (self.x + (x * cos - y * sin) * self.size, self.y + (x * sin + y * cos) * self.size)
    }

    pub fn contains(&self, shape: &Shape, x: f32, y: f32) -> bool {
        let (dx, dy) = (x - self.x, y - self.y);
        let (sin, cos) = self.rotation.to_radians().sin_cos();
        let (lx, ly) = ((dx * cos + dy * sin) / self.size, (dy * cos - dx * sin) / self.size);
        lx.abs() <= shape.w / 2.0 + 4.0 && ly.abs() <= shape.h / 2.0 + 4.0
    }

    /// Half the width and height of the space it takes up.
    pub fn reach(&self, shape: &Shape) -> (f32, f32) {
        let (sin, cos) = self.rotation.to_radians().sin_cos();
        let (w, h) = (shape.w * self.size / 2.0, shape.h * self.size / 2.0);
        (w * cos.abs() + h * sin.abs(), w * sin.abs() + h * cos.abs())
    }

    /// LED positions for the effects.
    pub fn points(&self, shape: &Shape) -> Vec<Point> {
        let to_point = |l: &Led| {
            let (x, y) = if self.placed { self.on_canvas(l.x, l.y) } else { (CANVAS.0 / 2.0, CANVAS.1 / 2.0) };
            Point { x: x / CANVAS.0, y: y / CANVAS.1 }
        };
        shape.leds.iter().map(to_point).collect()
    }
}

/// A part of a device that can be placed on its own: one fan of a hub, or
/// one lighting zone of anything else.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    /// Stays the same as long as the device is set up the same way.
    pub key: String,
    pub name: String,
    /// Indexes into the device's LEDs, matching the shape's.
    pub leds: Vec<usize>,
    /// The first light of each ring or strip.
    pub starts: Vec<usize>,
    pub shape: Shape,
    /// Its centre within the whole device's shape.
    pub home: (f32, f32),
}

impl Piece {
    /// Where the piece is while the device is still in one.
    pub fn at_home(&self, whole: &Placement) -> Placement {
        let (x, y) = whole.on_canvas(self.home.0, self.home.1);
        Placement { x, y, ..*whole }
    }
}

/// First light of every zone, and of every ring for a fan hub.
pub fn starts(d: &Device) -> Vec<usize> {
    let mut first = 0;
    let mut out = Vec::new();
    for z in &d.zones {
        let step = if is_sl_infinity(d) { SL_INFINITY_FAN } else { usize::MAX };
        out.extend((first..first + z.leds as usize).step_by(step));
        first += z.leds as usize;
    }
    out
}

/// Empty when there is nothing to separate.
pub fn pieces(d: &Device, whole: &Shape) -> Vec<Piece> {
    let mut first = 0;
    let ranges: Vec<_> = d
        .zones
        .iter()
        .map(|z| {
            let range = first..first + z.leds as usize;
            first = range.end;
            range
        })
        .collect();
    let mut out = Vec::new();
    if is_sl_infinity(d) {
        let fans = fans(d);
        let several = fans.iter().filter(|n| **n > 0).count() > 1;
        for (port, count) in fans.into_iter().enumerate() {
            for fan in 0..count {
                let (mut leds, mut starts) = (Vec::new(), Vec::new());
                for zone in &ranges[port * 2..port * 2 + 2] {
                    let ring = zone.clone().skip(fan * SL_INFINITY_FAN).take(SL_INFINITY_FAN);
                    starts.extend(ring.clone().next());
                    leds.extend(ring);
                }
                let center = ring_center(&fans, port, fan);
                let shape =
                    Shape { w: FAN, h: FAN, outlines: fan_outline(0.0, 0.0).to_vec(), leds: leds.iter().map(|i| shift(whole.leds[*i], center)).collect() };
                let name = match several {
                    true => format!("Port {}, Fan {}", port + 1, fan + 1),
                    false => format!("Fan {}", fan + 1),
                };
                out.push(Piece { key: format!("fan-{port}-{fan}"), name, leds, starts, shape, home: center });
            }
        }
    } else {
        for (i, (z, range)) in d.zones.iter().zip(ranges).enumerate().filter(|(_, (z, _))| z.leds > 0) {
            let part = Device { kind: -1, zones: vec![z.clone()], colors: d.colors[range.clone()].to_vec(), ..d.clone() };
            let n = range.len() as f32;
            let sum = whole.leds[range.clone()].iter().fold((0.0, 0.0), |s, l| (s.0 + l.x, s.1 + l.y));
            out.push(Piece {
                key: format!("zone-{i}"),
                name: if z.name.is_empty() { format!("Zone {}", i + 1) } else { z.name.clone() },
                starts: vec![range.start],
                leds: range.collect(),
                shape: shape(&part),
                home: (sum.0 / n, sum.1 / n),
            });
        }
    }
    if out.len() < 2 {
        vec![]
    } else {
        out
    }
}

fn shift(l: Led, center: (f32, f32)) -> Led {
    Led { x: l.x - center.0, y: l.y - center.1, ..l }
}

/// A sensible starting layout: the inside of a PC on the left, fans beside
/// it, and whatever sits on the desk around them.
pub fn arrange(devices: &[Device], shapes: &[Shape]) -> Vec<Placement> {
    let (mut boards, mut sticks, mut cards, mut hubs, mut mice, mut room, mut others) = (0., 0., 0., 0., 0., 0., 0.);
    let next = |n: &mut f32| std::mem::replace(n, *n + 1.0);
    let has_board = devices.iter().any(|d| d.kind == kind::MOTHERBOARD);
    devices
        .iter()
        .zip(shapes)
        .map(|(d, s)| {
            // Lamps and strips in the room go along the top, behind the desk.
            let in_room = d.kind == kind::LIGHT || d.vendor == "WLED";
            let mut p = match d.kind {
                _ if in_room => {
                    let n = next(&mut room);
                    Placement::new(125.0 + (n % 3.0) * 240.0, 52.0 + (n / 3.0).floor() * 330.0)
                }
                _ if is_sl_infinity(d) => Placement::new(438.0 + s.w / 2.0 + next(&mut hubs) * 40.0, 250.0),
                kind::MOTHERBOARD => {
                    let n = next(&mut boards);
                    Placement::new(235.0 + n * 30.0, 235.0 + n * 30.0)
                }
                kind::RAM => Placement::new(if has_board { 262.0 } else { 200.0 } + next(&mut sticks) * 24.0, 186.0),
                kind::GPU => Placement::new(262.0, 322.0 + next(&mut cards) * 60.0),
                kind::MOUSE => Placement::new(676.0, 430.0 - next(&mut mice) * 100.0),
                kind::KEYBOARD => Placement::new(400.0, 500.0),
                _ => {
                    let n = next(&mut others);
                    Placement::new(180.0 + (n % 3.0) * 190.0, 510.0 - (n / 3.0).floor() * 45.0)
                }
            };
            // Shrink and nudge until it fits on the canvas.
            p.size = (300.0 / s.w).min(470.0 / s.h).min(1.0);
            if in_room {
                p.size = (220.0 / s.w).min(92.0 / s.h).min(1.0);
            }
            if d.kind == kind::KEYBOARD {
                p.size = (420.0 / s.w).min(1.0);
            }
            let (rx, ry) = p.reach(s);
            p.x = p.x.min(CANVAS.0 - rx - 6.0).max(rx + 6.0);
            p.y = p.y.min(CANVAS.1 - ry - 6.0).max(ry + 6.0);
            p
        })
        .collect()
}

/// Names for settings that survive a restart. The server's IDs and USB paths
/// change, so this uses name and serial, and counts devices that share both.
pub fn keys(devices: &[Device]) -> Vec<String> {
    let base = |d: &Device| format!("{}|{}", d.name, d.serial);
    numbered(devices.iter().map(base).collect(), true)
}

/// Names to show people.
pub fn titles(devices: &[Device]) -> Vec<String> {
    let base = |d: &Device| match d.name.as_str() {
        "ENE DRAM" => "Memory".to_string(),
        name => name.to_string(),
    };
    numbered(devices.iter().map(base).collect(), false)
}

fn numbered(names: Vec<String>, always: bool) -> Vec<String> {
    (0..names.len())
        .map(|i| {
            let same = |range: &[String]| range.iter().filter(|n| **n == names[i]).count();
            match (always, same(&names), same(&names[..=i])) {
                (true, _, nth) => format!("{}|{nth}", names[i]),
                (false, 1, _) => names[i].clone(),
                (false, _, nth) => format!("{} {nth}", names[i]),
            }
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use illuminant_client::{Matrix, Rgb, Zone};

    pub(crate) fn device(kind: i32, name: &str, zones: Vec<(u32, Option<Matrix>)>) -> Device {
        let total: u32 = zones.iter().map(|z| z.0).sum();
        let zone = |(leds, matrix): (u32, Option<Matrix>)| Zone {
            name: String::new(),
            kind: if matrix.is_some() { ZoneKind::Matrix } else { ZoneKind::Linear },
            leds_min: 0,
            leds_max: 96,
            leds,
            matrix,
        };
        Device {
            spots: vec![],
            id: 0,
            kind,
            name: name.into(),
            vendor: String::new(),
            description: String::new(),
            version: String::new(),
            serial: String::new(),
            location: String::new(),
            active_mode: 0,
            modes: vec![],
            zones: zones.into_iter().map(zone).collect(),
            led_names: vec![],
            colors: vec![Rgb::BLACK; total as usize],
        }
    }

    fn hub(fans: [usize; 4]) -> Device {
        device(3, "Lian Li Uni Hub - SL Infinity", fan_zones(fans).iter().map(|z| (z.1, None)).collect())
    }

    #[test]
    fn every_led_starts_on_the_canvas() {
        let grid = Matrix { width: 2, height: 2, cells: vec![Some(0), None, Some(2), Some(1)] };
        let mut devices = vec![
            device(0, "Board", vec![(3, None), (0, None), (120, None)]),
            device(5, "Keys", vec![(3, Some(grid)), (4, None)]),
            device(2, "Card", vec![(12, None)]),
            device(6, "Mouse", vec![(1, None)]),
            device(4, "Empty", vec![(0, None)]),
        ];
        devices.extend((0..4).map(|_| device(1, "ENE DRAM", vec![(10, None)])));
        for fans in [[0; 4], [3, 0, 0, 0], [0, 2, 0, 1], [4; 4]] {
            devices.push(hub(fans));
        }
        let shapes: Vec<_> = devices.iter().map(shape).collect();
        for ((d, s), p) in devices.iter().zip(&shapes).zip(arrange(&devices, &shapes)) {
            let points = p.points(s);
            assert_eq!(points.len(), d.colors.len(), "{}", d.name);
            assert!(points.iter().all(|p| (0.0..=1.0).contains(&p.x) && (0.0..=1.0).contains(&p.y)), "{}", d.name);
        }
    }

    #[test]
    fn fan_counts_round_trip() {
        for fans_in in [[0; 4], [3, 0, 0, 0], [0, 2, 0, 1], [4; 4]] {
            assert_eq!(fans(&hub(fans_in)), fans_in);
        }
    }

    #[test]
    fn pieces_cover_every_led_once_and_start_in_place() {
        let board = device(0, "Board", vec![(3, None), (0, None), (60, None)]);
        let mut place = Placement::new(300.0, 200.0);
        (place.size, place.rotation, place.flipped) = (0.7, 30.0, true);
        for (d, count) in [(hub([3, 0, 2, 0]), 5), (board, 2), (hub([1, 0, 0, 0]), 0)] {
            let whole = shape(&d);
            let pieces = pieces(&d, &whole);
            assert_eq!(pieces.len(), count);
            if count == 0 {
                continue;
            }
            let mut seen: Vec<usize> = pieces.iter().flat_map(|p| p.leds.clone()).collect();
            seen.sort_unstable();
            assert_eq!(seen, (0..d.colors.len()).collect::<Vec<_>>());
            for p in &pieces {
                assert_eq!(p.leds.len(), p.shape.leds.len());
                assert!(p.starts.iter().all(|s| p.leds.contains(s)));
            }
            if is_sl_infinity(&d) {
                // Separating fans must not move any light.
                let together = place.points(&whole);
                for p in &pieces {
                    for (i, point) in p.leds.iter().zip(p.at_home(&place).points(&p.shape)) {
                        assert!((point.x - together[*i].x).abs() + (point.y - together[*i].y).abs() < 1e-4);
                    }
                }
                assert_eq!(starts(&d).len(), 10);
            }
        }
    }

    #[test]
    fn matching_devices_get_their_own_names() {
        let devices = [device(1, "ENE DRAM", vec![]), device(6, "Mouse", vec![]), device(1, "ENE DRAM", vec![])];
        assert_eq!(titles(&devices), ["Memory 1", "Mouse", "Memory 2"]);
        assert_eq!(keys(&devices), ["ENE DRAM||1", "Mouse||1", "ENE DRAM||2"]);
    }

    #[test]
    fn hit_test_follows_rotation() {
        let s = shape(&device(1, "ENE DRAM", vec![(10, None)]));
        let mut p = Placement::new(100.0, 100.0);
        assert!(p.contains(&s, 100.0, 160.0) && !p.contains(&s, 160.0, 100.0));
        p.rotation = 90.0;
        assert!(!p.contains(&s, 100.0, 160.0) && p.contains(&s, 160.0, 100.0));
    }
}
