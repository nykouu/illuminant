//! The list of profiles on the Scenes page, and the dialog to edit one.

use crate::host;
use crate::state::{Change, State};
use adw::prelude::*;
use gtk::{gio, glib};
use illuminant_engine::profiles::{Lighting, Profile, Trigger, DAY};
use illuminant_engine::programs;
use illuminant_engine::settings::Settings;
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

/// "10:30 PM" or "22:30", as the system writes it.
pub fn clock(minute: u16) -> String {
    let (h, m) = (minute as i32 / 60 % 24, minute as i32 % 60);
    let Ok(t) = glib::DateTime::from_local(2026, 1, 5, h, m, 0.0) else { return format!("{h:02}:{m:02}") };
    // The sample hour shows whether the locale counts to 12.
    let sample = glib::DateTime::from_local(2026, 1, 5, 22, 0, 0.0).and_then(|t| t.format("%X"));
    let twelve = sample.is_ok_and(|s| !s.contains("22"));
    t.format(if twelve { "%-l:%M %p" } else { "%H:%M" }).map_or(String::new(), |s| s.trim().to_string())
}

/// Reads "7pm", "7:30 PM", "19:30" or "1930".
fn read_clock(text: &str) -> Option<u16> {
    let text = text.trim().to_lowercase().replace('.', "");
    let (number, half) = match (text.strip_suffix("am"), text.strip_suffix("pm")) {
        (Some(t), _) => (t, Some(0)),
        (_, Some(t)) => (t, Some(12)),
        _ => (text.as_str(), None),
    };
    let number = number.trim();
    let (h, m) = match number.split_once(':') {
        Some((h, m)) => (h, m),
        None if number.len() > 2 && number.is_ascii() => number.split_at(number.len() - 2),
        None => (number, "0"),
    };
    let (mut h, m): (u16, u16) = (h.parse().ok()?, m.parse().ok()?);
    if let Some(half) = half {
        if !(1..=12).contains(&h) {
            return None;
        }
        h = h % 12 + half;
    }
    (h < 24 && m < 60).then_some(h * 60 + m)
}

const DAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

fn days_text(days: &[bool; 7]) -> String {
    match days {
        [true, true, true, true, true, true, true] => "every day".into(),
        [true, true, true, true, true, false, false] => "on weekdays".into(),
        [false, false, false, false, false, true, true] => "on weekends".into(),
        _ => {
            let all: Vec<&str> = (0..7).filter(|d| days[*d]).map(|d| &DAYS[d][..3]).collect();
            format!("on {}", all.join(", "))
        }
    }
}

fn when(t: &Trigger) -> String {
    match t {
        Trigger::Game => "While any game runs".into(),
        Trigger::Steam { name, .. } | Trigger::Program { name, .. } => format!("While {name} runs"),
        Trigger::Time { from, to, days } if from == to => format!("All day {}", days_text(days)),
        Trigger::Time { from, to, days } => format!("{} to {}, {}", clock(*from), clock(*to), days_text(days)),
    }
}

fn short_name(t: &Trigger) -> String {
    match t {
        Trigger::Game => "Gaming".into(),
        Trigger::Steam { name, .. } | Trigger::Program { name, .. } => name.clone(),
        Trigger::Time { from, to, .. } => format!("{} to {}", clock(*from), clock(*to)),
    }
}

fn describe(s: &Settings, p: &Profile) -> String {
    let light = match &p.lighting {
        Lighting::Off => "lights off".into(),
        Lighting::Scene(id) => s.scene(id).map_or("its scene was deleted".into(), |x| format!("“{}”", x.name)),
    };
    let active = s.active_profile.as_ref().is_some_and(|a| a.profile == p.id);
    format!("{}{}: {light}", if active { "Active now. " } else { "" }, when(&p.trigger))
}

