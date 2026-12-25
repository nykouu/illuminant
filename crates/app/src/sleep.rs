//! Follows the computer to sleep. Memory and some other devices stay powered
//! then and would keep showing their last colours.

use crate::state::State;
use gtk::{gio, glib};
use std::os::fd::OwnedFd;
use std::rc::Rc;

const NAME: &str = "org.freedesktop.login1";
const PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";

pub fn follow(state: &Rc<State>) {
    let state = Rc::downgrade(state);
    glib::spawn_future_local(async move {
        // Systems without one of these just don't tell.
        let Ok(bus) = gio::bus_get_future(gio::BusType::System).await else { return };
        let (tell, told) = async_channel::unbounded::<bool>();
        let _signal = bus.subscribe_to_signal(Some(NAME), Some(MANAGER), Some("PrepareForSleep"), Some(PATH), None, gio::DBusSignalFlags::NONE, move |s| {
            if let Some((sleeping,)) = s.parameters.get::<(bool,)>() {
                let _ = tell.try_send(sleeping);
            }
        });
        let mut lock = delay(&bus).await;
        while let Ok(sleeping) = told.recv().await {
            let Some(state) = state.upgrade() else { return };
            if sleeping {
                state.sleep().await;
                lock = None; // Now it may.
            } else {
                state.wake();
                if lock.is_none() {
                    lock = delay(&bus).await;
                }
            }
        }
    });
}

/// Makes the system wait a moment before it sleeps, until this is dropped.
async fn delay(bus: &gio::DBusConnection) -> Option<OwnedFd> {
    use gio::prelude::*;
    let what = ("sleep", "Illuminant", "Turning the lights off", "delay").to_variant();
    let reply =
        bus.call_with_unix_fd_list_future(Some(NAME), PATH, MANAGER, "Inhibit", Some(&what), None, gio::DBusCallFlags::NONE, 5000, None::<&gio::UnixFDList>);
    match reply.await {
        Ok((_, Some(files))) => files.get(0).ok(),
        Ok(_) => None,
        Err(e) => {
            eprintln!("The lights may stay on during sleep: {e}");
            None
        }
    }
}
