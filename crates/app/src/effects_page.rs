use crate::library::shader_colors;
use crate::state::{Change, State};
use crate::{custom, desk, screen, shader};
use adw::prelude::*;
use gtk::gdk;
use illuminant_client::Rgb;
use illuminant_engine::effect::{around, Direction, Effect, Palette, PALETTES};
use illuminant_engine::music::Music;
use illuminant_engine::settings::{accent, Choice, Custom, CustomKind};
use std::cell::RefCell;
use std::rc::Rc;

fn heading(text: &str) -> gtk::Label {
    gtk::Label::builder().label(text).xalign(0.0).css_classes(["heading"]).build()
}

fn section(title: &str, child: &impl IsA<gtk::Widget>) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let label = heading(title);
    child.upcast_ref::<gtk::Widget>().update_relation(&[gtk::accessible::Relation::LabelledBy(&[label.upcast_ref()])]);
    b.append(&label);
    b.append(child);
    b
}

pub fn slider(min: f64, max: f64) -> gtk::Scale {
    let s = gtk::Scale::with_range(gtk::Orientation::Horizontal, min, max, 1.0);
    s.set_draw_value(false);
    s.set_hexpand(true);
    s
}

fn to_rgba(c: Rgb) -> gdk::RGBA {
    gdk::RGBA::new(c.0 as f32 / 255.0, c.1 as f32 / 255.0, c.2 as f32 / 255.0, 1.0)
}

fn from_rgba(c: gdk::RGBA) -> Rgb {
    let f = |v: f32| (v * 255.0).round() as u8;
    Rgb(f(c.red()), f(c.green()), f(c.blue()))
}

/// A round button showing the colours of a set.
fn swatch(colors: Palette) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::builder().content_width(44).content_height(44).build();
    area.set_draw_func(move |_, cr, w, h| draw_swatch(cr, colors, w, h));
    area
}

fn draw_swatch(cr: &gtk::cairo::Context, colors: Palette, w: i32, h: i32) {
    let third = std::f64::consts::TAU / 3.0;
    for (i, c) in colors.iter().enumerate() {
        let start = -third * 0.75 + i as f64 * third;
        cr.set_source_rgb(c.0 as f64 / 255.0, c.1 as f64 / 255.0, c.2 as f64 / 255.0);
        cr.move_to(w as f64 / 2.0, h as f64 / 2.0);
        cr.arc(w as f64 / 2.0, h as f64 / 2.0, w.min(h) as f64 / 2.0, start, start + third);
        let _ = cr.fill();
    }
}

pub fn build(state: &Rc<State>, toasts: &adw::ToastOverlay, show_devices: impl Fn() + 'static) -> adw::OverlaySplitView {
    let split = adw::OverlaySplitView::builder()
        .sidebar_position(gtk::PackType::End)
        .min_sidebar_width(288.0)
        .max_sidebar_width(288.0)
        .content(&content(state, toasts))
        .sidebar(&sidebar(state, show_devices))
        .build();
    split.set_sidebar_width_fraction(0.3);
    split
}

struct Tile {
    effect: Choice,
    button: gtk::ToggleButton,
    picture: gtk::Picture,
    holder: gtk::FlowBoxChild,
}

fn tile_picture() -> gtk::Picture {
    gtk::Picture::builder().content_fit(gtk::ContentFit::Fill).width_request(124).height_request(78).overflow(gtk::Overflow::Hidden).build()
}

fn tile(state: &Rc<State>, effect: Choice, name: &str, group: Option<&gtk::ToggleButton>) -> Tile {
    let picture = tile_picture();
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let label = gtk::Label::builder().label(name).xalign(0.0).hexpand(true).build();
    // Built-in names always fit; users can write anything.
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    row.append(&label);
    if let Choice::Music(_) = effect {
        label.set_hexpand(false);
        let note = gtk::Image::builder().icon_name("audio-x-generic-symbolic").tooltip_text("Follows music").hexpand(true).halign(gtk::Align::Start).build();
        note.add_css_class("sign");
        row.append(&note);
    }
    row.append(&gtk::Image::from_icon_name("object-select-symbolic"));
    let body = gtk::Box::new(gtk::Orientation::Vertical, 8);
    body.append(&picture);
    body.append(&row);
    let button = gtk::ToggleButton::builder().child(&body).css_classes(["effect-tile", "flat"]).build();
    button.update_property(&[gtk::accessible::Property::Label(name)]);
    button.set_group(group);
    let (st, e) = (state.clone(), effect.clone());
    button.connect_toggled(move |t| {
        if t.is_active() && !st.is_quiet() {
            st.choose(e.clone());
        }
    });
    let holder = gtk::FlowBoxChild::builder().child(&button).focusable(false).build();
    Tile { effect, button, picture, holder }
}

