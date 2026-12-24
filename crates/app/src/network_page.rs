//! Finding, adding and looking after lights on the network.

use crate::state::{Change, State};
use adw::prelude::*;
use gtk::{gio, glib};
use illuminant_engine::settings::{NetLight, Protocol};
use illuminant_network::{self as network, Adding, Found};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration;

const PROTOCOLS: [(Protocol, &str); 4] =
    [(Protocol::Wled, "WLED"), (Protocol::Govee, "Govee"), (Protocol::Nanoleaf, "Nanoleaf"), (Protocol::Hue, "Philips Hue")];

fn brand(p: Protocol) -> &'static str {
    PROTOCOLS.iter().find(|x| x.0 == p).map_or("", |x| x.1)
}

/// Network lights on the Devices page: the way to add them, and those that
/// can't be reached. The others are in the list with everything else.
pub fn section(state: &Rc<State>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title("Network Lights").description("WLED, Govee, Nanoleaf and Philips Hue").build();
    let button = gtk::Button::builder().label("Add Lights…").valign(gtk::Align::Center).build();
    group.set_header_suffix(Some(&button));
    let st = state.clone();
    button.connect_clicked(move |b| add(&st, b));

    let rows: RefCell<Vec<adw::ActionRow>> = RefCell::default();
    let (st, list) = (state.clone(), group.clone());
    let update = move || {
        rows.borrow_mut().drain(..).for_each(|r| list.remove(&r));
        for light in &st.settings().network {
            if st.items().iter().any(|i| i.device.id == network::device_id(light)) {
                continue;
            }
            let problem = st.net_problem(&light.id);
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&light.name))
                .subtitle(glib::markup_escape_text(problem.as_deref().unwrap_or("Connecting…")))
                .build();
            row.add_prefix(&gtk::Image::from_icon_name(if problem.is_some() { "network-offline-symbolic" } else { "network-wired-symbolic" }));
            let remove = gtk::Button::builder().label("Remove").valign(gtk::Align::Center).build();
            row.add_suffix(&remove);
            let (st, light) = (st.clone(), light.clone());
            remove.connect_clicked(move |b| ask_remove(&st, b, &light, || {}));
            list.add(&row);
            rows.borrow_mut().push(row);
        }
    };
    update();
    state.on_change(move |c| {
        if c == Change::Devices {
            update();
        }
    });
    group
}

pub fn ask_remove(state: &Rc<State>, parent: &impl IsA<gtk::Widget>, light: &NetLight, done: impl Fn() + 'static) {
    let dialog = adw::AlertDialog::builder()
        .heading(format!("Remove “{}”?", light.name))
        .body("The lights go back to what they showed before. You can add them again at any time.")
        .close_response("cancel")
        .default_response("cancel")
        .build();
    dialog.add_responses(&[("cancel", "_Cancel"), ("remove", "_Remove")]);
    dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
    let (st, id) = (state.clone(), light.id.clone());
    dialog.connect_response(Some("remove"), move |_, _| {
        // First leaves the page of the light, which is about to go.
        done();
        st.change_network(|all| all.retain(|l| l.id != id));
    });
    dialog.present(Some(parent));
}

