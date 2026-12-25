//! Hears what the computer plays, for the music effects.

use crate::state::{Change, State};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app::AppSink;
use gtk::glib;
use illuminant_engine::music::{Ear, Heard, Sound, RATE};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// After this long without a sound it asks again what the speakers are: the
/// user may have switched to others.
const SILENCE: Duration = Duration::from_secs(8);

#[derive(Default)]
pub struct Listening {
    pub heard: Arc<Heard>,
    stop: RefCell<Option<Arc<AtomicBool>>>,
    pub problem: RefCell<Option<String>>,
}

impl Listening {
    /// Starts or stops listening. Called whenever the light changes.
    pub fn follow(&self, state: &Rc<State>, wanted: bool) {
        if !wanted {
            if let Some(s) = self.stop.take() {
                s.store(true, Relaxed);
                self.problem.take();
            }
            return;
        }
        if self.stop.borrow().is_some() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        self.stop.replace(Some(stop.clone()));
        let heard = self.heard.clone();
        let (tell, told) = async_channel::unbounded::<Option<String>>();
        let s = stop.clone();
        std::thread::spawn(move || {
            let mut said = None;
            while !s.load(Relaxed) {
                let result = listen(&heard, &s, || {
                    if said.take().is_some() {
                        let _ = tell.try_send(None);
                    }
                });
                heard.set(Sound::default());
                let Err(e) = result else { continue };
                if said.as_ref() != Some(&e) {
                    eprintln!("Couldn't listen: {e}");
                    let _ = tell.try_send(Some(e.clone()));
                    said = Some(e);
                }
                let again = Instant::now() + Duration::from_secs(5);
                while Instant::now() < again && !s.load(Relaxed) {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        });
        let st = Rc::downgrade(state);
        glib::spawn_future_local(async move {
            while let Ok(problem) = told.recv().await {
                let Some(st) = st.upgrade() else { return };
                if st.listener.stop.borrow().as_ref().is_some_and(|x| Arc::ptr_eq(x, &stop)) {
                    st.listener.problem.replace(problem);
                    st.tell(Change::Light);
                }
            }
        });
    }
}

/// Until told to stop, or it was silent for a while.
fn listen(heard: &Heard, stop: &AtomicBool, mut works: impl FnMut()) -> Result<(), String> {
    gst::init().map_err(|e| e.to_string())?;
    if gst::ElementFactory::find("pulsesrc").is_none() {
        return Err("GStreamer’s PulseAudio plugin isn’t installed".into());
    }
    // PipeWire answers here too. The monitor is what goes to the speakers.
    let line = format!(
        "pulsesrc device=@DEFAULT_MONITOR@ client-name=Illuminant buffer-time=60000 latency-time=10000 ! audioconvert ! audioresample \
         ! audio/x-raw,format=F32LE,rate={RATE},channels=1 ! appsink name=out sync=false max-buffers=20 drop=true"
    );
    let pipeline = gst::parse::launch(&line).map_err(|e| e.message().to_string())?;
    let sink = pipeline.downcast_ref::<gst::Bin>().and_then(|b| b.by_name("out")).and_then(|e| e.downcast::<AppSink>().ok()).ok_or("no sink")?;
    let result = (|| {
        let refused = || "The sound system doesn’t answer".to_string();
        pipeline.set_state(gst::State::Playing).map_err(|_| refused())?;
        let bus = pipeline.bus().ok_or("no bus")?;
        let mut ear = Ear::default();
        let mut loud = Instant::now();
        while !stop.load(Relaxed) && loud.elapsed() < SILENCE {
            if bus.pop_filtered(&[gst::MessageType::Error, gst::MessageType::Eos]).is_some() {
                return Err(refused());
            }
            let Some(sample) = sink.try_pull_sample(gst::ClockTime::from_mseconds(200)) else { continue };
            let Some(map) = sample.buffer().and_then(|b| b.map_readable().ok()) else { continue };
            works();
            let samples = map.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c));
            let mut any = false;
            let sound = ear.hear(samples.inspect(|s| any |= s.abs() > 0.0005));
            if any {
                loud = Instant::now();
            }
            if let Some(s) = sound {
                heard.set(s);
            }
        }
        Ok(())
    })();
    let _ = pipeline.set_state(gst::State::Null);
    result
}
