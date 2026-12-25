use crate::host::{self, Access};
use crate::state::{openrgb_installed, openrgb_running, Change, State};
use crate::{custom, devices_page, effects_page, layout_page, network_page, scenes_page, tray, APP_ID};
use adw::prelude::*;
use gtk::{gio, glib};
use illuminant_engine::session::Status;
use std::path::PathBuf;
use std::rc::Rc;

pub struct Main {
    pub state: Rc<State>,
    window: adw::ApplicationWindow,
}

impl Main {
    pub fn new(app: &adw::Application) -> Rc<Main> {
        let state = State::new();
        crate::sleep::follow(&state);
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Illuminant")
            .default_width(1040)
            .default_height(700)
            .width_request(360)
            .height_request(400)
            .build();
        // Closing hides the window, so the app must not end with it.
        std::mem::forget(app.hold());

        let nav = adw::NavigationView::new();
        let toasts = adw::ToastOverlay::new();
        let views = adw::ViewStack::new();
        let v = views.clone();
        let effects = effects_page::build(&state, &toasts, move || v.set_visible_child_name("devices"));
        let layout = layout_page::build(&state);
        let devices = devices_page::build(&state, &nav);
        let scenes = scenes_page::build(&state, &toasts);
        views.add_titled_with_icon(&effects, Some("effects"), "Effects", "starred-symbolic");
        views.add_titled_with_icon(&layout, Some("layout"), "Layout", "view-grid-symbolic");
        views.add_titled_with_icon(&devices, Some("devices"), "Devices", "computer-symbolic");
        views.add_titled_with_icon(&scenes, Some("scenes"), "Scenes", "user-bookmarks-symbolic");

        // Header
        let header = adw::HeaderBar::new();
        let lights = gtk::Switch::builder().valign(gtk::Align::Center).tooltip_text("Lights").build();
        lights.update_property(&[gtk::accessible::Property::Label("Lights")]);
        let lights_label = gtk::Label::builder().css_classes(["heading"]).width_chars(3).xalign(0.0).build();
        let lights_box = gtk::Box::builder().spacing(9).margin_start(6).build();
        lights_box.append(&lights);
        lights_box.append(&lights_label);
        header.pack_start(&lights_box);
        let st = state.clone();
        lights.connect_active_notify(move |s| {
            if !st.is_quiet() {
                let on = s.is_active();
                st.change(Change::Light, |s| s.lights = on);
            }
        });
        let switcher = adw::ViewSwitcher::builder().stack(&views).policy(adw::ViewSwitcherPolicy::Wide).build();
        header.set_title_widget(Some(&switcher));
        let menu = gio::Menu::new();
        let first = gio::Menu::new();
        first.append(Some("_Preferences"), Some("win.preferences"));
        first.append(Some("_About Illuminant"), Some("win.about"));
        menu.append_section(None, &first);
        let last = gio::Menu::new();
        last.append(Some("_Quit"), Some("app.quit"));
        menu.append_section(None, &last);
        header.pack_end(&gtk::MenuButton::builder().icon_name("open-menu-symbolic").tooltip_text("Main Menu").menu_model(&menu).primary(true).build());
        let settings_button = gtk::ToggleButton::builder().icon_name("sidebar-show-right-symbolic").tooltip_text("Settings").visible(false).build();
        header.pack_end(&settings_button);

        // Setup hint and connection problems
        let banner = adw::Banner::builder().title("The fan hub needs to know how many fans it has").button_label("Set Up").build();
        let (st, n) = (state.clone(), nav.clone());
        banner.connect_button_clicked(move |_| {
            if let Some(i) = st.items().iter().find(|i| i.needs_fans()) {
                devices_page::open(&st, &n, &i.key);
            }
        });
        let start = gtk::Button::builder().label("Start OpenRGB").halign(gtk::Align::Center).css_classes(["pill", "suggested-action"]).build();
        let net = gtk::Button::builder().label("Add Network Lights…").halign(gtk::Align::Center).css_classes(["pill"]).build();
        let st = state.clone();
        net.connect_clicked(move |b| network_page::add(&st, b));
        let allow = gtk::Button::builder().label("Allow Access…").halign(gtk::Align::Center).css_classes(["pill", "suggested-action"]).build();
        let choices = gtk::Box::new(gtk::Orientation::Vertical, 12);
        choices.append(&allow);
        choices.append(&start);
        choices.append(&net);
        let problem = adw::StatusPage::builder().child(&choices).build();
        // Shown above the pages while something is missing
        let notice = adw::Banner::new("");
        let ask: Rc<dyn Fn()> = {
            let (st, t) = (state.clone(), toasts.clone());
            Rc::new(move || {
                let (st, t) = (st.clone(), t.clone());
                glib::spawn_future_local(async move {
                    let text = match st.allow_access().await {
                        Ok(()) => "Device access is set up".to_string(),
                        Err(Some(e)) => e,
                        Err(None) => return,
                    };
                    let toast = adw::Toast::new(&text);
                    toast.set_use_markup(false);
                    t.add_toast(toast);
                });
            })
        };
        let a = ask.clone();
        allow.connect_clicked(move |_| a());
        let (st, t) = (state.clone(), toasts.clone());
        notice.connect_button_clicked(move |_| {
            if st.status() == Status::Offline {
                if let Err(e) = st.start_server() {
                    t.add_toast(adw::Toast::new(&format!("Couldn’t start OpenRGB: {}", e.message())));
                }
            } else {
                ask();
            }
        });
        let spinner = gtk::Spinner::builder().spinning(true).width_request(32).height_request(32).halign(gtk::Align::Center).build();
        let waiting = adw::StatusPage::builder().title("Looking for Devices").child(&spinner).build();
        let page = waiting.clone();
        let body = gtk::Stack::builder().vexpand(true).transition_type(gtk::StackTransitionType::Crossfade).build();
        body.add_named(&waiting, Some("waiting"));
        body.add_named(&problem, Some("problem"));
        body.add_named(&views, Some("views"));
        let b = body.clone();
        let (st, t) = (state.clone(), toasts.clone());
        start.connect_clicked(move |_| match st.start_server() {
            Ok(()) => {
                waiting.set_title("Starting OpenRGB");
                b.set_visible_child_name("waiting")
            }
            Err(e) => t.add_toast(adw::Toast::new(&format!("Couldn’t start OpenRGB: {}", e.message()))),
        });

        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&banner);
        content.append(&notice);
        content.append(&body);
        toasts.set_child(Some(&content));
        let toolbar = adw::ToolbarView::builder().content(&toasts).top_bar_style(adw::ToolbarStyle::RaisedBorder).build();
        toolbar.add_top_bar(&header);
        let bottom = adw::ViewSwitcherBar::builder().stack(&views).build();
        toolbar.add_bottom_bar(&bottom);
        nav.add(&adw::NavigationPage::builder().title("Illuminant").child(&toolbar).build());
        window.set_content(Some(&nav));

