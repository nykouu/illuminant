use crate::effects_page::slider;
use crate::state::{Change, Item, State};
use crate::{desk, network_page};
use adw::prelude::*;
use gtk::glib;
use illuminant_engine::layout;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

fn picture(state: &Rc<State>, key: &str, w: i32, h: i32, pad: f64) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::builder().content_width(w).content_height(h).css_classes(["stage"]).overflow(gtk::Overflow::Hidden).build();
    let (st, key) = (state.clone(), key.to_string());
    area.set_draw_func(move |_, cr, w, h| {
        if let Some(i) = st.item(&key) {
            desk::draw_alone(cr, &i, &st.stage.get(), (pad, pad, w as f64 - 2.0 * pad, h as f64 - 2.0 * pad));
        }
    });
    area
}

fn page_box() -> (gtk::ScrolledWindow, gtk::Box) {
    let column =
        gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(24).margin_top(24).margin_bottom(24).margin_start(12).margin_end(12).build();
    let clamp = adw::Clamp::builder().maximum_size(680).child(&column).build();
    let scroller = gtk::ScrolledWindow::builder().child(&clamp).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
    (scroller, column)
}

pub fn build(state: &Rc<State>, nav: &adw::NavigationView) -> gtk::ScrolledWindow {
    let (scroller, column) = page_box();
    let list = adw::PreferencesGroup::builder().title("Devices").build();
    let look = gtk::Button::builder().icon_name("view-refresh-symbolic").tooltip_text("Look for Devices").css_classes(["flat"]).build();
    let st = state.clone();
    look.connect_clicked(move |_| st.with_session(|s| s.rescan()));
    list.set_header_suffix(Some(&look));
    column.append(&list);
    column.append(&network_page::section(state));

    struct Row {
        key: String,
        row: adw::ActionRow,
        picture: gtk::DrawingArea,
        level: gtk::Scale,
        on: gtk::Switch,
    }
    let rows: Rc<RefCell<Vec<Row>>> = Rc::default();
    let (st, nav, all) = (state.clone(), nav.clone(), rows.clone());
    let rebuild = move || {
        for r in all.borrow_mut().drain(..) {
            list.remove(&r.row);
        }
        list.set_visible(!st.items().is_empty());
        for i in st.items() {
            let row =
                adw::ActionRow::builder().title(glib::markup_escape_text(&i.title)).subtitle(glib::markup_escape_text(&i.summary())).activatable(true).build();
            let pic = picture(&st, &i.key, 54, 42, 5.0);
            pic.set_valign(gtk::Align::Center);
            pic.set_margin_top(9);
            pic.set_margin_bottom(9);
            row.add_prefix(&pic);
            let level = slider(0.0, 100.0);
            level.set_hexpand(false);
            level.set_width_request(140);
            level.set_valign(gtk::Align::Center);
            level.update_property(&[gtk::accessible::Property::Label(&format!("{} brightness", i.title))]);
            let on = gtk::Switch::builder().valign(gtk::Align::Center).build();
            on.update_property(&[gtk::accessible::Property::Label(&i.title)]);
            level.set_visible(i.lit());
            on.set_visible(i.lit());
            row.add_suffix(&level);
            row.add_suffix(&on);
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));

            let (s2, k) = (st.clone(), i.key.clone());
            level.connect_value_changed(move |w| {
                if !s2.is_quiet() {
                    let v = w.value();
                    s2.change(Change::Light, |s| s.device_mut(&k).level = v);
                }
            });
            let (s2, k) = (st.clone(), i.key.clone());
            on.connect_active_notify(move |w| {
                if !s2.is_quiet() {
                    let v = w.is_active();
                    s2.change(Change::Light, |s| s.device_mut(&k).on = v);
                }
            });
            let (s2, n, k) = (st.clone(), nav.clone(), i.key.clone());
            row.connect_activated(move |_| open(&s2, &n, &k));
            list.add(&row);
            all.borrow_mut().push(Row { key: i.key, row, picture: pic, level, on });
        }
    };
    let (st, all) = (state.clone(), rows.clone());
    let update = move || {
        let s = st.settings();
        for r in all.borrow().iter() {
            let d = s.device(&r.key);
            r.level.set_visible(r.on.get_visible() && !st.is_narrow());
            r.level.set_value(d.level);
            r.level.set_sensitive(d.on);
            r.on.set_active(d.on);
        }
    };
    state.quietly(|| {
        rebuild();
        update();
    });
    state.on_change(move |c| {
        if c == Change::Devices {
            rebuild();
        }
        if c != Change::Layout {
            update();
        }
    });
    state.on_tick(move |n| {
        for r in rows.borrow().iter() {
            if n.is_multiple_of(2) && r.picture.is_mapped() {
                r.picture.queue_draw();
            }
        }
    });
    scroller
}

