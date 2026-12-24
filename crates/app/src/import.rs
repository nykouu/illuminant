//! Turns videos and pictures into tiny films. A light only ever shows one
//! blurred spot of the picture, so 48 by 36 pixels are plenty.

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app::AppSink;
use gtk::{gdk, prelude::*};
use illuminant_engine::layout::CANVAS;
use illuminant_engine::media::Film;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

const W: usize = 48;
const H: usize = 36;
const FPS: usize = 24;
/// Longer videos are cut here, about 22 MB.
pub const MAX_SECONDS: usize = 180;

/// Shrinks a picture to the film's size, cutting off what doesn't fit the
/// canvas' proportions.
fn shrink(rgb: &[u8], w: usize, h: usize, stride: usize, out: &mut Vec<u8>) {
    let aspect = CANVAS.0 / CANVAS.1;
    let (cw, ch) = if w as f32 > h as f32 * aspect { (h as f32 * aspect, h as f32) } else { (w as f32, w as f32 / aspect) };
    let (x0, y0) = ((w as f32 - cw) / 2.0, (h as f32 - ch) / 2.0);
    let span = |i: usize, n: usize, start: f32, len: f32, max: usize| {
        let a = ((start + len * i as f32 / n as f32) as usize).min(max - 1);
        let b = ((start + len * (i + 1) as f32 / n as f32) as usize).clamp(a + 1, max);
        a..b
    };
    for y in 0..H {
        for x in 0..W {
            let (mut sum, mut n) = ([0u32; 3], 0);
            for sy in span(y, H, y0, ch, h) {
                for sx in span(x, W, x0, cw, w) {
                    let p = &rgb[sy * stride + sx * 3..][..3];
                    (0..3).for_each(|c| sum[c] += p[c] as u32);
                    n += 1;
                }
            }
            out.extend(sum.map(|s| (s / n) as u8));
        }
    }
}

/// The film, and whether the video was cut short.
pub fn media(path: &Path) -> Result<(Film, bool), String> {
    // Animated formats go through the video path, still pictures through GTK.
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    if ["png", "jpg", "jpeg", "tif", "tiff", "bmp", "svg", "avif", "heic", "jxl"].contains(&ext.as_str()) {
        return still(path);
    }
    // GStreamer can get stuck on GIFs.
    if let (true, Some(done)) = (ext == "gif", with_ffmpeg(path)) {
        return Ok(done);
    }
    let first = match with_gstreamer(path) {
        Ok(done) => return Ok(done),
        Err(e) => e,
    };
    with_ffmpeg(path).or_else(|| still(path).ok()).ok_or(first)
}

fn still(path: &Path) -> Result<(Film, bool), String> {
    let texture = gdk::Texture::from_filename(path).map_err(|e| e.message().to_string())?;
    let mut loader = gdk::TextureDownloader::new(&texture);
    loader.set_format(gdk::MemoryFormat::R8g8b8);
    let (bytes, stride) = loader.download_bytes();
    let mut out = Vec::new();
    shrink(&bytes, texture.width() as usize, texture.height() as usize, stride, &mut out);
    Ok((Film::new(W, H, FPS as f32, out).ok_or("The picture is empty")?, false))
}

