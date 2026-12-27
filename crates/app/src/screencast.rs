//! Looks at the screen through video streams of PipeWire. GNOME and KDE ask the
//! user which screen first. Gamescope, which runs Steam's Game Mode, offers one
//! stream to everybody.

use crate::screencopy::SIZE;
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app::{AppSink, AppSinkCallbacks};
use gtk::gio::prelude::*;
use gtk::{gio, glib};
use illuminant_engine::media::Picture;
use std::cell::Cell;
use std::os::fd::{AsRawFd, OwnedFd};

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const CAST: &str = "org.freedesktop.portal.ScreenCast";

/// A running stream. Ends when dropped.
pub struct Stream {
    /// Where the desktop is told that it's over.
    session: Option<(gio::DBusConnection, String)>,
    pipeline: Option<gst::Element>,
    _watch: Option<gst::bus::BusWatchGuard>,
    _closed: Option<gio::SignalSubscription>,
    _remote: Option<OwnedFd>,
    /// For the next time, so that the desktop doesn't have to ask again.
    pub token: String,
}

impl Drop for Stream {
    fn drop(&mut self) {
        // Off the main thread too, together with the connection it uses.
        let (pipeline, remote) = (self.pipeline.take(), self._remote.take());
        std::thread::spawn(move || {
            if let Some(p) = pipeline {
                let _ = p.set_state(gst::State::Null);
            }
            drop(remote);
        });
        let Some((bus, session)) = self.session.take() else { return };
        let close = bus.call_future(Some(PORTAL), &session, "org.freedesktop.portal.Session", "Close", None, None, gio::DBusCallFlags::NONE, 2000);
        glib::spawn_future_local(async move {
            let _ = close.await;
        });
    }
}

fn unique() -> String {
    thread_local!(static LAST: Cell<u32> = const { Cell::new(0) });
    format!("illuminant{}_{}", std::process::id(), LAST.replace(LAST.get() + 1))
}

/// Calls a method that answers with a signal later. The error is `None` when
/// the user only closed the question.
async fn ask(
    bus: &gio::DBusConnection,
    method: &str,
    args: impl FnOnce(glib::Variant) -> glib::Variant,
    options: &[(&str, glib::Variant)],
) -> Result<glib::VariantDict, Option<String>> {
    let handle = unique();
    let sender = bus.unique_name().unwrap_or_default().trim_start_matches(':').replace('.', "_");
    let path = format!("{PATH}/request/{sender}/{handle}");
    let (tell, told) = async_channel::bounded(1);
    // Before calling, so that no answer is too quick.
    let _signal = bus.subscribe_to_signal(
        Some(PORTAL),
        Some("org.freedesktop.portal.Request"),
        Some("Response"),
        Some(&path),
        None,
        gio::DBusSignalFlags::NONE,
        move |s| {
            let _ = tell.try_send(s.parameters.clone());
        },
    );
    let dict = glib::VariantDict::new(None);
    options.iter().for_each(|(k, v)| dict.insert_value(k, v));
    dict.insert("handle_token", &handle);
    let call = bus.call_future(Some(PORTAL), PATH, CAST, method, Some(&args(dict.end())), None, gio::DBusCallFlags::NONE, -1);
    call.await.map_err(|e| {
        eprintln!("{method}: {}", e.message());
        Some("The desktop can’t share its screen".to_string())
    })?;
    let answer = told.recv().await.map_err(|e| Some(e.to_string()))?;
    match answer.child_value(0).get::<u32>() {
        Some(0) => Ok(glib::VariantDict::new(Some(&answer.child_value(1)))),
        Some(1) => Err(None),
        _ => Err(Some("The desktop didn’t share the screen".into())),
    }
}