        // Narrow windows: pages at the bottom, settings slide over.
        let narrow = adw::Breakpoint::new(adw::BreakpointCondition::parse("max-width: 760sp").unwrap());
        for split in [&effects, &layout] {
            narrow.add_setter(split, "collapsed", Some(&true.to_value()));
            narrow.add_setter(split, "show-sidebar", Some(&false.to_value()));
        }
        narrow.add_setter(&settings_button, "visible", Some(&true.to_value()));
        narrow.add_setter(&bottom, "reveal", Some(&true.to_value()));
        narrow.add_setter(&header, "show-title", Some(&false.to_value()));
        narrow.add_setter(&lights_label, "visible", Some(&false.to_value()));
        let st = state.clone();
        narrow.connect_apply(move |_| st.set_narrow(true));
        let st = state.clone();
        narrow.connect_unapply(move |_| st.set_narrow(false));
        window.add_breakpoint(narrow);
        for split in [&effects, &layout] {
            let s = split.clone();
            settings_button.connect_toggled(move |b| {
                if s.is_collapsed() && s.shows_sidebar() != b.is_active() {
                    s.set_show_sidebar(b.is_active() && s.is_mapped());
                }
            });
            let b = settings_button.clone();
            split.connect_show_sidebar_notify(move |s| {
                if s.is_collapsed() && s.is_mapped() {
                    b.set_active(s.shows_sidebar());
                }
            });
        }
        let b = settings_button.clone();
        views.connect_visible_child_notify(move |v| {
            b.set_active(false);
            b.set_sensitive(matches!(v.visible_child_name().as_deref(), Some("effects" | "layout")));
        });