fn with_gstreamer(path: &Path) -> Result<(Film, bool), String> {
    gst::init().map_err(|e| e.to_string())?;
    let uri = gtk::gio::File::for_path(path).uri();
    // Phones store upright videos lying down, with a note to turn them.
    let turn = if gst::ElementFactory::find("videoflip").is_some() { "! videoflip video-direction=auto" } else { "" };
    let line = format!(
        "uridecodebin name=src expose-all-streams=false caps=video/x-raw ! videorate ! videoconvert ! videoscale \
         ! video/x-raw,format=RGB,width=[1,256],height=[1,256],pixel-aspect-ratio=1/1,framerate={FPS}/1 {turn} \
         ! appsink name=out sync=false max-buffers=8"
    );
    let pipeline = gst::parse::launch(&line).map_err(|e| e.message().to_string())?;
    let bin = pipeline.downcast_ref::<gst::Bin>().ok_or("no pipeline")?;
    bin.by_name("src").ok_or("no source")?.set_property("uri", uri.as_str());
    let sink = bin.by_name("out").and_then(|e| e.downcast::<AppSink>().ok()).ok_or("no sink")?;
    let result = (|| {
        let bus = pipeline.bus().ok_or("no bus")?;
        let failure = || {
            bus.pop_filtered(&[gst::MessageType::Error]).and_then(|m| match m.view() {
                gst::MessageView::Error(e) => Some(e.error().message().to_string()),
                _ => None,
            })
        };
        pipeline.set_state(gst::State::Playing).map_err(|e| failure().unwrap_or(e.to_string()))?;
        let mut out = Vec::new();
        let mut quiet = 0;
        loop {
            if out.len() >= MAX_SECONDS * FPS * W * H * 3 {
                return Ok((out, true));
            }
            let Some(sample) = sink.try_pull_sample(gst::ClockTime::from_seconds(1)) else {
                if let Some(e) = failure() {
                    return Err(e);
                }
                if sink.is_eos() {
                    return Ok((out, false));
                }
                quiet += 1;
                if quiet > 8 {
                    return Err("The video stopped loading".to_string());
                }
                continue;
            };
            quiet = 0;
            let caps = sample.caps().and_then(|c| c.structure(0)).ok_or("no format")?;
            let get = |name| caps.get::<i32>(name).map(|v| v as usize).map_err(|e| e.to_string());
            let (w, h) = (get("width")?, get("height")?);
            let map = sample.buffer().ok_or("no picture")?.map_readable().map_err(|e| e.to_string())?;
            let stride = (w * 3).next_multiple_of(4);
            if w == 0 || h == 0 || map.len() < stride * (h - 1) + w * 3 {
                return Err("Unexpected picture size".to_string());
            }
            shrink(&map, w, h, stride, &mut out);
        }
    })();
    let _ = pipeline.set_state(gst::State::Null);
    let (frames, cut) = result?;
    Ok((Film::new(W, H, FPS as f32, frames).ok_or("There is no picture in this file")?, cut))
}

/// Knows more formats on systems with few GStreamer plugins.
fn with_ffmpeg(path: &Path) -> Option<(Film, bool)> {
    let filter = format!("fps={FPS},scale={W}:{H}:force_original_aspect_ratio=increase:flags=area,crop={W}:{H}");
    let mut child = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path.canonicalize().ok()?)
        .args(["-an", "-vf", &filter, "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let limit = MAX_SECONDS * FPS * W * H * 3;
    let mut out = Vec::new();
    let read = child.stdout.take()?.take(limit as u64).read_to_end(&mut out);
    let _ = child.kill();
    let _ = child.wait();
    read.ok()?;
    let cut = out.len() >= limit;
    Some((Film::new(W, H, FPS as f32, out)?, cut))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrinking_crops_to_the_middle() {
        // Twice as wide as the canvas: red edges, blue middle.
        let (w, h) = (296, 112);
        let mut rgb = vec![];
        for _ in 0..h {
            for x in 0..w {
                rgb.extend(if (74..222).contains(&x) { [0, 0, 255] } else { [255, 0, 0] });
            }
        }
        let mut out = vec![];
        shrink(&rgb, w, h, w * 3, &mut out);
        assert_eq!(out.len(), W * H * 3);
        assert!(out.chunks(3).all(|p| p == [0, 0, 255]));
        out.clear();
        shrink(&[9, 8, 7], 1, 1, 3, &mut out);
        assert!(out.chunks(3).all(|p| p == [9, 8, 7]) && out.len() == W * H * 3);
    }

    /// Give it files: `MEDIA=a.mp4:b.gif cargo test -- --ignored converts`
    #[test]
    #[ignore = "needs media files"]
    fn converts_files() {
        for path in std::env::split_paths(&std::env::var_os("MEDIA").unwrap()) {
            let started = std::time::Instant::now();
            let show = |r: Result<(Film, bool), String>| r.map(|(f, cut)| (f.len(), f.seconds(), cut));
            println!("{path:?}: {:?} in {:?}", show(media(&path)), started.elapsed());
            println!("   ffmpeg: {:?}", with_ffmpeg(&path).map(|f| f.0.len()));
        }
    }
}