/// The tile that adds effects.
fn add_tile() -> gtk::FlowBoxChild {
    let plus = gtk::Image::builder().icon_name("list-add-symbolic").pixel_size(24).height_request(78).css_classes(["add-effect"]).build();
    let body = gtk::Box::new(gtk::Orientation::Vertical, 8);
    body.append(&plus);
    body.append(&gtk::Label::builder().label("Custom…").xalign(0.0).build());
    let button = gtk::MenuButton::builder()
        .child(&body)
        .css_classes(["effect-tile", "flat"])
        .tooltip_text("Add a video, picture or shader")
        .menu_model(&custom::menu())
        .build();
    gtk::FlowBoxChild::builder().child(&button).focusable(false).build()
}

/// Colours in a row of the sidebar.
const PER_ROW: i32 = 5;

/// The current accent colours, whatever they are.
fn accent_swatch() -> gtk::DrawingArea {
    let area = swatch(PALETTES[0].1);
    area.set_draw_func(|_, cr, w, h| draw_swatch(cr, around(accent()), w, h));
    area
}

/// Chooses whether the page changes all devices or one of them.
fn target_row(state: &Rc<State>) -> gtk::Box {
    let column = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    let row = adw::ComboRow::builder().title("Change").build();
    list.append(&row);
    let note = gtk::Label::builder().xalign(0.0).wrap(true).max_width_chars(24).css_classes(["dim-label", "caption"]).build();
    let reset = gtk::Button::with_label("Follow the Other Devices");
    column.append(&list);
    column.append(&note);
    column.append(&reset);

    // IDs and names of what can be chosen; the first is for all.
    type Choices = Vec<(Option<String>, String)>;
    let shown: Rc<RefCell<Choices>> = Rc::default();
    let (st, all) = (state.clone(), shown.clone());
    row.connect_selected_notify(move |r| {
        if !st.is_quiet() {
            let chosen = all.borrow().get(r.selected() as usize).and_then(|c| c.0.clone());
            st.set_target(chosen);
        }
    });
    let st = state.clone();
    reset.connect_clicked(move |_| {
        if let Some(t) = st.target() {
            st.change(Change::Light, |s| {
                s.own.remove(&t);
            });
        }
    });

    let (st, c) = (state.clone(), column.clone());
    let update = move || {
        let s = st.settings();
        let mut choices = vec![(None, "All Devices".to_string())];
        for i in st.items().iter().filter(|i| i.lit()) {
            for u in &i.units {
                let name = if i.separate { format!("{}: {}", i.title, u.title) } else { u.title.clone() };
                let mark = if s.own(&u.id).is_some() { " •" } else { "" };
                choices.push((Some(u.id.clone()), name + mark));
            }
        }
        if *shown.borrow() != choices {
            let names: Vec<&str> = choices.iter().map(|c| c.1.as_str()).collect();
            let model = gtk::StringList::new(&names);
            shown.replace(choices.clone());
            row.set_model(Some(&model));
        }
        let target = st.target();
        row.set_selected(choices.iter().position(|c| c.0 == target).unwrap_or(0) as u32);
        c.set_visible(choices.len() > 2);
        let (own, inherited) = target.as_ref().map_or((false, false), |t| (s.own.contains_key(t), s.own(t).is_some()));
        note.set_visible(target.is_some() || !s.own.is_empty());
        note.set_label(match (&target, own, inherited) {
            (None, ..) => "Devices marked with • have an effect of their own and don’t change with the others.",
            (_, true, _) => "Has an effect of its own.",
            (_, _, true) => "Follows the rest of its device. Pick an effect to give it its own.",
            _ => "Follows the other devices. Pick an effect to give it its own.",
        });
        reset.set_visible(own);
    };
    state.quietly(&update);
    state.on_change(move |c| {
        if c != Change::Layout {
            update();
        }
    });
    column
}

