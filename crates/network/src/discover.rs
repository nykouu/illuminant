//! Finds lights on the local network.

use crate::{govee, Protocol};
use mdns_sd::{ServiceDaemon, ServiceEvent};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub protocol: Protocol,
    pub address: String,
    pub name: String,
}

const SERVICES: [(&str, Protocol); 3] =
    [("_wled._tcp.local.", Protocol::Wled), ("_nanoleafapi._tcp.local.", Protocol::Nanoleaf), ("_hue._tcp.local.", Protocol::Hue)];

/// Looks until `stop` is set. The same light can be reported several times.
pub fn discover(stop: Arc<AtomicBool>, found: impl Fn(Found) + Send + Clone + 'static) {
    let (halt, tell) = (stop.clone(), found.clone());
    std::thread::spawn(move || {
        while !halt.load(Relaxed) {
            if let Err(e) = govee::scan(Duration::from_secs(2), &tell) {
                eprintln!("Couldn't look for Govee lights: {e}");
            }
            // Leaves the port free for lights that are being added.
            std::thread::sleep(Duration::from_secs(1));
        }
    });
    std::thread::spawn(move || {
        let daemon = match ServiceDaemon::new() {
            Ok(d) => d,
            Err(e) => return eprintln!("Couldn't look for lights: {e}"),
        };
        let searches: Vec<_> = SERVICES.iter().filter_map(|(name, p)| Some((daemon.browse(name).ok()?, *name, *p))).collect();
        while !stop.load(Relaxed) {
            for (events, service, protocol) in &searches {
                while let Ok(event) = events.try_recv() {
                    let ServiceEvent::ServiceResolved(info) = event else { continue };
                    let Some(ip) = info.get_addresses_v4().into_iter().next() else { continue };
                    // The usual ports are left out to keep addresses short.
                    let port = info.get_port();
                    let usual = matches!((protocol, port), (Protocol::Wled, 80) | (Protocol::Nanoleaf, 16021) | (Protocol::Hue, 80 | 443));
                    let address = if usual { ip.to_string() } else { format!("{ip}:{port}") };
                    let name = info.get_fullname().trim_end_matches(service).trim_end_matches('.').replace("\\", "");
                    found(Found { protocol: *protocol, address, name });
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = daemon.shutdown();
    });
}