pub fn section(state: &Rc<State>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title("Profiles")
        .description("Lighting that comes on by itself while a game or program runs, or at a time of day, and goes back afterwards")
        .margin_top(18)
        .build();
    let add = gtk::Button::builder().label("Add Profile…").valign(gtk::Align::Start).build();
    group.set_header_suffix(Some(&add));
    let st = state.clone();
    add.connect_clicked(move |b| edit(&st, b, None));

    let rows: RefCell<Vec<adw::ActionRow>> = RefCell::default();
    let shown: RefCell<Option<Vec<(Profile, String)>>> = RefCell::default();
    let (st, list) = (state.clone(), group.clone());
    let update = move || {
        let s = st.settings();
        let now: Vec<_> = s.profiles.iter().map(|p| (p.clone(), describe(&s, p))).collect();
        if shown.borrow().as_ref() == Some(&now) {
            return;
        }
        rows.borrow_mut().drain(..).for_each(|r| list.remove(&r));
        for (i, (p, text)) in now.iter().enumerate() {
            let row = adw::ActionRow::builder().title(glib::markup_escape_text(&p.name)).subtitle(glib::markup_escape_text(text)).activatable(true).build();
            if i > 0 {
                let up = gtk::Button::builder()
                    .icon_name("go-up-symbolic")
                    .tooltip_text("Move Up. When several apply, the first one wins, and games and programs go before times")
                    .valign(gtk::Align::Center)
                    .css_classes(["flat"])
                    .build();
                let (st, id) = (st.clone(), p.id.clone());
                up.connect_clicked(move |_| {
                    let (st, id) = (st.clone(), id.clone());
                    // Not from inside a row that is about to go.
                    glib::idle_add_local_once(move || {
                        st.change(Change::Light, |s| {
                            if let Some(i) = s.profiles.iter().position(|p| p.id == id).filter(|i| *i > 0) {
                                s.profiles.swap(i, i - 1);
                            }
                        });
                        st.check_profiles();
                    });
                });
                row.add_suffix(&up);
            }
            let on = gtk::Switch::builder().active(p.on).valign(gtk::Align::Center).build();
            on.update_property(&[gtk::accessible::Property::Label(&p.name)]);
            let (s2, id) = (st.clone(), p.id.clone());
            on.connect_active_notify(move |w| {
                let (st, id, on) = (s2.clone(), id.clone(), w.is_active());
                glib::idle_add_local_once(move || {
                    st.change(Change::Light, |s| s.profiles.iter_mut().filter(|p| p.id == id).for_each(|p| p.on = on));
                    st.check_profiles();
                });
            });
            row.add_suffix(&on);
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            let (s2, p) = (st.clone(), p.clone());
            row.connect_activated(move |r| edit(&s2, r, Some(p.clone())));
            list.add(&row);
            rows.borrow_mut().push(row);
        }
        *shown.borrow_mut() = Some(now);
    };
    update();
    state.on_change(move |c| {
        if c == Change::Light {
            update();
        }
    });
    group
}

/// A row with a time that can be stepped or typed. Not an `AdwSpinRow`,
/// which loses the value its `input` handler returns.
fn time_row(title: &str, minute: u16) -> (adw::ActionRow, gtk::SpinButton) {
    let spin = gtk::SpinButton::with_range(0.0, DAY as f64 - 1.0, 15.0);
    spin.set_wrap(true);
    spin.set_numeric(false);
    spin.set_width_chars(8);
    spin.set_valign(gtk::Align::Center);
    spin.connect_output(|r| {
        let text = clock(r.value().round() as u16);
        if r.text() != text {
            r.set_text(&text);
        }
        glib::Propagation::Stop
    });
    // GTK uses a random value after an error, so keep the old one instead.
    spin.connect_input(|r| Some(Ok(read_clock(&r.text()).map_or(r.value(), f64::from))));
    spin.set_value(minute as f64);
    let row = adw::ActionRow::builder().title(title).build();
    row.add_suffix(&spin);
    row.set_activatable_widget(Some(&spin));
    spin.update_property(&[gtk::accessible::Property::Label(title)]);
    (row, spin)
}

