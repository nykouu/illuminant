use crate::desk;
use crate::profiles;
use crate::state::{Change, State};
use adw::prelude::*;
use gtk::glib;
use illuminant_engine::settings::{Scene, Settings};
use std::cell::RefCell;
use std::rc::Rc;

fn describe(all: &Settings, s: &Scene) -> String {
    let own = match s.own.len() {
        0 => String::new(),
        n => format!(", {n} different"),
    };
    let text = match s.lights {
        false => return "Everything off".into(),
        true if s.brightness >= 99.5 => format!("{}, full brightness", all.effect_name(&s.effect)),
        true => format!("{}, {}% brightness", all.effect_name(&s.effect), s.brightness.round()),
    };
    text + &own
}

pub fn build(state: &Rc<State>, toasts: &adw::ToastOverlay) -> gtk::ScrolledWindow {
    let column =
        gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).margin_top(24).margin_bottom(24).margin_start(12).margin_end(12).build();
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top.append(&gtk::Label::builder().label("Scenes").xalign(0.0).hexpand(true).css_classes(["heading"]).build());
    let save = gtk::Button::with_label("Save Current Lighting…");
    top.append(&save);
    column.append(&top);
    let grid = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .min_children_per_line(1)
        .max_children_per_line(3)
        .column_spacing(18)
        .row_spacing(18)
        .build();
    column.append(&grid);
    let none = gtk::Label::builder()
        .label("No scenes yet. Set up the lights the way you like them, then save them here to get back to them quickly.")
        .wrap(true)
        .xalign(0.0)
        .css_classes(["dim-label"])
        .build();
    column.append(&none);
    column.append(&profiles::section(state));
    column.append(&crate::games::section(state));

    let st = state.clone();
    save.connect_clicked(move |b| ask_name(&st, b));

    type Card = (gtk::DrawingArea, gtk::Button);
    let cards: Rc<RefCell<Vec<Card>>> = Rc::default();
    // Renaming a custom effect changes the descriptions too.
    let shown: RefCell<Option<(Vec<Scene>, Vec<String>)>> = RefCell::default();
    let (st, all, toasts) = (state.clone(), cards.clone(), toasts.clone());
    let update = move || {
        let scenes = st.settings().scenes.clone();
        let words = scenes.iter().map(|s| describe(&st.settings(), s)).collect();
        let new = Some((scenes.clone(), words));
        if *shown.borrow() != new {
            grid.remove_all();
            grid.set_visible(!scenes.is_empty());
            none.set_visible(scenes.is_empty());
            all.borrow_mut().clear();
            for (n, scene) in scenes.iter().enumerate() {
                let (widget, card) = card(&st, &toasts, n, scene);
                grid.append(&gtk::FlowBoxChild::builder().child(&widget).focusable(false).build());
                all.borrow_mut().push(card);
            }
            *shown.borrow_mut() = new;
        }
        let s = st.settings();
        // Two scenes can look the same; only the first counts as active.
        let active = scenes.iter().position(|x| s.is_active(x));
        for (n, (_, button)) in all.borrow().iter().enumerate() {
            let on = active == Some(n);
            button.set_label(if on { "Active" } else { "Use" });
            button.set_sensitive(!on);
        }
    };
    state.quietly(&update);
    state.on_change(move |c| {
        if c == Change::Light {
            update();
        }
    });
    state.on_tick(move |n| {
        for (area, _) in cards.borrow().iter() {
            if n.is_multiple_of(2) && area.is_mapped() {
                area.queue_draw();
            }
        }
    });
    let clamp = adw::Clamp::builder().maximum_size(860).child(&column).build();
    gtk::ScrolledWindow::builder().child(&clamp).hscrollbar_policy(gtk::PolicyType::Never).build()
}

fn card(state: &Rc<State>, toasts: &adw::ToastOverlay, n: usize, scene: &Scene) -> (gtk::Box, (gtk::DrawingArea, gtk::Button)) {
    let card = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["card", "scene"]).overflow(gtk::Overflow::Hidden).build();
    let area = gtk::DrawingArea::builder().content_height(128).content_width(240).css_classes(["canvas"]).build();
    let (st, s) = (state.clone(), scene.clone());
    area.set_draw_func(move |_, cr, w, h| {
        let show = st.show_of(&s);
        desk::draw_fitted(cr, &st.items(), &show, (16.0, 10.0, w as f64 - 32.0, h as f64 - 20.0));
    });
    card.append(&area);

    let row = gtk::Box::builder().spacing(6).margin_top(12).margin_bottom(12).margin_start(18).margin_end(12).build();
    let words = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(3).hexpand(true).build();
    let label = |text: &str, class: &str| gtk::Label::builder().label(text).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).css_classes([class]).build();
    words.append(&label(&scene.name, "heading"));
    words.append(&label(&describe(&state.settings(), scene), "dim-label"));
    row.append(&words);
    let use_it = gtk::Button::builder().label("Use").valign(gtk::Align::Center).build();
    let (st, s) = (state.clone(), scene.clone());
    use_it.connect_clicked(move |_| st.change(Change::Light, |x| x.apply(&s)));
    row.append(&use_it);
    let delete = gtk::Button::builder().icon_name("user-trash-symbolic").tooltip_text("Delete Scene").valign(gtk::Align::Center).css_classes(["flat"]).build();
    let (st, toasts, s) = (state.clone(), toasts.clone(), scene.clone());
    delete.connect_clicked(move |_| {
        let toast = adw::Toast::builder().title(format!("“{}” deleted", s.name)).button_label("Undo").build();
        toast.set_use_markup(false);
        let (back, s) = (st.clone(), s.clone());
        toast.connect_button_clicked(move |_| {
            back.change(Change::Light, |x| x.scenes.insert(n.min(x.scenes.len()), s.clone()));
        });
        toasts.add_toast(toast);
        // Not from inside the button that goes away with its card.
        let st = st.clone();
        glib::idle_add_local_once(move || {
            st.change(Change::Light, |x| {
                if n < x.scenes.len() {
                    x.scenes.remove(n);
                }
            })
        });
    });
    row.append(&delete);
    card.append(&row);
    (card, (area, use_it))
}

fn ask_name(state: &Rc<State>, parent: &gtk::Button) {
    let entry = adw::EntryRow::builder().title("Name").activates_default(true).build();
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    list.append(&entry);
    let dialog = adw::AlertDialog::builder()
        .heading("Save Scene")
        .body("Keeps the current effect, colors and brightness")
        .extra_child(&list)
        .close_response("cancel")
        .default_response("save")
        .build();
    dialog.add_responses(&[("cancel", "_Cancel"), ("save", "_Save")]);
    dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
    dialog.set_response_enabled("save", false);
    let d = dialog.downgrade();
    entry.connect_changed(move |e| {
        if let Some(d) = d.upgrade() {
            d.set_response_enabled("save", !e.text().trim().is_empty());
        }
    });
    let (st, e) = (state.clone(), entry.clone());
    dialog.connect_response(Some("save"), move |_, _| {
        let name = e.text().trim().to_string();
        if !name.is_empty() {
            st.change(Change::Light, |s| {
                s.add_scene(&name);
            });
        }
    });
    dialog.present(Some(parent));
    entry.grab_focus();
}
