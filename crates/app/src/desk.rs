//! Draws the devices with their lights, and small pictures of effects.

use crate::state::{Item, Unit};
use gtk::{cairo, gdk, glib};
use illuminant_client::Rgb;
use illuminant_engine::effect::Point;
use illuminant_engine::layout::{Outline, Placement, CANVAS};
use illuminant_engine::media::Source;
use illuminant_engine::player::Show;
use std::f64::consts::TAU;

/// The space a set of devices takes up: centre and half size.
fn bounds(items: &[Item]) -> Option<(f64, f64, f64, f64)> {
    let mut b: Option<(f32, f32, f32, f32)> = None;
    for i in items.iter().flat_map(|i| &i.units).filter(|u| u.placement.placed) {
        let (rx, ry) = i.placement.reach(&i.shape);
        let (x, y) = (i.placement.x, i.placement.y);
        let mine = (x - rx, y - ry, x + rx, y + ry);
        b = Some(b.map_or(mine, |b| (b.0.min(mine.0), b.1.min(mine.1), b.2.max(mine.2), b.3.max(mine.3))));
    }
    b.map(|(x0, y0, x1, y1)| {
        let half = |a: f32, b: f32| ((b - a) / 2.0) as f64;
        (((x0 + x1) / 2.0) as f64, ((y0 + y1) / 2.0) as f64, half(x0, x1), half(y0, y1))
    })
}

/// Fits all devices into a rectangle of the drawing.
pub fn draw_fitted(cr: &cairo::Context, items: &[Item], show: &Show, area: (f64, f64, f64, f64)) {
    let Some((cx, cy, rx, ry)) = bounds(items) else { return };
    let (x, y, w, h) = area;
    let zoom = (w / (rx * 2.0)).min(h / (ry * 2.0)).min(1.6);
    if zoom <= 0.0 {
        return;
    }
    let _ = cr.save();
    cr.translate(x + w / 2.0, y + h / 2.0);
    cr.scale(zoom, zoom);
    cr.translate(-cx, -cy);
    draw(cr, items, show);
    let _ = cr.restore();
}

/// One device on its own, filling the area. Fan columns lie on their side
/// when that makes them larger.
pub fn draw_alone(cr: &cairo::Context, item: &Item, show: &Show, area: (f64, f64, f64, f64)) {
    let mut unit = item.whole();
    unit.placement = Placement::new(item.placement.x, item.placement.y);
    if unit.shape.h > unit.shape.w && area.2 > area.3 * 2.0 {
        unit.placement.rotation = -90.0;
    }
    let item = Item { units: vec![unit], ..item.clone() };
    draw_fitted(cr, &[item], show, area);
}

/// Draws devices in canvas coordinates.
pub fn draw(cr: &cairo::Context, items: &[Item], show: &Show) {
    for item in items {
        let frame = show.frame(item.device.id);
        for unit in item.units.iter().filter(|u| u.placement.placed) {
            draw_unit(cr, unit, item.device.kind == 0, frame.as_deref());
        }
    }
}

fn draw_unit(cr: &cairo::Context, item: &Unit, board: bool, frame: Option<&[Rgb]>) {
    let p = &item.placement;
    let _ = cr.save();
    cr.translate(p.x as f64, p.y as f64);
    cr.rotate((p.rotation as f64).to_radians());
    cr.scale(if p.flipped { -p.size } else { p.size } as f64, p.size as f64);
    cr.set_line_width(1.5);
    for outline in &item.shape.outlines {
        match *outline {
            Outline::Box { x, y, w, h, r } => {
                rounded(cr, (x - w / 2.0) as f64, (y - h / 2.0) as f64, w as f64, h as f64, r as f64);
                let (r, g, b, a) = if board { (0.125, 0.125, 0.145, 0.86) } else { (0.18, 0.18, 0.2, 0.94) };
                cr.set_source_rgba(r, g, b, a);
                let _ = cr.fill_preserve();
            }
            Outline::Ring { x, y, r } => {
                cr.new_sub_path();
                cr.arc(x as f64, y as f64, r as f64, 0.0, TAU);
            }
        }
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.22);
        let _ = cr.stroke();
    }
    if let Some(frame) = frame {
        cr.set_operator(cairo::Operator::Add);
        for (led, i) in item.shape.leds.iter().zip(&item.leds) {
            let c = frame.get(*i).copied().unwrap_or(Rgb::BLACK);
            if c == Rgb::BLACK {
                continue;
            }
            for (reach, alpha) in [(4.2, 0.07), (2.4, 0.2), (1.0, 1.0)] {
                cr.set_source_rgba(c.0 as f64 / 255.0, c.1 as f64 / 255.0, c.2 as f64 / 255.0, alpha);
                cr.arc(led.x as f64, led.y as f64, led.r as f64 * reach, 0.0, TAU);
                let _ = cr.fill();
            }
        }
    }
    let _ = cr.restore();
}