fn edit(state: &Rc<State>, parent: &impl IsA<gtk::Widget>, old: Option<Profile>) {
    let dialog = adw::Dialog::builder().content_width(480).content_height(620).build();
    let nav = adw::NavigationView::new();
    dialog.set_child(Some(&nav));

    let cancel = gtk::Button::with_mnemonic("_Cancel");
    let save = gtk::Button::builder().label(if old.is_some() { "_Save" } else { "_Add" }).use_underline(true).css_classes(["suggested-action"]).build();
    let header = adw::HeaderBar::builder().show_start_title_buttons(false).show_end_title_buttons(false).build();
    header.pack_start(&cancel);
    header.pack_end(&save);
    let page = adw::PreferencesPage::new();

    // When
    let group = adw::PreferencesGroup::builder().title("When").build();
    let kinds =
        adw::ComboRow::builder().title("Switch On").model(&gtk::StringList::new(&["While Any Game Runs", "While a Program Runs", "At a Time of Day"])).build();
    group.add(&kinds);
    let game_note = adw::ActionRow::builder()
        .title("Which Games")
        .subtitle("Those started from Steam, Heroic, Lutris or Prism Launcher. For others, choose the program.")
        .build();
    group.add(&game_note);
    let chosen: Rc<RefCell<Option<Trigger>>> = Rc::default();
    let program = adw::ActionRow::builder().title("Program or Game").activatable(true).build();
    program.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    group.add(&program);
    let trigger = old.as_ref().map(|p| p.trigger.clone()).unwrap_or(Trigger::Game);
    let (from, to, days) = match &trigger {
        Trigger::Time { from, to, days } => (*from, *to, *days),
        _ => (22 * 60, 7 * 60, [true; 7]),
    };
    let (from_row, from) = time_row("From", from);
    let (to_row, to) = time_row("To", to);
    group.add(&from_row);
    group.add(&to_row);
    let day_box = gtk::Box::builder().spacing(6).halign(gtk::Align::Center).margin_top(12).margin_bottom(12).build();
    let day_buttons: Rc<Vec<gtk::ToggleButton>> = Rc::new(
        DAYS.iter()
            .zip(days)
            .map(|(name, on)| {
                let b = gtk::ToggleButton::builder().label(&name[..1]).tooltip_text(*name).active(on).css_classes(["circular", "day"]).build();
                b.update_property(&[gtk::accessible::Property::Label(name)]);
                day_box.append(&b);
                b
            })
            .collect(),
    );
    let day_row = adw::PreferencesRow::builder().child(&day_box).activatable(false).focusable(false).build();
    group.add(&day_row);
    page.add(&group);

    // Then
    let group = adw::PreferencesGroup::builder().title("Then").build();
    let scenes: Vec<(String, String)> = state.settings().scenes.iter().map(|s| (s.id.clone(), s.name.clone())).collect();
    let mut names: Vec<&str> = scenes.iter().map(|s| s.1.as_str()).collect();
    names.extend(["Lights Off", "Current Lighting"]);
    let light = adw::ComboRow::builder().title("Use").model(&gtk::StringList::new(&names)).build();
    let (off, current) = (scenes.len() as u32, scenes.len() as u32 + 1);
    light.set_selected(match old.as_ref().map(|p| &p.lighting) {
        Some(Lighting::Off) => off,
        Some(Lighting::Scene(id)) => scenes.iter().position(|s| s.0 == *id).map_or(gtk::INVALID_LIST_POSITION, |i| i as u32),
        None if scenes.is_empty() => current,
        None => 0,
    });
    group.add(&light);
    let name = adw::EntryRow::builder().title("Name (Optional)").build();
    name.set_text(old.as_ref().map_or("", |p| &p.name));
    group.add(&name);
    page.add(&group);

    if let Some(p) = &old {
        let group = adw::PreferencesGroup::new();
        let delete = gtk::Button::builder().label("Delete Profile").css_classes(["destructive-action"]).halign(gtk::Align::Center).build();
        group.add(&delete);
        page.add(&group);
        let (st, id, d) = (state.clone(), p.id.clone(), dialog.downgrade());
        delete.connect_clicked(move |_| {
            st.change(Change::Light, |s| s.profiles.retain(|p| p.id != id));
            st.check_profiles();
            if let Some(d) = d.upgrade() {
                d.close();
            }
        });
    }

    let read = {
        let (kinds, chosen, from, to, day_buttons) = (kinds.clone(), chosen.clone(), from.clone(), to.clone(), day_buttons.clone());
        move || -> Option<Trigger> {
            match kinds.selected() {
                0 => Some(Trigger::Game),
                1 => chosen.borrow().clone(),
                _ => {
                    let days = std::array::from_fn(|i| day_buttons[i].is_active());
                    let minute = |r: &gtk::SpinButton| r.value().round() as u16;
                    days.contains(&true).then(|| Trigger::Time { from: minute(&from), to: minute(&to), days })
                }
            }
        }
    };
    let refresh: Rc<dyn Fn()> = {
        let (kinds, chosen, program, save, light, read) = (kinds.clone(), chosen.clone(), program.clone(), save.clone(), light.clone(), read.clone());
        let timed: [gtk::Widget; 3] = [from_row.upcast(), to_row.upcast(), day_row.upcast()];
        Rc::new(move || {
            let kind = kinds.selected();
            game_note.set_visible(kind == 0);
            program.set_visible(kind == 1);
            timed.iter().for_each(|w| w.set_visible(kind == 2));
            program.set_subtitle(&match &*chosen.borrow() {
                Some(t) => glib::markup_escape_text(&short_name(t)).to_string(),
                None => "None chosen".into(),
            });
            save.set_sensitive(read().is_some() && light.selected() != gtk::INVALID_LIST_POSITION);
        })
    };
    kinds.set_selected(match &trigger {
        Trigger::Game => 0,
        Trigger::Steam { .. } | Trigger::Program { .. } => {
            *chosen.borrow_mut() = Some(trigger.clone());
            1
        }
        Trigger::Time { .. } => 2,
    });
    refresh();
    for row in [&kinds, &light] {
        let r = refresh.clone();
        row.connect_selected_notify(move |_| r());
    }
    for b in day_buttons.iter() {
        let r = refresh.clone();
        b.connect_toggled(move |_| r());
    }
    let (n, c, r) = (nav.downgrade(), chosen.clone(), refresh.clone());
    program.connect_activated(move |_| {
        let Some(nav) = n.upgrade() else { return };
        let (c, r, n) = (c.clone(), r.clone(), n.clone());
        nav.push(&picker(move |t| {
            *c.borrow_mut() = Some(t);
            r();
            if let Some(n) = n.upgrade() {
                n.pop();
            }
        }));
    });

    let d = dialog.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(d) = d.upgrade() {
            d.close();
        }
    });
    let (st, d) = (state.clone(), dialog.downgrade());
    let title = if old.is_some() { "Edit Profile" } else { "New Profile" };
    save.connect_clicked(move |_| {
        // Takes in a time that was typed but not confirmed.
        from.update();
        to.update();
        let Some(trigger) = read() else { return };
        // A name that came from the old trigger follows the new one.
        let typed = name.text().trim().to_string();
        let automatic = typed.is_empty() || old.as_ref().is_some_and(|p| p.name == typed && short_name(&p.trigger) == typed);
        let name = if automatic { short_name(&trigger) } else { typed };
        let (id, on) = old.as_ref().map_or((None, true), |p| (Some(p.id.clone()), p.on));
        let picked = light.selected();
        st.change(Change::Light, |s| {
            let lighting = match scenes.get(picked as usize) {
                Some((id, _)) => Lighting::Scene(id.clone()),
                None if picked == current => Lighting::Scene(s.add_scene(&name)),
                None => Lighting::Off,
            };
            let id = id.unwrap_or_else(|| s.new_id());
            let new = Profile { id: id.clone(), name, on, trigger, lighting };
            match s.profiles.iter_mut().find(|p| p.id == id) {
                Some(p) => *p = new,
                None => s.profiles.push(new),
            }
        });
        st.check_profiles();
        if let Some(d) = d.upgrade() {
            d.close();
        }
    });

    let view = adw::ToolbarView::builder().content(&page).build();
    view.add_top_bar(&header);
    nav.add(&adw::NavigationPage::builder().title(title).child(&view).build());
    dialog.present(Some(parent));
}

