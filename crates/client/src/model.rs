//! Device descriptions as sent by the server, and the reader that parses them.

use std::fmt;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub const BLACK: Rgb = Rgb(0, 0, 0);
    pub const WHITE: Rgb = Rgb(255, 255, 255);
    /// OpenRGB packs colours as 0x00BBGGRR.
    pub fn to_wire(self) -> u32 {
        self.0 as u32 | (self.1 as u32) << 8 | (self.2 as u32) << 16
    }
    pub fn from_wire(v: u32) -> Self {
        Rgb(v as u8, (v >> 8) as u8, (v >> 16) as u8)
    }
}

pub const COLOR_MODE_PER_LED: u32 = 1;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mode {
    pub name: String,
    pub flags: u32,
    pub speed_min: u32,
    pub speed_max: u32,
    pub brightness_min: u32,
    pub brightness_max: u32,
    pub colors_min: u32,
    pub colors_max: u32,
    pub speed: u32,
    pub brightness: u32,
    pub direction: u32,
    pub color_mode: u32,
    pub colors: Vec<Rgb>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoneKind {
    Single,
    Linear,
    Matrix,
    Other(i32),
}

/// Grid of LED indexes local to a zone; `None` marks an empty cell.
#[derive(Clone, Debug, PartialEq)]
pub struct Matrix {
    pub width: usize,
    pub height: usize,
    pub cells: Vec<Option<u32>>,
}

#[derive(Clone, Debug)]
pub struct Zone {
    pub name: String,
    pub kind: ZoneKind,
    pub leds_min: u32,
    pub leds_max: u32,
    pub leds: u32,
    pub matrix: Option<Matrix>,
}

impl Zone {
    pub fn resizable(&self) -> bool {
        self.leds_min != self.leds_max
    }
}

#[derive(Clone, Debug)]
pub struct Device {
    /// Stable for as long as the server keeps the device, unlike a list index.
    pub id: u32,
    pub kind: i32,
    pub name: String,
    pub vendor: String,
    pub description: String,
    pub version: String,
    pub serial: String,
    pub location: String,
    pub active_mode: usize,
    pub modes: Vec<Mode>,
    pub zones: Vec<Zone>,
    pub led_names: Vec<String>,
    pub colors: Vec<Rgb>,
    /// Where the LEDs are relative to each other, if the device knows. Never
    /// set by OpenRGB.
    pub spots: Vec<(f32, f32)>,
}

impl Device {
    /// The mode that takes streamed per-LED colours. Same preference order as
    /// the server's SetCustomMode, except that "Static" is never accepted:
    /// on some hardware it writes to the device's memory.
    pub fn streaming_mode(&self) -> Option<usize> {
        ["Direct", "Custom"].iter().find_map(|want| self.modes.iter().position(|m| m.name == *want && m.color_mode == COLOR_MODE_PER_LED))
    }

    pub fn kind_name(&self) -> &'static str {
        const NAMES: [&str; 20] = [
            "Motherboard",
            "Memory",
            "Graphics card",
            "Cooler",
            "LED strip",
            "Keyboard",
            "Mouse",
            "Mouse mat",
            "Headset",
            "Headset stand",
            "Gamepad",
            "Light",
            "Speaker",
            "Virtual",
            "Storage",
            "Case",
            "Microphone",
            "Accessory",
            "Keypad",
            "Laptop",
        ];
        NAMES.get(self.kind as usize).copied().unwrap_or("Device")
    }
}

#[derive(Debug)]
pub struct ParseError(pub &'static str);

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "unexpected data from OpenRGB while reading {}", self.0)
    }
}
impl std::error::Error for ParseError {}

type Res<T> = Result<T, ParseError>;