/// Starts watching. With a token from last time the desktop usually doesn't
/// ask. `ended` is called if the stream stops by itself.
pub async fn watch(token: &str, show: impl Fn(Picture) + Send + Sync + 'static, ended: impl Fn() + Clone + 'static) -> Result<Stream, Option<String>> {
    let text = |e: glib::Error| Some(e.message().to_string());
    ready()?;
    let bus = gio::bus_get_future(gio::BusType::Session).await.map_err(text)?;
    let made = ask(&bus, "CreateSession", |o| glib::Variant::tuple_from_iter([o]), &[("session_handle_token", unique().to_variant())]).await?;
    let session = made.lookup::<String>("session_handle").ok().flatten().ok_or(Some("The desktop can’t share its screen".to_string()))?;
    let mut stream = Stream { session: Some((bus.clone(), session.clone())), pipeline: None, _watch: None, _closed: None, _remote: None, token: String::new() };
    let object = || glib::variant::ObjectPath::try_from(session.clone()).map(|p| p.to_variant()).map_err(|e| Some(e.to_string()));
    let (one, two) = (object()?, object()?);

    // Monitors only, without the pointer, and remembered until taken back.
    let mut options = vec![("types", 1u32.to_variant()), ("multiple", false.to_variant()), ("persist_mode", 2u32.to_variant())];
    if !token.is_empty() {
        options.push(("restore_token", token.to_variant()));
    }
    ask(&bus, "SelectSources", |o| glib::Variant::tuple_from_iter([one, o]), &options).await?;
    let started = ask(&bus, "Start", |o| glib::Variant::tuple_from_iter([two, "".to_variant(), o]), &[]).await?;
    stream.token = started.lookup::<String>("restore_token").ok().flatten().unwrap_or_default();
    let streams = started.lookup_value("streams", None).filter(|s| s.n_children() > 0).ok_or(Some("No screen was shared".to_string()))?;
    let node = streams.child_value(0).child_value(0).get::<u32>().ok_or(Some("No screen was shared".to_string()))?;

    let what = glib::Variant::tuple_from_iter([object()?, glib::VariantDict::new(None).end()]);
    let reply = bus
        .call_with_unix_fd_list_future(
            Some(PORTAL),
            PATH,
            CAST,
            "OpenPipeWireRemote",
            Some(&what),
            None,
            gio::DBusCallFlags::NONE,
            5000,
            None::<&gio::UnixFDList>,
        )
        .await
        .map_err(text)?;
    let remote = reply.1.and_then(|l| l.get(0).ok()).ok_or(Some("PipeWire doesn’t answer".to_string()))?;

    // Every frame counts: desktops only send one when something changed, so the
    // last before a still picture must not get lost to a limit.
    // Quickly to something small, then properly to the final size.
    let (w, h) = SIZE;
    let line = format!(
        "pipewiresrc fd={} path={node} do-timestamp=true \
         ! videoscale method=nearest-neighbour ! video/x-raw,width=384,height=288 ! videoscale ! video/x-raw,width={w},height={h} \
         ! videoconvert ! video/x-raw,format=RGB ! appsink name=out sync=false max-buffers=1 drop=true",
        remote.as_raw_fd()
    );
    stream._remote = Some(remote);
    stream._closed = Some(bus.subscribe_to_signal(
        Some(PORTAL),
        Some("org.freedesktop.portal.Session"),
        Some("Closed"),
        Some(&session),
        None,
        gio::DBusSignalFlags::NONE,
        {
            let ended = ended.clone();
            move |_| ended()
        },
    ));
    play(&mut stream, &line, show, ended).await?;
    Ok(stream)
}

fn ready() -> Result<(), Option<String>> {
    gst::init().map_err(|e| Some(e.message().to_string()))?;
    if gst::ElementFactory::find("pipewiresrc").is_none() {
        return Err(Some("GStreamer’s PipeWire plugin isn’t installed".into()));
    }
    Ok(())
}