/// Opens the page of one device.
pub fn open(state: &Rc<State>, nav: &adw::NavigationView, key: &str) {
    let Some(item) = state.item(key) else { return };
    let (scroller, column) = page_box();
    let pic = picture(state, key, 100, 164, 16.0);
    column.append(&pic);

    if layout::is_sl_infinity(&item.device) {
        column.append(&fan_ports(state, &item));
    }

    let group = adw::PreferencesGroup::builder().title("Lighting").build();
    if item.lit() {
        let level = slider(0.0, 100.0);
        level.set_value(state.settings().device(key).level);
        level.set_width_request(160);
        level.set_hexpand(false);
        level.set_valign(gtk::Align::Center);
        level.update_property(&[gtk::accessible::Property::Label("Brightness")]);
        let row = adw::ActionRow::builder().title("Brightness").build();
        row.add_suffix(&level);
        group.add(&row);
        let (st, k) = (state.clone(), key.to_string());
        level.connect_value_changed(move |w| {
            let v = w.value();
            st.change(Change::Light, |s| s.device_mut(&k).level = v);
        });
    }
    let rate = adw::ActionRow::builder().title("Updates").subtitle("Measuring…").build();
    group.add(&rate);
    if item.has_fans() && state.runs_own_openrgb() {
        let fast = adw::SwitchRow::builder()
            .title("Fast Updates")
            .subtitle("Turn this off if the fans flicker or miss changes. Changing it restarts the lights.")
            .active(state.settings().fast_hub)
            .build();
        let st = state.clone();
        fast.connect_active_notify(move |r| {
            let on = r.is_active();
            st.change(Change::Layout, |s| s.fast_hub = on);
            st.restart_server();
        });
        group.add(&fast);
    }
    let flash = gtk::Button::builder().label("Flash").valign(gtk::Align::Center).build();
    let find = adw::ActionRow::builder().title("Find This Device").subtitle("Flashes white for a moment").build();
    find.add_suffix(&flash);
    find.set_activatable_widget(Some(&flash));
    group.add(&find);
    column.append(&group);
    let (st, k) = (state.clone(), key.to_string());
    flash.connect_clicked(move |_| st.flash(&k));

    if let Some(light) = state.net_light(item.device.id) {
        let n = nav.clone();
        column.append(&network_page::settings(state, &light, move || {
            n.pop();
        }));
    }

    let about = adw::PreferencesGroup::builder().title("Details").build();
    let d = &item.device;
    for (name, value) in
        [(if item.is_network() { "Name" } else { "Name in OpenRGB" }, &d.name), ("Made By", &d.vendor), ("Firmware", &d.version), ("Location", &d.location)]
    {
        if !value.trim().is_empty() {
            let row = adw::ActionRow::builder()
                .title(name)
                .subtitle(glib::markup_escape_text(value.trim()))
                .subtitle_selectable(true)
                .css_classes(["property"])
                .build();
            about.add(&row);
        }
    }
    column.append(&about);

    // Runs while the page is open.
    let (st, k, p) = (Rc::downgrade(state), key.to_string(), pic.downgrade());
    let frame = std::cell::Cell::new(0);
    glib::timeout_add_local(Duration::from_millis(33), move || {
        let (Some(st), Some(p)) = (st.upgrade(), p.upgrade()) else { return glib::ControlFlow::Break };
        if p.root().is_none() {
            return glib::ControlFlow::Break;
        }
        p.queue_draw();
        frame.set(frame.get() + 1);
        if frame.get() % 30 == 1 {
            let mut measured = None;
            if let Some(i) = st.item(&k) {
                measured = st.rate(i.device.id);
            }
            rate.set_subtitle(&match measured {
                None => "Not playing on this device".to_string(),
                Some((fps, true)) => format!("About {} a second, the most this device can do", fps.round().max(1.0)),
                Some((fps, false)) => format!("About {} a second", fps.round().max(1.0)),
            });
        }
        glib::ControlFlow::Continue
    });

    let view = adw::ToolbarView::builder().content(&scroller).build();
    view.add_top_bar(&adw::HeaderBar::new());
    nav.push(&adw::NavigationPage::builder().title(&item.title).child(&view).build());
}

fn fan_ports(state: &Rc<State>, item: &Item) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title("Fans on Each Port").description("The hub can’t tell how many fans are plugged in").build();
    let fans = layout::fans(&item.device);
    let spins: Rc<Vec<adw::SpinRow>> = Rc::new(
        fans.iter()
            .enumerate()
            .map(|(i, n)| {
                let row = adw::SpinRow::with_range(0.0, layout::SL_INFINITY_FANS_PER_PORT as f64, 1.0);
                row.set_title(&format!("Port {}", i + 1));
                row.set_value(*n as f64);
                group.add(&row);
                row
            })
            .collect(),
    );
    // Applied once the clicking stops, since each change restarts the hub.
    let waiting: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
    for row in spins.iter() {
        let (st, all, wait, id) = (state.clone(), Rc::downgrade(&spins), waiting.clone(), item.device.id);
        row.connect_value_notify(move |_| {
            if let Some(old) = wait.borrow_mut().take() {
                old.remove();
            }
            let (st, all, done) = (st.clone(), all.clone(), wait.clone());
            let source = glib::timeout_add_local_once(Duration::from_millis(700), move || {
                done.borrow_mut().take();
                if let Some(all) = all.upgrade() {
                    let fans = std::array::from_fn(|i| all[i].value() as usize);
                    st.with_session(|s| s.resize(id, layout::fan_zones(fans)));
                }
            });
            *wait.borrow_mut() = Some(source);
        });
    }
    // Keeps the rows alive as long as the group.
    group.connect_destroy(move |_| {
        let _ = &spins;
    });
    group
}