/// Bounds-checked little-endian reader. A malformed packet is an error, never a panic.
pub struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Reader { buf, pos: 0 }
    }
    pub fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }
    fn take(&mut self, n: usize, what: &'static str) -> Res<&'a [u8]> {
        if self.remaining() < n {
            return Err(ParseError(what));
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    pub fn u16(&mut self, what: &'static str) -> Res<u16> {
        Ok(u16::from_le_bytes(self.take(2, what)?.try_into().unwrap()))
    }
    pub fn u32(&mut self, what: &'static str) -> Res<u32> {
        Ok(u32::from_le_bytes(self.take(4, what)?.try_into().unwrap()))
    }
    fn i32(&mut self, what: &'static str) -> Res<i32> {
        Ok(self.u32(what)? as i32)
    }
    fn text(&mut self, len: usize, what: &'static str) -> Res<String> {
        let raw = self.take(len, what)?;
        let end = raw.iter().position(|b| *b == 0).unwrap_or(raw.len());
        Ok(String::from_utf8_lossy(&raw[..end]).into_owned())
    }
    fn string(&mut self, what: &'static str) -> Res<String> {
        let len = self.u16(what)? as usize;
        self.text(len, what)
    }
    fn colors(&mut self, what: &'static str) -> Res<Vec<Rgb>> {
        let n = self.u16(what)? as usize;
        (0..n).map(|_| self.u32(what).map(Rgb::from_wire)).collect()
    }

    fn mode(&mut self) -> Res<Mode> {
        const W: &str = "a lighting mode";
        Ok(Mode {
            name: self.string(W)?,
            flags: self.u32(W)?,
            speed_min: self.u32(W)?,
            speed_max: self.u32(W)?,
            brightness_min: self.u32(W)?,
            brightness_max: self.u32(W)?,
            colors_min: self.u32(W)?,
            colors_max: self.u32(W)?,
            speed: self.u32(W)?,
            brightness: self.u32(W)?,
            direction: self.u32(W)?,
            color_mode: self.u32(W)?,
            colors: self.colors(W)?,
        })
    }

    fn matrix(&mut self) -> Res<Option<Matrix>> {
        const W: &str = "a zone's LED grid";
        let len = self.u16(W)? as usize;
        if len == 0 {
            return Ok(None);
        }
        let mut r = Reader::new(self.take(len, W)?);
        let (height, width) = (r.u32(W)? as usize, r.u32(W)? as usize);
        let cells = height.checked_mul(width).ok_or(ParseError(W))?;
        if cells.checked_mul(4) != Some(r.remaining()) {
            return Err(ParseError(W));
        }
        let cells = (0..cells).map(|_| r.u32(W).map(|v| (v != u32::MAX).then_some(v))).collect::<Res<_>>()?;
        Ok((width > 0 && height > 0).then_some(Matrix { width, height, cells }))
    }

    fn zone(&mut self) -> Res<Zone> {
        const W: &str = "a lighting zone";
        let name = self.string(W)?;
        let kind = match self.i32(W)? {
            0 => ZoneKind::Single,
            1 => ZoneKind::Linear,
            2 => ZoneKind::Matrix,
            other => ZoneKind::Other(other),
        };
        let (leds_min, leds_max, leds) = (self.u32(W)?, self.u32(W)?, self.u32(W)?);
        let matrix = self.matrix()?;
        for _ in 0..self.u16(W)? {
            // Segments: name, type, start, count, grid, flags. Not used yet.
            self.string(W)?;
            self.take(12, W)?;
            self.matrix()?;
            self.u32(W)?;
        }
        self.u32(W)?; // flags
        self.i32(W)?; // per-zone active mode
        for _ in 0..self.u16(W)? {
            self.mode()?;
        }
        let display = self.string(W)?;
        let name = if display.is_empty() { name } else { display };
        Ok(Zone { name, kind, leds_min, leds_max, leds, matrix })
    }

    pub fn device(&mut self, id: u32) -> Res<Device> {
        const W: &str = "a device";
        self.u32(W)?; // total size
        let kind = self.i32(W)?;
        let name = self.string(W)?;
        let vendor = self.string(W)?;
        let description = self.string(W)?;
        let version = self.string(W)?;
        let serial = self.string(W)?;
        let location = self.string(W)?;
        let mode_count = self.u16(W)?;
        let active_mode = self.i32(W)?.max(0) as usize;
        let modes = (0..mode_count).map(|_| self.mode()).collect::<Res<_>>()?;
        let zone_count = self.u16(W)?;
        let zones = (0..zone_count).map(|_| self.zone()).collect::<Res<_>>()?;
        let led_count = self.u16(W)?;
        let led_names = (0..led_count).map(|_| self.string(W)).collect::<Res<_>>()?;
        let colors = self.colors(W)?;
        for _ in 0..self.u16(W)? {
            self.string(W)?; // alternative LED names
        }
        self.u32(W)?; // flags
        let display = self.string(W)?;
        let name = if display.is_empty() { name } else { display };
        Ok(Device { id, kind, name, vendor, description, version, serial, location, active_mode, modes, zones, led_names, colors, spots: vec![] })
    }
}

/// Packet body for UpdateMode.
pub(crate) fn encode_mode(index: usize, m: &Mode) -> Vec<u8> {
    let mut b = vec![0; 4];
    b.extend((index as i32).to_le_bytes());
    b.extend((m.name.len() as u16 + 1).to_le_bytes());
    b.extend(m.name.as_bytes());
    b.push(0);
    for v in
        [m.flags, m.speed_min, m.speed_max, m.brightness_min, m.brightness_max, m.colors_min, m.colors_max, m.speed, m.brightness, m.direction, m.color_mode]
    {
        b.extend(v.to_le_bytes());
    }
    push_colors(&mut b, &m.colors);
    finish(b)
}

/// Packet body for UpdateLEDs.
pub(crate) fn encode_leds(colors: &[Rgb]) -> Vec<u8> {
    let mut b = Vec::with_capacity(6 + colors.len() * 4);
    b.extend([0; 4]);
    push_colors(&mut b, colors);
    finish(b)
}

fn push_colors(b: &mut Vec<u8>, colors: &[Rgb]) {
    b.extend((colors.len() as u16).to_le_bytes());
    for c in colors {
        b.extend(c.to_wire().to_le_bytes());
    }
}

/// Fills in the leading size field, which counts itself.
fn finish(mut b: Vec<u8>) -> Vec<u8> {
    let size = b.len() as u32;
    b[..4].copy_from_slice(&size.to_le_bytes());
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_use_bgr_order_on_the_wire() {
        assert_eq!(Rgb(1, 2, 3).to_wire(), 0x030201);
        assert_eq!(Rgb::from_wire(0x030201), Rgb(1, 2, 3));
    }

    #[test]
    fn leds_packet_counts_its_own_size() {
        let b = encode_leds(&[Rgb(255, 0, 0), Rgb(0, 0, 255)]);
        assert_eq!(b, [14, 0, 0, 0, 2, 0, 255, 0, 0, 0, 0, 0, 255, 0]);
    }

    #[test]
    fn mode_survives_a_round_trip() {
        let m = Mode { name: "Breathing".into(), speed: 3, brightness: 4, color_mode: 2, colors: vec![Rgb(9, 8, 7)], ..Default::default() };
        let b = encode_mode(5, &m);
        let mut r = Reader::new(&b);
        assert_eq!(r.u32("size").unwrap() as usize, b.len());
        assert_eq!(r.u32("index").unwrap(), 5);
        assert_eq!(r.mode().unwrap(), m);
        assert_eq!(r.remaining(), 0);
    }

    #[test]
    fn truncated_device_is_an_error() {
        for n in 0..40 {
            assert!(Reader::new(&vec![1; n]).device(0).is_err());
        }
    }
}