fn content(state: &Rc<State>, toasts: &adw::ToastOverlay) -> gtk::Box {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 0);

    let preview = gtk::DrawingArea::builder().height_request(196).hexpand(true).build();
    preview.update_property(&[gtk::accessible::Property::Label("The devices, lit by the current effect")]);
    let st = state.clone();
    preview.set_draw_func(move |_, cr, w, h| {
        let (w, h) = (w as f64, h as f64);
        // The name goes beside the devices, or below them when it's narrow.
        let area = if w > 560.0 { (230.0, 14.0, w - 254.0, h - 28.0) } else { (24.0, 12.0, w - 48.0, h - 92.0) };
        desk::draw_fitted(cr, &st.items(), &st.stage.get(), area);
    });
    let name = gtk::Label::builder().xalign(0.0).css_classes(["title-1"]).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(14).build();
    let note = gtk::Label::builder().xalign(0.0).build();
    let words = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(3)
        .halign(gtk::Align::Start)
        .valign(gtk::Align::End)
        .margin_start(24)
        .margin_bottom(20)
        .can_target(false)
        .build();
    words.append(&name);
    words.append(&note);
    let stage = gtk::Overlay::builder().child(&preview).css_classes(["stage"]).overflow(gtk::Overflow::Hidden).build();
    stage.add_overlay(&words);
    stage.set_margin_top(24);
    stage.set_margin_start(24);
    stage.set_margin_end(24);
    stage.set_margin_bottom(6);
    page.append(&stage);

    let grid = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .min_children_per_line(2)
        .max_children_per_line(6)
        .column_spacing(3)
        .row_spacing(6)
        .valign(gtk::Align::Start)
        .margin_top(12)
        .margin_bottom(18)
        .margin_start(18)
        .margin_end(18)
        .build();
    grid.append(&add_tile());
    let mut tiles: Vec<Tile> = Vec::new();
    for effect in std::iter::once(Choice::Screen).chain(Music::ALL.map(Choice::Music)).chain(Effect::ALL.map(Choice::from)) {
        let name = state.settings().effect_name(&effect);
        let t = tile(state, effect, &name, tiles.first().map(|t| &t.button));
        grid.append(&t.holder);
        tiles.push(t);
    }
    let scroller = gtk::ScrolledWindow::builder().child(&grid).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
    page.append(&scroller);

    // Files can be dropped anywhere on the page.
    let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
    let (st, t) = (state.clone(), toasts.clone());
    drop.connect_drop(move |_, value, _, _| {
        let files = value.get::<gdk::FileList>().map(|l| l.files()).unwrap_or_default();
        let paths: Vec<_> = files.iter().filter_map(|f| f.path()).collect();
        paths.iter().for_each(|p| custom::add_file(&st, &t, p));
        !paths.is_empty()
    });
    page.add_controller(drop);

    // Custom effects sit between the add tile and the built-in ones.
    let group = tiles[0].button.clone();
    let tiles = Rc::new(RefCell::new(tiles));
    let shown: RefCell<Vec<Custom>> = RefCell::default();
    let (st, all, area) = (state.clone(), tiles.clone(), preview.clone());
    let update = move |_: Change| {
        let s = st.settings();
        if *shown.borrow() != s.custom {
            let mut all = all.borrow_mut();
            let old = shown.replace(s.custom.clone()).len();
            for t in all.drain(..old) {
                t.button.set_group(gtk::ToggleButton::NONE);
                grid.remove(&t.holder);
            }
            for (i, c) in s.custom.iter().enumerate() {
                let t = tile(&st, Choice::Custom(c.id.clone()), &c.name, Some(&group));
                grid.insert(&t.holder, i as i32 + 1);
                all.insert(i, t);
            }
        }
        let (effect, target) = (st.looks().0, st.target());
        name.set_label(&s.effect_name(&effect));
        let on = st.items().iter().filter(|i| i.lit() && s.device(&i.key).on).count();
        note.set_label(&match (s.lights, on) {
            (false, _) => "Lights are off".to_string(),
            _ if st.in_match() => "Your match has the lights".to_string(),
            _ if target.is_some() => format!("On {}", target.and_then(|t| Some(st.unit(&t)?.1.title)).unwrap_or_default()),
            (_, 1) => "Playing on 1 device".to_string(),
            (_, n) => format!("Playing on {n} devices"),
        });
        for t in all.borrow().iter() {
            t.button.set_active(t.effect == effect);
        }
        area.queue_draw();
    };
    state.quietly(|| update(Change::Light));
    state.on_change(update);

    let st = state.clone();
    let started = std::time::Instant::now();
    state.on_tick(move |n| {
        if !preview.is_mapped() {
            return;
        }
        preview.queue_draw();
        // Half the tiles each time keeps them at about 15 frames a second.
        let t = (started.elapsed().as_secs_f64() % 14400.0) as f32 + 6.0;
        let s = st.settings();
        let (playing, own, _) = st.looks();
        for (i, Tile { effect, picture, .. }) in tiles.borrow().iter().enumerate() {
            if picture.paintable().is_none() || (i as u32 + n).is_multiple_of(2) {
                let mut tuning = s.tuning.get(effect).cloned().unwrap_or_default();
                if *effect == playing {
                    tuning = own.clone();
                } else {
                    tuning.direction = Direction::Right;
                }
                picture.set_paintable(Some(&desk::picture(&st.preview(effect, &tuning), t, 40, 24)));
            }
        }
    });
    page
}

