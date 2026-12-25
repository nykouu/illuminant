//! Looks at the screen the way GNOME and KDE allow it: the desktop asks the
//! user which one, and then sends a video stream through PipeWire.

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
    bus: gio::DBusConnection,
    session: String,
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
        let close = self.bus.call_future(Some(PORTAL), &self.session, "org.freedesktop.portal.Session", "Close", None, None, gio::DBusCallFlags::NONE, 2000);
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
    gst::init().map_err(text)?;
    if gst::ElementFactory::find("pipewiresrc").is_none() {
        return Err(Some("GStreamer’s PipeWire plugin isn’t installed".into()));
    }
    let bus = gio::bus_get_future(gio::BusType::Session).await.map_err(text)?;
    let made = ask(&bus, "CreateSession", |o| glib::Variant::tuple_from_iter([o]), &[("session_handle_token", unique().to_variant())]).await?;
    let session = made.lookup::<String>("session_handle").ok().flatten().ok_or(Some("The desktop can’t share its screen".to_string()))?;
    let mut stream = Stream { bus: bus.clone(), session: session.clone(), pipeline: None, _watch: None, _closed: None, _remote: None, token: String::new() };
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
    let pipeline = gst::parse::launch(&line).map_err(text)?;
    let sink = pipeline.downcast_ref::<gst::Bin>().and_then(|b| b.by_name("out")).and_then(|e| e.downcast::<AppSink>().ok());
    let take = move |sink: &AppSink| {
        let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
        if let Some(map) = sample.buffer().and_then(|b| b.map_readable().ok()) {
            // Rows of 48 pixels need no padding.
            if map.len() == w * h * 3 {
                show(Picture { w, h, rgb: map.to_vec() });
            }
        }
        Ok(gst::FlowSuccess::Ok)
    };
    sink.ok_or(Some("no sink".to_string()))?.set_callbacks(AppSinkCallbacks::builder().new_sample(take).build());
    let over = ended.clone();
    let messages = pipeline.bus().ok_or(Some("no bus".to_string()))?;
    stream._watch = messages
        .add_watch_local(move |_, m| {
            if let gst::MessageView::Error(e) = m.view() {
                eprintln!("The screen's video stream stopped: {}", e.error().message());
            }
            if matches!(m.view(), gst::MessageView::Error(_) | gst::MessageView::Eos(_)) {
                over();
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        })
        .ok();
    stream._closed = Some(bus.subscribe_to_signal(
        Some(PORTAL),
        Some("org.freedesktop.portal.Session"),
        Some("Closed"),
        Some(&session),
        None,
        gio::DBusSignalFlags::NONE,
        move |_| ended(),
    ));
    stream.pipeline = Some(pipeline.clone());
    stream._remote = Some(remote);
    // This waits for the desktop, which can take seconds.
    let play = gio::spawn_blocking(move || pipeline.set_state(gst::State::Playing).is_ok());
    if !play.await.unwrap_or(false) {
        return Err(Some("The video stream didn’t start".into()));
    }
    Ok(stream)
}