/// Settings of a connected light, for its page.
pub fn settings(state: &Rc<State>, light: &NetLight, leave: impl Fn() + Clone + 'static) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title("Connection").build();
    let address = adw::ActionRow::builder().title("Address").subtitle(&light.address).subtitle_selectable(true).css_classes(["property"]).build();
    group.add(&address);

    if light.protocol == Protocol::Govee {
        let now = if light.leds > 0 { Some(light.leds) } else { network::known_segments(light) }.unwrap_or(1);
        let row = adw::SpinRow::with_range(1.0, 255.0, 1.0);
        row.set_title("Segments");
        row.set_subtitle("Parts that can have their own color. Try 1 if nothing changes.");
        row.set_value(now as f64);
        let (st, id) = (state.clone(), light.id.clone());
        let waiting: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
        row.connect_value_notify(move |r| {
            if let Some(old) = waiting.borrow_mut().take() {
                old.remove();
            }
            let (st, id, n, done) = (st.clone(), id.clone(), r.value() as u32, waiting.clone());
            let source = glib::timeout_add_local_once(Duration::from_millis(700), move || {
                done.borrow_mut().take();
                st.change_network(|all| all.iter_mut().filter(|l| l.id == id).for_each(|l| l.leds = n));
            });
            *waiting.borrow_mut() = Some(source);
        });
        group.add(&row);
    }

    if light.protocol == Protocol::Hue {
        let row = adw::ComboRow::builder().title("Entertainment Area").subtitle("Set up in the Hue app").sensitive(false).build();
        group.add(&row);
        let (st, light) = (state.clone(), light.clone());
        glib::spawn_future_local(async move {
            let ask = light.clone();
            let Ok(Ok(areas)) = gio::spawn_blocking(move || network::areas(&ask)).await else { return };
            let names: Vec<&str> = areas.iter().map(|a| a.1.as_str()).collect();
            row.set_model(Some(&gtk::StringList::new(&names)));
            row.set_selected(areas.iter().position(|a| a.0 == light.area).map_or(gtk::INVALID_LIST_POSITION, |i| i as u32));
            row.set_sensitive(true);
            row.connect_selected_notify(move |r| {
                let Some((area, _)) = areas.get(r.selected() as usize).cloned() else { return };
                st.change_network(|all| all.iter_mut().filter(|l| l.id == light.id).for_each(|l| l.area = area.clone()));
            });
        });
    }

    let remove = gtk::Button::builder().label("Remove…").valign(gtk::Align::Center).build();
    let row = adw::ActionRow::builder().title("Remove From Illuminant").build();
    row.add_suffix(&remove);
    let (st, light) = (state.clone(), light.clone());
    remove.connect_clicked(move |b| ask_remove(&st, b, &light, leave.clone()));
    group.add(&row);
    group
}

struct Adder {
    state: Rc<State>,
    nav: adw::NavigationView,
    toasts: adw::ToastOverlay,
    busy: Cell<bool>,
}

/// The dialog that finds and adds lights.
pub fn add(state: &Rc<State>, parent: &impl IsA<gtk::Widget>) {
    let dialog = adw::Dialog::builder().title("Add Network Lights").content_width(480).content_height(600).build();
    let toasts = adw::ToastOverlay::new();
    let nav = adw::NavigationView::new();
    toasts.set_child(Some(&nav));
    dialog.set_child(Some(&toasts));
    let adder = Rc::new(Adder { state: state.clone(), nav: nav.clone(), toasts, busy: Cell::new(false) });

    let page = adw::PreferencesPage::new();
    let found = adw::PreferencesGroup::builder().title("On Your Network").build();
    found.set_header_suffix(Some(&gtk::Spinner::builder().spinning(true).build()));
    let nothing =
        adw::ActionRow::builder().title("Looking for Lights…").subtitle("Govee lights need LAN Control, a switch in their settings in the Govee app").build();
    found.add(&nothing);
    page.add(&found);

    let manual = adw::PreferencesGroup::builder().title("Not in the List?").description("Some firewalls and guest networks hide lights").build();
    let names: Vec<&str> = PROTOCOLS.iter().map(|p| p.1).collect();
    let kind = adw::ComboRow::builder().title("Brand").model(&gtk::StringList::new(&names)).build();
    let address = adw::EntryRow::builder().title("IP Address").show_apply_button(true).build();
    manual.add(&kind);
    manual.add(&address);
    page.add(&manual);
    let (a, k) = (adder.clone(), kind.clone());
    address.connect_apply(move |e| a.start(PROTOCOLS[k.selected() as usize].0, &e.text(), None));

    let view = adw::ToolbarView::builder().content(&page).build();
    view.add_top_bar(&adw::HeaderBar::new());
    nav.add(&adw::NavigationPage::builder().title("Add Network Lights").child(&view).build());

    let stop = Arc::new(AtomicBool::new(false));
    let (tell, told) = async_channel::unbounded();
    network::discover(stop.clone(), move |f| {
        let _ = tell.try_send(f);
    });
    dialog.connect_closed(move |_| stop.store(true, Relaxed));
    let seen: RefCell<Vec<Found>> = RefCell::default();
    glib::spawn_future_local(async move {
        while let Ok(f) = told.recv().await {
            if seen.borrow().iter().any(|s| s.protocol == f.protocol && s.address == f.address) {
                continue;
            }
            nothing.set_visible(false);
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&f.name))
                .subtitle(format!("{}, {}", brand(f.protocol), glib::markup_escape_text(&f.address)))
                .build();
            let known = adder.state.settings().network.iter().any(|l| l.protocol == f.protocol && l.address == f.address);
            let button = gtk::Button::builder().label(if known { "Added" } else { "Add" }).sensitive(!known).valign(gtk::Align::Center).build();
            row.add_suffix(&button);
            let (a, which) = (adder.clone(), f.clone());
            button.connect_clicked(move |b| a.start(which.protocol, &which.address, Some(b.clone())));
            found.add(&row);
            seen.borrow_mut().push(f);
        }
    });
    dialog.present(Some(parent));
}