/// Starts a pipeline whose sink is called "out" and gets small pictures.
async fn play(stream: &mut Stream, line: &str, show: impl Fn(Picture) + Send + Sync + 'static, ended: impl Fn() + 'static) -> Result<(), Option<String>> {
    let (w, h) = SIZE;
    let pipeline = gst::parse::launch(line).map_err(|e| Some(e.message().to_string()))?;
    let sink = pipeline.downcast_ref::<gst::Bin>().and_then(|b| b.by_name("out")).and_then(|e| e.downcast::<AppSink>().ok());
    let take = move |sink: &AppSink| {
        let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
        if let Some(map) = sample.buffer().and_then(|b| b.map_readable().ok()) {
            // Rows of 48 pixels need no padding.
            if map.len() == w * h * 3 {
                show(Picture { w, h, rgb: map.to_vec() });
            } else if map.len() == w * h * 3 / 2 {
                show(from_nv12(&map, w, h));
            }
        }
        Ok(gst::FlowSuccess::Ok)
    };
    sink.ok_or(Some("no sink".to_string()))?.set_callbacks(AppSinkCallbacks::builder().new_sample(take).build());
    let messages = pipeline.bus().ok_or(Some("no bus".to_string()))?;
    stream._watch = messages
        .add_watch_local(move |_, m| {
            if let gst::MessageView::Error(e) = m.view() {
                eprintln!("The screen's video stream stopped: {}", e.error().message());
            }
            if matches!(m.view(), gst::MessageView::Error(_) | gst::MessageView::Eos(_)) {
                ended();
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        })
        .ok();
    stream.pipeline = Some(pipeline.clone());
    // This waits for the desktop, which can take seconds.
    let play = gio::spawn_blocking(move || pipeline.set_state(gst::State::Playing).is_ok());
    if !play.await.unwrap_or(false) {
        return Err(Some("The video stream didn’t start".into()));
    }
    Ok(())
}

/// Brightness for each pixel, then color for every two by two, as gamescope
/// sends it (BT.601). GStreamer would take it for something else, since
/// PipeWire doesn't pass that on.
fn from_nv12(data: &[u8], w: usize, h: usize) -> Picture {
    let mut p = Picture::black(w, h);
    for (i, out) in p.rgb.as_chunks_mut::<3>().0.iter_mut().enumerate() {
        let c = w * h + i / w / 2 * w + i % w / 2 * 2;
        let y = 1.164 * (data[i] as f32 - 16.0);
        let (u, v) = (data[c] as f32 - 128.0, data[c + 1] as f32 - 128.0);
        *out = [y + 1.596 * v, y - 0.392 * u - 0.813 * v, y + 2.017 * u].map(|c| c.round() as u8);
    }
    p
}

/// Starts watching what gamescope shows.
pub async fn watch_gamescope(show: impl Fn(Picture) + Send + Sync + 'static, ended: impl Fn() + 'static) -> Result<Stream, Option<String>> {
    ready()?;
    // Without looking first, PipeWire may hand over another source: a camera.
    let node = gio::spawn_blocking(gamescope_node).await.ok().flatten().ok_or(Some("Waiting for Game Mode’s picture".to_string()))?;
    let (w, h) = SIZE;
    // Steam's recording and Remote Play use the same stream, and whoever comes
    // first decides on its size and format for all. So this takes the size as
    // it is, and the format that Steam is likely to want.
    let line = format!(
        "pipewiresrc target-object={node} do-timestamp=true stream-properties=\"props,node.dont-reconnect=true,node.dont-fallback=true\" \
         ! video/x-raw,format={{NV12,BGRx}} ! videoscale method=nearest-neighbour ! video/x-raw,width=384,height=288 ! videoscale ! video/x-raw,width={w},height={h} \
         ! videoconvert ! video/x-raw,format={{NV12,RGB}} ! appsink name=out sync=false max-buffers=1 drop=true"
    );
    let mut stream = Stream { session: None, pipeline: None, _watch: None, _closed: None, _remote: None, token: String::new() };
    play(&mut stream, &line, show, ended).await?;
    Ok(stream)
}

/// The number of gamescope's stream, if there is one.
fn gamescope_node() -> Option<String> {
    let provider = gst::DeviceProviderFactory::by_name("pipewiredeviceprovider")?;
    provider.start().ok()?;
    let found = provider.devices().iter().find_map(|d| {
        let p = d.properties()?;
        let text = |key: &str| p.value(key).ok().and_then(|v| v.transform::<String>().ok()).and_then(|v| v.get::<String>().ok());
        (text("node.name")? == "gamescope" && text("media.class")? == "Video/Source").then(|| text("object.serial"))?
    });
    provider.stop();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_gamescope_sends() {
        // Red on the left, gray on the right
        let (w, h) = (4, 2);
        let data = [81, 81, 126, 126, 81, 81, 126, 126, 90, 240, 128, 128];
        let p = from_nv12(&data, w, h);
        assert!(p.rgb[0] > 250 && p.rgb[1] < 4 && p.rgb[2] < 4, "{:?}", p.rgb);
        assert_eq!(p.rgb[9..12], [128, 128, 128]);
        assert_eq!(p.rgb[..12], p.rgb[12..]);
    }
}