        // Follow the state
        let st = state.clone();
        let update = move |c: Change| {
            {
                let s = st.settings();
                lights.set_active(s.lights);
                lights_label.set_label(if s.lights { "On" } else { "Off" });
            }
            if c != Change::Devices {
                return;
            }
            let status = st.status();
            let online = status == Status::Online;
            // Network lights keep the pages open even while they're away.
            let any = !st.items().is_empty() || !st.settings().network.is_empty();
            lights_box.set_visible(any);
            allow.set_visible(false);
            // Both only matter for lights inside the computer.
            let access = st.access().filter(|a| *a != Access::Ready && online);
            let offline = status == Status::Offline && any && openrgb_installed() && !st.is_starting();
            notice.set_revealed(any && (access.is_some() || offline));
            if offline {
                notice.set_title("OpenRGB isn’t running, so only network lights are here");
                notice.set_button_label(Some("Start"));
            } else if let Some(a) = access {
                notice.set_title(match a {
                    Access::Outdated => "Device access is from an older version. Newer devices may be missing.",
                    _ => "Illuminant isn’t allowed to reach all devices in this computer yet",
                });
                notice.set_button_label(Some(if a == Access::Outdated { "Update…" } else { "Allow…" }));
            }
            banner.set_revealed(online && st.items().iter().any(|i| i.needs_fans()));
            match status {
                _ if any => body.set_visible_child_name("views"),
                Status::Online if access.is_some() => {
                    problem.set_icon_name(Some("system-lock-screen-symbolic"));
                    problem.set_title("Allow Access to Your Lights");
                    problem.set_description(Some(
                        "This asks for your password once. It lets you use the lighting devices in this computer without being an administrator.",
                    ));
                    start.set_visible(false);
                    allow.set_visible(true);
                    body.set_visible_child_name("problem");
                }
                Status::Online => {
                    problem.set_icon_name(Some("computer-symbolic"));
                    problem.set_title("No Devices Found");
                    problem.set_description(Some("No lights were found in this computer yet"));
                    start.set_visible(false);
                    body.set_visible_child_name("problem");
                }
                Status::Connecting => body.set_visible_child_name("waiting"),
                Status::Offline if st.is_starting() => {
                    page.set_title("Starting OpenRGB");
                    body.set_visible_child_name("waiting");
                }
                Status::Offline => {
                    let installed = openrgb_installed();
                    let open = openrgb_running();
                    problem.set_icon_name(Some("network-offline-symbolic"));
                    problem.set_title(match (installed, open) {
                        (_, true) => "OpenRGB Is Not Answering",
                        (true, _) => "OpenRGB Is Not Running",
                        _ => "OpenRGB Is Missing",
                    });
                    problem.set_description(Some(if open {
                        "It is open, but its SDK server is off. Start the server there, or close OpenRGB and Illuminant starts its own."
                    } else if installed {
                        "Illuminant uses it to talk to the lights"
                    } else {
                        "Illuminant uses it to talk to the lights. Build Illuminant’s own copy with openrgb/build.sh, or install OpenRGB 1.0 or later."
                    }));
                    start.set_visible(installed && !open);
                    body.set_visible_child_name("problem");
                }
                Status::Failed(why) => {
                    problem.set_icon_name(Some("dialog-error-symbolic"));
                    problem.set_title("Can’t Use OpenRGB");
                    problem.set_description(Some(&glib::markup_escape_text(&why)));
                    start.set_visible(false);
                    body.set_visible_child_name("problem");
                }
            }
        };
        state.quietly(|| update(Change::Light));
        state.on_change(update);

        let st = state.clone();
        let a = app.clone();
        window.connect_close_request(move |w| {
            if !st.settings().background {
                a.quit();
                return glib::Propagation::Proceed;
            }
            w.set_visible(false);
            if !st.settings().background_explained {
                st.change(Change::Layout, |s| s.background_explained = true);
                let note = gio::Notification::new("Lights Stay On");
                note.set_body(Some("Illuminant keeps running after its window is closed. Open it again to change the lights or quit."));
                a.send_notification(Some("background"), &note);
            }
            glib::Propagation::Stop
        });

        tray::follow(&state, app, &window);
        custom::add_actions(&state, &window, &toasts);
        let st = state.clone();
        let prefs = gio::ActionEntry::builder("preferences").activate(move |w: &adw::ApplicationWindow, _, _| preferences(&st, w)).build();
        let about = gio::ActionEntry::builder("about")
            .activate(|w: &adw::ApplicationWindow, _, _| {
                adw::AboutDialog::builder()
                    .application_name("Illuminant")
                    .application_icon(APP_ID)
                    .developer_name("nykouu")
                    .version(env!("CARGO_PKG_VERSION"))
                    .comments("Control RGB lighting. Built on OpenRGB.")
                    .license_type(gtk::License::Gpl30)
                    .build()
                    .present(Some(w));
            })
            .build();
        window.add_action_entries([prefs, about]);
        Rc::new(Main { state, window })
    }

    pub fn show(&self) {
        self.window.present();
    }
}

fn autostart_file() -> PathBuf {
    // A Flatpak has its own settings folder, but not its own login.
    let config = if host::in_flatpak() { glib::home_dir().join(".config") } else { glib::user_config_dir() };
    config.join("autostart").join(format!("{APP_ID}.desktop"))
}