impl Adder {
    /// Adds a light, going through its button first if it has one.
    fn start(self: &Rc<Self>, protocol: Protocol, address: &str, button: Option<gtk::Button>) {
        if self.busy.replace(true) {
            return;
        }
        let (me, address) = (self.clone(), address.to_string());
        glib::spawn_future_local(async move {
            if let Some(b) = &button {
                b.set_sensitive(false);
            }
            let mut waiting: Option<adw::NavigationPage> = None;
            let mut tries = 0;
            let result = loop {
                let a = address.clone();
                match gio::spawn_blocking(move || network::add(protocol, &a)).await {
                    Ok(Ok(Adding::Done(light))) => break Ok(Some(light)),
                    Ok(Ok(Adding::PressButton)) => {}
                    Ok(Err(e)) => break Err(e),
                    Err(_) => break Err("Something went wrong".to_string()),
                }
                // Going back or closing the dialog ends the waiting.
                match &waiting {
                    None => {
                        let page = press(protocol);
                        me.nav.push(&page);
                        waiting = Some(page);
                    }
                    Some(p) if p.root().is_none() || me.nav.visible_page().as_ref() != Some(p) => break Ok(None),
                    Some(_) if tries > 60 => break Err("Nobody pressed the button in time".into()),
                    _ => {}
                }
                tries += 1;
                glib::timeout_future(Duration::from_millis(1500)).await;
            };
            me.busy.set(false);
            if waiting.is_some_and(|p| me.nav.visible_page() == Some(p)) {
                me.nav.pop();
            }
            let ok = matches!(result, Ok(Some(_)));
            let text = match result {
                Ok(Some(light)) => {
                    let text = format!("“{}” added", light.name);
                    me.state.add_network_light(light);
                    text
                }
                Ok(None) => String::new(),
                Err(e) => e,
            };
            if let Some(b) = &button {
                b.set_sensitive(!ok);
                b.set_label(if ok { "Added" } else { "Add" });
            }
            if !text.is_empty() {
                let toast = adw::Toast::new(&text);
                toast.set_use_markup(false);
                me.toasts.add_toast(toast);
            }
        });
    }
}

/// Explains which button to press.
fn press(protocol: Protocol) -> adw::NavigationPage {
    let (title, text) = match protocol {
        Protocol::Hue => ("Press the Button on the Bridge", "It’s the large round one on top"),
        _ => ("Hold the Power Button", "Keep it pressed for 5 to 7 seconds, until the light next to it flashes"),
    };
    let spinner = gtk::Spinner::builder().spinning(true).width_request(32).height_request(32).halign(gtk::Align::Center).build();
    let status = adw::StatusPage::builder().icon_name("network-wired-symbolic").title(title).description(text).child(&spinner).build();
    let view = adw::ToolbarView::builder().content(&status).build();
    view.add_top_bar(&adw::HeaderBar::new());
    adw::NavigationPage::builder().title(brand(protocol)).child(&view).build()
}