/// Something to choose in the picker.
struct Entry {
    name: String,
    note: String,
    icon: Option<gio::Icon>,
    trigger: Trigger,
}

/// The program a menu entry starts.
fn from_menu(id: Option<String>, name: String, line: &str) -> Option<Trigger> {
    let args = glib::shell_parse_argv(line).ok()?;
    let args: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    if let Some(app) = args.iter().find_map(|a| a.strip_prefix("steam://rungameid/")?.parse().ok()) {
        return Some(Trigger::Steam { name, app });
    }
    // Skips "env NAME=value" in front.
    let command = args.iter().find(|a| *a != "env" && !a.ends_with("/env") && !a.contains('=') && !a.starts_with('-'))?;
    let base = |p: &std::path::Path| p.file_name().map(|n| n.to_string_lossy().to_lowercase());
    let mut programs = vec![];
    // These start everything, so only the desktop's own note tells which.
    if !["flatpak", "snap", "sh", "bash", "gtk-launch", "xdg-open"].contains(&base(command.as_ref())?.as_str()) {
        programs.extend(base(command.as_ref()));
        // Often a link to a file with the real name.
        let real = glib::find_program_in_path(command).and_then(|p| p.canonicalize().ok()).and_then(|p| base(&p));
        programs.extend(real.filter(|r| !programs.contains(r)));
    }
    Some(Trigger::Program { name, programs, desktop: id })
}

