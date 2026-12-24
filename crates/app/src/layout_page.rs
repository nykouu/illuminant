use crate::desk;
use crate::effects_page::slider;
use crate::state::{Change, State, Unit};
use adw::prelude::*;
use gtk::{gdk, glib};
use illuminant_engine::layout::{Placement, CANVAS};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq)]
enum View {
    Effect,
    TestLine,
    LightsOnly,
}

/// Centres stay this far inside the canvas.
const EDGE: f32 = 10.0;

struct Page {
    state: Rc<State>,
    canvas: gtk::DrawingArea,
    selected: RefCell<Option<String>>,
    view: Cell<View>,
    refresh: RefCell<Option<Box<dyn Fn()>>>,
}

/// Scale and offset that fit the canvas into the widget.
fn fit(w: f64, h: f64) -> (f64, f64, f64) {
    let (cw, ch) = (CANVAS.0 as f64, CANVAS.1 as f64);
    let zoom = (w / cw).min(h / ch).max(0.01);
    (zoom, (w - cw * zoom) / 2.0, (h - ch * zoom) / 2.0)
}

impl Page {
    fn select(&self, key: Option<String>) {
        *self.selected.borrow_mut() = key;
        self.canvas.queue_draw();
        if let Some(f) = &*self.refresh.borrow() {
            f();
        }
    }

    fn to_canvas(&self, x: f64, y: f64) -> (f32, f32) {
        let (zoom, ox, oy) = fit(self.canvas.width() as f64, self.canvas.height() as f64);
        (((x - ox) / zoom) as f32, ((y - oy) / zoom) as f32)
    }

    fn hit(&self, x: f64, y: f64) -> Option<String> {
        let (x, y) = self.to_canvas(x, y);
        // The one drawn last is on top.
        let items = self.state.items();
        let units = items.iter().flat_map(|i| &i.units).rev();
        units.clone().find(|u| u.placement.placed && u.placement.contains(&u.shape, x, y)).map(|u| u.id.clone())
    }

    fn current(&self) -> Option<Unit> {
        let id = self.selected.borrow().clone()?;
        self.state.unit(&id).map(|(_, u)| u).filter(|u| u.placement.placed)
    }

    /// Moves units from where they were at the start.
    fn shift(&self, from: &[(String, f32, f32)], dx: f32, dy: f32) {
        let ids: Vec<_> = from.iter().map(|f| f.0.clone()).collect();
        self.state.place_all(&ids, |id, p| {
            if let Some((_, x, y)) = from.iter().find(|f| f.0 == id) {
                p.x = (x + dx).clamp(EDGE, CANVAS.0 - EDGE);
                p.y = (y + dy).clamp(EDGE, CANVAS.1 - EDGE);
            }
        });
    }

    fn draw(&self, cr: &gtk::cairo::Context, w: f64, h: f64) {
        let show = self.state.stage.get();
        let (zoom, ox, oy) = fit(w, h);
        if self.view.get() != View::LightsOnly && show.lights {
            let map = |x: f64, y: f64| ((x - ox) / zoom, (y - oy) / zoom);
            desk::draw_field(cr, &show.source, show.clock.now(), (w, h), map, 0.38);
        }
        let items = self.state.items();
        let _ = cr.save();
        cr.translate(ox, oy);
        cr.scale(zoom, zoom);
        desk::draw(cr, &items, &show);
        if let Some(u) = self.current() {
            let (p, s) = (&u.placement, &u.shape);
            cr.set_line_width(2.0 / zoom);
            desk::draw_starts(cr, &u);
            let _ = cr.save();
            cr.translate(p.x as f64, p.y as f64);
            cr.rotate((p.rotation as f64).to_radians());
            let (sw, sh) = ((s.w * p.size) as f64 + 8.0, (s.h * p.size) as f64 + 8.0);
            desk::rounded(cr, -sw / 2.0, -sh / 2.0, sw, sh, 10.0);
            cr.set_source_rgb(0.385, 0.627, 0.918);
            cr.set_line_width(2.0 / zoom);
            let _ = cr.stroke();
            let _ = cr.restore();
        }
        let _ = cr.restore();
    }
}