fn set_autostart(on: bool) -> std::io::Result<()> {
    let file = autostart_file();
    if !on {
        return match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    // An AppImage runs from a folder that is gone after it quits.
    let exe = match std::env::var_os("APPIMAGE") {
        Some(file) => PathBuf::from(file),
        None => std::env::current_exe()?,
    };
    // Inside quotes, these need a backslash in a desktop file.
    let mut quoted = String::new();
    for c in exe.to_string_lossy().chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            quoted.push_str(if c == '\\' { "\\\\\\" } else { "\\\\" });
        }
        quoted.push(c);
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let command = if host::in_flatpak() { format!("flatpak run {APP_ID}") } else { format!("\"{quoted}\"") };
    let text = format!(
        "[Desktop Entry]\nType=Application\nName=Illuminant\nComment=Control RGB lighting\nIcon={APP_ID}\nExec={command} --background\nX-GNOME-Autostart-enabled=true\n"
    );
    std::fs::write(file, text)
}

fn preferences(state: &Rc<State>, window: &adw::ApplicationWindow) {
    let page = adw::PreferencesPage::new();
    let group = adw::PreferencesGroup::builder().title("Background").build();
    let keep = adw::SwitchRow::builder()
        .title("Keep Lights Running")
        .subtitle("Effects keep playing after the window is closed")
        .active(state.settings().background)
        .build();
    let st = state.clone();
    keep.connect_active_notify(move |r| {
        let on = r.is_active();
        st.change(Change::Layout, |s| s.background = on);
    });
    let login =
        adw::SwitchRow::builder().title("Start at Login").subtitle("Turns the lights on without opening a window").active(autostart_file().exists()).build();
    let dialog = adw::PreferencesDialog::new();
    let d = dialog.downgrade();
    login.connect_active_notify(move |r| {
        if let (Err(e), Some(d)) = (set_autostart(r.is_active()), d.upgrade()) {
            d.add_toast(adw::Toast::new(&format!("Couldn’t change this: {e}")));
        }
    });
    group.add(&keep);
    group.add(&login);
    let tray = adw::SwitchRow::builder().title("Tray Icon").active(state.settings().tray).build();
    let st = state.clone();
    tray.connect_active_notify(move |r| {
        let on = r.is_active();
        st.change(Change::Layout, |s| s.tray = on);
    });
    let explain = {
        let (st, row) = (state.clone(), tray.downgrade());
        move || {
            let Some(row) = row.upgrade() else { return glib::ControlFlow::Break };
            row.set_subtitle(match st.tray_shown.get() {
                Some(false) => "This desktop isn’t showing tray icons right now",
                _ => "Opens Illuminant and switches lights and scenes",
            });
            if row.root().is_some() {
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        }
    };
    explain();
    group.add(&tray);
    page.add(&group);
    let group = adw::PreferencesGroup::builder().title("OpenRGB").build();
    let auto = adw::SwitchRow::builder()
        .title("Start Automatically")
        .subtitle("Runs OpenRGB in the background when it isn’t open yet, and closes it on quit")
        .active(state.settings().start_openrgb)
        .build();
    let st = state.clone();
    auto.connect_active_notify(move |r| {
        let on = r.is_active();
        st.change(Change::Layout, |s| s.start_openrgb = on);
    });
    group.add(&auto);
    if let Some(access) = state.access().filter(|_| state.runs_own_openrgb()) {
        let row = adw::ActionRow::builder().title("Device Access").build();
        if access == Access::Ready {
            row.set_subtitle(&match host::undo_access() {
                Some(command) => format!("Set up. To take it back, run: {command}"),
                None => "Set up by your system’s package".to_string(),
            });
            row.set_subtitle_selectable(true);
        } else {
            row.set_subtitle("Lets you use the lighting devices in this computer. Asks for your password.");
            let button = gtk::Button::builder().label("Allow…").valign(gtk::Align::Center).build();
            row.add_suffix(&button);
            let (st, d) = (state.clone(), dialog.downgrade());
            button.connect_clicked(move |b| {
                let (st, d, b) = (st.clone(), d.clone(), b.clone());
                glib::spawn_future_local(async move {
                    match (st.allow_access().await, d.upgrade()) {
                        (Ok(()), _) => b.set_visible(false),
                        (Err(Some(e)), Some(d)) => d.add_toast(adw::Toast::builder().title(e).use_markup(false).build()),
                        _ => {}
                    }
                });
            });
        }
        group.add(&row);
    }
    page.add(&group);
    page.add(&crate::home::section(state));
    dialog.add(&page);
    dialog.present(Some(window));
    // The tray can come and go while this is open.
    glib::timeout_add_local(std::time::Duration::from_millis(500), explain);
}