/// Everything in the app menu.
fn from_menus() -> Vec<Entry> {
    let entry = |id, name: String, line: &str, icon| Some(Entry { trigger: from_menu(id, name.clone(), line)?, name, note: "App".into(), icon });
    if host::in_flatpak() {
        return host::menu_entries().into_iter().filter_map(|e| entry(Some(e.id), e.name, &e.line, e.icon)).collect();
    }
    let shown = gio::AppInfo::all().into_iter().filter(|a| a.should_show());
    shown
        .filter_map(|a| {
            let id = a.id().map(|i| i.trim_end_matches(".desktop").to_string());
            entry(id, a.display_name().into(), &a.commandline()?.to_string_lossy(), a.icon())
        })
        .collect()
}

fn entries() -> Vec<Entry> {
    let mut all = vec![];
    let mut steam = HashSet::new();
    let game_icon = || Some(gio::ThemedIcon::new("applications-games-symbolic").upcast());
    for (name, app) in programs::steam_games(&glib::home_dir()) {
        steam.insert(app);
        all.push(Entry { trigger: Trigger::Steam { name: name.clone(), app }, name, note: "Steam game".into(), icon: game_icon() });
    }
    let mut covered = HashSet::new();
    for entry in from_menus() {
        match &entry.trigger {
            Trigger::Steam { app, .. } if steam.contains(app) => continue,
            Trigger::Program { programs, .. } => covered.extend(programs.clone()),
            _ => {}
        }
        all.push(entry);
    }
    all.sort_by_key(|e| e.name.to_lowercase());

    let mut others = vec![];
    for p in host::running() {
        if p.names.iter().any(|n| covered.contains(n)) {
            continue;
        }
        covered.extend(p.names.clone());
        let trigger = Trigger::Program { name: p.title.clone(), programs: p.names[..1].to_vec(), desktop: None };
        let icon = Some(gio::ThemedIcon::new("application-x-executable-symbolic").upcast());
        others.push(Entry { name: p.title, note: "Running now".into(), icon, trigger });
    }
    others.sort_by_key(|e| e.name.to_lowercase());
    all.extend(others);
    all
}

fn picker(done: impl Fn(Trigger) + 'static) -> adw::NavigationPage {
    let search = gtk::SearchEntry::builder().placeholder_text("Search").hexpand(true).build();
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .valign(gtk::Align::Start)
        .margin_top(6)
        .margin_bottom(18)
        .margin_start(12)
        .margin_end(12)
        .build();
    let nothing = gtk::Label::builder().label("Nothing found. Start the program, then look again.").margin_top(24).css_classes(["dim-label"]).build();
    list.set_placeholder(Some(&nothing));
    let done = Rc::new(done);
    let all = entries();
    let words: Vec<String> = all.iter().map(|e| e.name.to_lowercase()).collect();
    for e in all {
        let row = adw::ActionRow::builder().title(glib::markup_escape_text(&e.name)).subtitle(&e.note).activatable(true).title_lines(1).build();
        let icon = gtk::Image::builder().pixel_size(32).build();
        if let Some(i) = &e.icon {
            icon.set_from_gicon(i);
        }
        row.add_prefix(&icon);
        let (done, trigger) = (done.clone(), e.trigger);
        row.connect_activated(move |_| done(trigger.clone()));
        list.append(&row);
    }
    let s = search.downgrade();
    list.set_filter_func(move |row| {
        let wanted = s.upgrade().map_or(String::new(), |s| s.text().trim().to_lowercase());
        words.get(row.index() as usize).is_none_or(|w| w.contains(&wanted))
    });
    let l = list.clone();
    search.connect_search_changed(move |_| l.invalidate_filter());

    let scroller = gtk::ScrolledWindow::builder().child(&list).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
    let bar = gtk::Box::builder().margin_start(12).margin_end(12).margin_bottom(6).build();
    bar.append(&search);
    let view = adw::ToolbarView::builder().content(&scroller).build();
    view.add_top_bar(&adw::HeaderBar::builder().show_start_title_buttons(false).show_end_title_buttons(false).build());
    view.add_top_bar(&bar);
    let page = adw::NavigationPage::builder().title("Choose a Program").child(&view).build();
    page.connect_shown(move |_| {
        search.grab_focus();
    });
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_times_people_type() {
        for (text, want) in [("7pm", 19 * 60), ("7:30 PM", 19 * 60 + 30), ("12 a.m.", 0), ("12:05pm", 725), ("22:15", 1335), ("0730", 450), ("9", 540)] {
            assert_eq!(read_clock(text), Some(want), "{text}");
        }
        for text in ["", "25:00", "13pm", "0am", "8:75", "soon", "ä1"] {
            assert_eq!(read_clock(text), None, "{text}");
        }
        for m in [0, 5, 719, 720, 1439] {
            assert_eq!(read_clock(&clock(m)), Some(m));
        }
    }
}