pub fn build(state: &Rc<State>) -> adw::OverlaySplitView {
    let canvas = gtk::DrawingArea::builder().hexpand(true).vexpand(true).focusable(true).css_classes(["canvas"]).build();
    canvas.update_property(&[gtk::accessible::Property::Label("Layout. The arrow keys move the selection, faster with Shift")]);
    let page = Rc::new(Page {
        state: state.clone(),
        canvas: canvas.clone(),
        selected: RefCell::default(),
        view: Cell::new(View::Effect),
        refresh: RefCell::default(),
    });

    let p = Rc::downgrade(&page);
    canvas.set_draw_func(move |_, cr, w, h| {
        if let Some(p) = p.upgrade() {
            p.draw(cr, w as f64, h as f64);
        }
    });

    // Press selects, dragging moves.
    let drag = gtk::GestureDrag::new();
    let held: Rc<RefCell<Vec<(String, f32, f32)>>> = Rc::default();
    let (p, h) = (page.clone(), held.clone());
    drag.connect_drag_begin(move |g, x, y| {
        p.canvas.grab_focus();
        let key = p.hit(x, y);
        let together = g.current_event_state().contains(gdk::ModifierType::SHIFT_MASK);
        let found = key.as_ref().and_then(|k| p.state.unit(k));
        *h.borrow_mut() = found.map_or(vec![], |(item, unit)| {
            let all = item.units.iter().filter(|u| u.placement.placed && (together || u.id == unit.id));
            all.map(|u| (u.id.clone(), u.placement.x, u.placement.y)).collect()
        });
        p.select(key);
    });
    let (p, h) = (page.clone(), held.clone());
    drag.connect_drag_update(move |_, dx, dy| {
        let from = h.borrow().clone();
        if !from.is_empty() {
            let (zoom, _, _) = fit(p.canvas.width() as f64, p.canvas.height() as f64);
            p.shift(&from, (dx / zoom) as f32, (dy / zoom) as f32);
        }
    });
    drag.connect_drag_end(move |_, _, _| *held.borrow_mut() = vec![]);
    canvas.add_controller(drag);

    let hover = gtk::EventControllerMotion::new();
    let p = page.clone();
    hover.connect_motion(move |_, x, y| {
        p.canvas.set_cursor_from_name(p.hit(x, y).map(|_| "grab"));
    });
    canvas.add_controller(hover);

    let keys = gtk::EventControllerKey::new();
    let p = page.clone();
    keys.connect_key_pressed(move |_, key, _, mods| {
        let step = if mods.contains(gdk::ModifierType::SHIFT_MASK) { 10.0 } else { 1.0 };
        let (dx, dy) = match key {
            gdk::Key::Left => (-step, 0.0),
            gdk::Key::Right => (step, 0.0),
            gdk::Key::Up => (0.0, -step),
            gdk::Key::Down => (0.0, step),
            _ => return glib::Propagation::Proceed,
        };
        let Some(unit) = p.current() else { return glib::Propagation::Proceed };
        p.shift(&[(unit.id, unit.placement.x, unit.placement.y)], dx, dy);
        glib::Propagation::Stop
    });
    canvas.add_controller(keys);

    // Floating bar
    let views = gtk::Box::builder().css_classes(["linked"]).build();
    let mut first: Option<gtk::ToggleButton> = None;
    for (view, label, tip) in [
        (View::Effect, "Effect", "Show the effect behind the devices"),
        (View::TestLine, "Test Line", "Sweep a line over the real lights to check positions"),
        (View::LightsOnly, "Lights Only", "Show only the lights"),
    ] {
        let b = gtk::ToggleButton::builder().label(label).tooltip_text(tip).active(first.is_none()).build();
        b.set_group(first.as_ref());
        first.get_or_insert(b.clone());
        let p = page.clone();
        b.connect_toggled(move |b| {
            if b.is_active() {
                p.view.set(view);
                p.state.set_test_line(view == View::TestLine);
            }
        });
        views.append(&b);
    }
    let arrange = gtk::Button::with_label("Arrange Automatically");
    let p = page.clone();
    arrange.connect_clicked(move |_| p.state.arrange_all());
    let bar = gtk::Box::builder().spacing(12).halign(gtk::Align::Center).valign(gtk::Align::End).margin_bottom(18).css_classes(["canvas-bar", "osd"]).build();
    bar.append(&views);
    bar.append(&arrange);
    let over = gtk::Overlay::builder().child(&canvas).build();
    over.add_overlay(&bar);
    let st = state.clone();
    state.on_change(move |_| {
        bar.set_orientation(if st.is_narrow() { gtk::Orientation::Vertical } else { gtk::Orientation::Horizontal });
        bar.set_spacing(if st.is_narrow() { 6 } else { 12 });
    });

    // The test line is for looking at this page only.
    let (p, effect) = (page.clone(), first.unwrap());
    canvas.connect_unmap(move |_| {
        p.state.set_test_line(false);
        effect.set_active(true);
    });
    let c = canvas.clone();
    state.on_tick(move |_| {
        if c.is_mapped() {
            c.queue_draw();
        }
    });

    adw::OverlaySplitView::builder()
        .sidebar_position(gtk::PackType::End)
        .min_sidebar_width(288.0)
        .max_sidebar_width(288.0)
        .sidebar_width_fraction(0.3)
        .content(&over)
        .sidebar(&sidebar(&page))
        .build()
}