fn sidebar(state: &Rc<State>, show_devices: impl Fn() + 'static) -> gtk::ScrolledWindow {
    let side = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(24).margin_top(24).margin_bottom(24).margin_start(18).margin_end(18).build();

    let target = target_row(state);
    side.append(&target);
    let own = custom::controls(state);
    side.append(&own);
    let on_screen = screen::controls(state);
    side.append(&on_screen);
    let deaf = gtk::Label::builder().xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).max_width_chars(24).build();
    side.append(&deaf);

    // Colours
    let sets = gtk::Grid::builder().row_spacing(8).column_spacing(8).column_homogeneous(true).build();
    let mut swatches: Vec<(Palette, gtk::ToggleButton)> = Vec::new();
    for (i, (name, colors)) in PALETTES.into_iter().enumerate() {
        let b = gtk::ToggleButton::builder().child(&swatch(colors)).tooltip_text(name).css_classes(["palette"]).halign(gtk::Align::Center).build();
        if let Some((_, first)) = swatches.first() {
            b.set_group(Some(first));
        }
        let st = state.clone();
        b.connect_toggled(move |b| {
            if b.is_active() && !st.is_quiet() {
                st.tune(|t| t.set_palette(colors));
            }
        });
        // The first place is for the accent colour.
        sets.attach(&b, (i as i32 + 1) % PER_ROW, (i as i32 + 1) / PER_ROW, 1, 1);
        swatches.push((colors, b));
    }
    // Marked, since its colours can look like any of the others.
    let mark = gtk::Image::builder().icon_name("preferences-desktop-appearance-symbolic").css_classes(["accent-mark"]).build();
    mark.set_halign(gtk::Align::Center);
    mark.set_valign(gtk::Align::Center);
    let marked = gtk::Overlay::builder().child(&accent_swatch()).build();
    marked.add_overlay(&mark);
    let accent =
        gtk::ToggleButton::builder().child(&marked).tooltip_text("Accent Color of the Desktop").css_classes(["palette"]).halign(gtk::Align::Center).build();
    accent.set_group(swatches.first().map(|s| &s.1));
    let st = state.clone();
    accent.connect_toggled(move |b| {
        if b.is_active() && !st.is_quiet() {
            st.tune(|t| t.accent = true);
        }
    });
    sets.attach(&accent, 0, 0, 1, 1);
    let pickers: Rc<Vec<gtk::ColorDialogButton>> = Rc::new(
        (1..=3)
            .map(|n| {
                let dialog = gtk::ColorDialog::builder().with_alpha(false).title(format!("Color {n}")).build();
                let b = gtk::ColorDialogButton::new(Some(dialog));
                b.set_tooltip_text(Some(&format!("Color {n}")));
                b
            })
            .collect(),
    );
    let picker_row = gtk::Box::builder().spacing(6).margin_top(6).margin_bottom(6).margin_start(6).margin_end(6).build();
    for p in pickers.iter() {
        picker_row.append(p);
        let (st, all) = (state.clone(), Rc::downgrade(&pickers));
        p.connect_rgba_notify(move |_| {
            if let (false, Some(all)) = (st.is_quiet(), all.upgrade()) {
                let colors: Palette = std::array::from_fn(|i| from_rgba(all[i].rgba()));
                st.tune(|t| t.set_palette(colors));
            }
        });
    }
    let custom = gtk::MenuButton::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text("Custom Colors")
        .css_classes(["circular"])
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .popover(&gtk::Popover::builder().child(&picker_row).build())
        .build();
    let last = PALETTES.len() as i32 + 1;
    sets.attach(&custom, last % PER_ROW, last / PER_ROW, 1, 1);
    let colors = section("Colors", &sets);
    side.append(&colors);

    // Motion
    let speed = slider(0.0, 100.0);
    speed.add_mark(50.0, gtk::PositionType::Bottom, None);
    let st = state.clone();
    speed.connect_value_changed(move |s| {
        if !st.is_quiet() {
            let v = s.value();
            st.tune(|t| t.speed = v);
        }
    });
    let speed_section = section("Speed", &speed);
    side.append(&speed_section);

    let ways = gtk::Box::builder().css_classes(["linked"]).build();
    let mut arrows: Vec<(Direction, gtk::ToggleButton)> = Vec::new();
    for (way, icon, tip) in [
        (Direction::Left, "go-previous-symbolic", "Left"),
        (Direction::Up, "go-up-symbolic", "Up"),
        (Direction::Down, "go-down-symbolic", "Down"),
        (Direction::Right, "go-next-symbolic", "Right"),
    ] {
        let b = gtk::ToggleButton::builder().icon_name(icon).tooltip_text(tip).build();
        if let Some((_, first)) = arrows.first() {
            b.set_group(Some(first));
        }
        let st = state.clone();
        b.connect_toggled(move |b| {
            if b.is_active() && !st.is_quiet() {
                st.tune(|t| t.direction = way);
            }
        });
        ways.append(&b);
        arrows.push((way, b));
    }
    let direction = section("Direction", &ways);
    side.append(&direction);

    let bright = slider(5.0, 100.0);
    let st = state.clone();
    bright.connect_value_changed(move |s| {
        if !st.is_quiet() {
            let v = s.value();
            let target = st.target();
            st.change(Change::Light, |s| match &target {
                Some(t) => s.own_mut(t).brightness = v,
                None => s.brightness = v,
            });
        }
    });
    side.append(&section("Brightness", &bright));

    let group = adw::PreferencesGroup::new();
    let play_on = adw::ActionRow::builder().title("Play On").activatable(true).build();
    play_on.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    play_on.connect_activated(move |_| show_devices());
    group.add(&play_on);
    side.append(&group);

    let st = state.clone();
    let current: RefCell<Option<(Palette, bool)>> = RefCell::default();
    let update = move |_: Change| {
        let s = st.settings();
        let (effect, tuning, brightness) = st.looks();
        let (palette, moves, turns) = match &effect {
            Choice::Built(e) => (e.default_palette().map(|_| tuning.look(*e).palette), e.moves(), e.has_direction()),
            Choice::Screen => (None, true, false),
            Choice::Music(m) => (Some(tuning.palette().unwrap_or(m.default_palette())), true, m.has_direction()),
            Choice::Custom(id) => {
                let shader = s.custom(id).is_some_and(|c| c.kind == CustomKind::Shader);
                let colored = shader && shader::uses_colors(&st.library.shader_source(id));
                (colored.then(|| shader_colors(&tuning)), !st.library.is_still(id), false)
            }
        };
        colors.set_visible(palette.is_some());
        speed_section.set_visible(moves);
        direction.set_visible(turns);
        let palette = palette.unwrap_or(PALETTES[0].1);
        if current.replace(Some((palette, tuning.accent))) != Some((palette, tuning.accent)) {
            let known = tuning.accent || swatches.iter().any(|(p, _)| *p == palette);
            for (p, b) in &swatches {
                b.set_active(!tuning.accent && *p == palette);
            }
            accent.set_active(tuning.accent);
            marked.child().inspect(gtk::Widget::queue_draw);
            if known {
                custom.remove_css_class("accent")
            } else {
                custom.add_css_class("accent")
            }
            for (p, c) in pickers.iter().zip(palette) {
                p.set_rgba(&to_rgba(c));
            }
        }
        speed.set_value(tuning.speed);
        // One device can be off while the others play.
        bright.set_range(if st.target().is_some() { 0.0 } else { 5.0 }, 100.0);
        bright.set_value(brightness);
        let problem = st.listener.problem.borrow().clone().filter(|_| matches!(effect, Choice::Music(_)));
        deaf.set_visible(problem.is_some());
        deaf.set_label(&problem.unwrap_or_default());
        group.set_visible(st.target().is_none());
        for (way, b) in &arrows {
            b.set_active(*way == tuning.direction);
        }
        let items = st.items();
        let lit: Vec<_> = items.iter().filter(|i| i.lit()).collect();
        let on = lit.iter().filter(|i| s.device(&i.key).on).count();
        play_on.set_subtitle(&match on {
            n if n == lit.len() => "All devices".to_string(),
            n => format!("{n} of {} devices", lit.len()),
        });
    };
    state.quietly(|| update(Change::Light));
    state.on_change(move |c| {
        if c != Change::Layout {
            update(c)
        }
    });
    gtk::ScrolledWindow::builder().child(&side).hscrollbar_policy(gtk::PolicyType::Never).build()
}