/// Marks where the lights of a unit start, matching the red ones of a flash.
pub fn draw_starts(cr: &cairo::Context, unit: &Unit) {
    for (led, i) in unit.shape.leds.iter().zip(&unit.leds) {
        if unit.starts.contains(i) {
            let (x, y) = unit.placement.on_canvas(led.x, led.y);
            cr.new_sub_path();
            cr.arc(x as f64, y as f64, (led.r * unit.placement.size + 3.0) as f64, 0.0, TAU);
            cr.set_source_rgb(0.93, 0.2, 0.23);
            let _ = cr.stroke();
        }
    }
}

pub fn rounded(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w / 2.0).min(h / 2.0);
    let q = TAU / 4.0;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -q, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, q);
    cr.arc(x + r, y + h - r, r, q, 2.0 * q);
    cr.arc(x + r, y + r, r, 2.0 * q, 3.0 * q);
    cr.close_path();
}

/// The same devices under a different light, for scene pictures.
pub fn relit(show: &Show, source: Source, brightness: f32, lights: bool) -> Show {
    let mut show = Show { source, brightness, lights, ..show.clone() };
    for p in show.parts.values_mut() {
        p.level = 1.0;
        p.flash = None;
        p.own = vec![];
    }
    show
}

/// A small picture of an effect, meant to be stretched smoothly.
pub fn picture(source: &Source, t: f32, w: usize, h: usize) -> gdk::MemoryTexture {
    let moment = source.at_time(t);
    let mut data = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            let p = Point { x: (x as f32 + 0.5) / w as f32, y: (y as f32 + 0.5) / h as f32 };
            let c = moment.at(p);
            data.extend([c.0, c.1, c.2]);
        }
    }
    gdk::MemoryTexture::new(w as i32, h as i32, gdk::MemoryFormat::R8g8b8, &glib::Bytes::from_owned(data), w * 3)
}

/// Paints the effect itself behind the canvas. `to_canvas` maps the drawing
/// to canvas pixels.
pub fn draw_field(cr: &cairo::Context, source: &Source, t: f32, size: (f64, f64), to_canvas: impl Fn(f64, f64) -> (f64, f64), alpha: f64) {
    let moment = source.at_time(t);
    let (w, h) = (64, 48);
    let Ok(mut image) = cairo::ImageSurface::create(cairo::Format::Rgb24, w, h) else { return };
    let stride = image.stride() as usize;
    if let Ok(mut data) = image.data() {
        for y in 0..h as usize {
            for x in 0..w as usize {
                let (cx, cy) = to_canvas((x as f64 + 0.5) / w as f64 * size.0, (y as f64 + 0.5) / h as f64 * size.1);
                let c = moment.at(Point { x: cx as f32 / CANVAS.0, y: cy as f32 / CANVAS.1 });
                let packed = (c.0 as u32) << 16 | (c.1 as u32) << 8 | c.2 as u32;
                data[y * stride + x * 4..][..4].copy_from_slice(&packed.to_ne_bytes());
            }
        }
    }
    let _ = cr.save();
    cr.scale(size.0 / w as f64, size.1 / h as f64);
    let pattern = cairo::SurfacePattern::create(&image);
    pattern.set_filter(cairo::Filter::Bilinear);
    pattern.set_extend(cairo::Extend::Pad);
    let _ = cr.set_source(&pattern);
    let _ = cr.paint_with_alpha(alpha);
    let _ = cr.restore();
}