fn sidebar(page: &Rc<Page>) -> gtk::ScrolledWindow {
    let state = &page.state;
    let side = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(24).margin_top(24).margin_bottom(24).margin_start(18).margin_end(18).build();

    let title = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["title-4"]).build();
    let what = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["dim-label"]).build();
    let details = gtk::Box::new(gtk::Orientation::Vertical, 24);
    let names = gtk::Box::new(gtk::Orientation::Vertical, 3);
    names.append(&title);
    names.append(&what);
    details.append(&names);

    let size = slider(20.0, 300.0);
    size.update_property(&[gtk::accessible::Property::Label("Size")]);
    let size_box = gtk::Box::new(gtk::Orientation::Vertical, 6);
    size_box.append(&gtk::Label::builder().label("Size").xalign(0.0).css_classes(["heading"]).build());
    size_box.append(&size);
    details.append(&size_box);

    let group = adw::PreferencesGroup::new();
    let spin = |title: &str, min: f64, max: f64, page: f64| {
        let row = adw::SpinRow::with_range(min, max, 1.0);
        row.set_title(title);
        row.adjustment().set_page_increment(page);
        group.add(&row);
        row
    };
    let turn = spin("Rotation", -180.0, 180.0, 15.0);
    turn.set_wrap(true);
    let left = spin("From Left", EDGE as f64, (CANVAS.0 - EDGE) as f64, 10.0);
    let top = spin("From Top", EDGE as f64, (CANVAS.1 - EDGE) as f64, 10.0);
    let mirror = adw::SwitchRow::builder().title("Mirror").tooltip_text("For lights that run the other way round").build();
    group.add(&mirror);
    details.append(&group);
    let apart_group = adw::PreferencesGroup::new();
    let apart = adw::SwitchRow::new();
    apart_group.add(&apart);
    details.append(&apart_group);

    let flash = gtk::Button::builder().label("Flash").tooltip_text("Lights it up in white, with red where its lights start").build();
    let remove = gtk::Button::builder().label("Remove From Layout").css_classes(["flat"]).build();
    let buttons = gtk::Box::new(gtk::Orientation::Vertical, 6);
    buttons.append(&flash);
    buttons.append(&remove);
    details.append(&buttons);
    side.append(&details);

    let selected = {
        let page = page.clone();
        move || page.selected.borrow().clone()
    };
    let (st, sel) = (state.clone(), selected.clone());
    size.connect_value_changed(move |s| {
        if let (false, Some(key)) = (st.is_quiet() || !s.is_mapped(), sel()) {
            let v = s.value() as f32 / 100.0;
            st.place(&key, |p| p.size = v);
        }
    });
    type Set = fn(&mut Placement, f32);
    let fields: [(&adw::SpinRow, Set); 3] = [(&turn, |p, v| p.rotation = v), (&left, |p, v| p.x = v), (&top, |p, v| p.y = v)];
    for (row, set) in fields {
        let (st, sel) = (state.clone(), selected.clone());
        row.connect_value_notify(move |r| {
            if let (false, Some(key)) = (st.is_quiet() || !r.is_mapped(), sel()) {
                let v = r.value() as f32;
                st.place(&key, |p| set(p, v));
            }
        });
    }
    let (st, sel) = (state.clone(), selected.clone());
    mirror.connect_active_notify(move |r| {
        if let (false, Some(key)) = (st.is_quiet(), sel()) {
            let on = r.is_active();
            st.place(&key, |p| p.flipped = on);
        }
    });
    let weak = Rc::downgrade(page);
    apart.connect_active_notify(move |r| {
        let Some(page) = weak.upgrade().filter(|p| !p.state.is_quiet()) else { return };
        let id = page.selected.borrow().clone();
        let Some((item, _)) = id.and_then(|id| page.state.unit(&id)) else { return };
        let on = r.is_active();
        // Not from inside the switch, which moves on to another device.
        glib::idle_add_local_once(move || {
            page.state.separate(&item.key, on);
            let next = page.state.item(&item.key).and_then(|i| i.units.iter().find(|u| u.placement.placed).map(|u| u.id.clone()));
            page.select(next);
        });
    });
    let (st, sel) = (state.clone(), selected.clone());
    flash.connect_clicked(move |_| {
        if let Some(key) = sel() {
            st.flash_unit(&key);
        }
    });
    let (st, sel) = (state.clone(), selected);
    remove.connect_clicked(move |_| {
        if let Some(key) = sel() {
            st.place(&key, |p| p.placed = false);
        }
    });

    let list = adw::PreferencesGroup::builder().title("Devices").build();
    side.append(&list);

    // Rows are rebuilt with the device list, then only updated.
    type Row = (String, adw::ActionRow, gtk::Button);
    let rows: Rc<RefCell<Vec<Row>>> = Rc::default();
    let weak = Rc::downgrade(page);
    let shown = rows.clone();
    let refresh = move || {
        let Some(page) = weak.upgrade() else { return };
        let key = page.selected.borrow().clone();
        let found = key.as_ref().and_then(|k| page.state.unit(k)).filter(|(_, u)| u.placement.placed);
        details.set_visible(found.is_some());
        if let Some((i, u)) = found {
            title.set_label(&u.title);
            what.set_label(&if i.separate { format!("Part of {}", i.title) } else { i.summary() });
            apart_group.set_visible(!i.pieces.is_empty());
            apart.set_title(if i.has_fans() { "Separate Fans" } else { "Separate Zones" });
            apart.set_subtitle(if i.separate { "Hold Shift to drag them together" } else { "" });
            page.state.quietly(|| {
                let p = &u.placement;
                size.set_value(p.size as f64 * 100.0);
                turn.set_value(p.rotation as f64);
                left.set_value(p.x as f64);
                top.set_value(p.y as f64);
                mirror.set_active(p.flipped);
                apart.set_active(i.separate);
            });
        }
        for (k, row, place) in shown.borrow().iter() {
            place.set_visible(page.state.unit(k).is_some_and(|(_, u)| !u.placement.placed));
            if Some(k) == key.as_ref() {
                row.add_css_class("heading")
            } else {
                row.remove_css_class("heading")
            }
        }
    };

    let weak = Rc::downgrade(page);
    let rebuild = move || {
        let Some(page) = weak.upgrade() else { return };
        for (_, row, _) in rows.borrow_mut().drain(..) {
            list.remove(&row);
        }
        let items = page.state.items();
        list.set_visible(!items.is_empty());
        for (i, u) in items.iter().flat_map(|i| i.units.iter().map(move |u| (i, u))) {
            let row = adw::ActionRow::builder().title(glib::markup_escape_text(&u.title)).activatable(true).build();
            if i.separate {
                row.set_subtitle(&glib::markup_escape_text(&i.title));
            }
            let place = gtk::Button::builder().label("Place").valign(gtk::Align::Center).build();
            row.add_suffix(&place);
            let (p, k) = (Rc::downgrade(&page), u.id.clone());
            row.connect_activated(move |_| {
                if let Some(p) = p.upgrade() {
                    p.select(Some(k.clone()));
                }
            });
            let (p, k) = (Rc::downgrade(&page), u.id.clone());
            place.connect_clicked(move |_| {
                if let Some(p) = p.upgrade() {
                    p.state.place(&k, |p| p.placed = true);
                    p.select(Some(k.clone()));
                }
            });
            list.add(&row);
            rows.borrow_mut().push((u.id.clone(), row, place));
        }
    };
    rebuild();
    refresh();
    *page.refresh.borrow_mut() = Some(Box::new(refresh));
    let weak = Rc::downgrade(page);
    state.on_change(move |c| {
        if c == Change::Devices {
            rebuild();
        }
        if let (true, Some(p)) = (c != Change::Light, weak.upgrade()) {
            if let Some(f) = &*p.refresh.borrow() {
                f();
            }
        }
    });
    gtk::ScrolledWindow::builder().child(&side).hscrollbar_policy(gtk::PolicyType::Never).build()
}
