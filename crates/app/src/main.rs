mod accent;
mod custom;
mod desk;
mod devices_page;
mod effects_page;
mod feeds;
mod gamemode;
mod games;
mod home;
mod host;
mod import;
mod layout_page;
mod library;
mod listen;
mod network_page;
mod profiles;
mod scenes_page;
mod screen;
mod screencast;
mod screencopy;
mod shader;
mod sleep;
mod state;
mod tray;
mod window;

use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::RefCell;
use std::rc::Rc;

pub const APP_ID: &str = "io.github.nykouu.Illuminant";

fn main() -> glib::ExitCode {
    // Before GTK, so that it works without a display.
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("illuminant {}", env!("CARGO_PKG_VERSION"));
        return glib::ExitCode::SUCCESS;
    }
    glib::set_application_name("Illuminant");
    host::take_over_settings();
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.set_option_context_summary(Some("Control RGB lighting"));
    app.add_main_option("background", b'b'.into(), glib::OptionFlags::NONE, glib::OptionArg::None, "Start with the lights only, without a window", None);
    let hidden = Rc::new(std::cell::Cell::new(false));
    let flag = hidden.clone();
    app.connect_handle_local_options(move |_, options| {
        flag.set(options.contains("background"));
        std::ops::ControlFlow::Continue(())
    });

    // Built on first activation, then kept: closing the window only hides it.
    let main: Rc<RefCell<Option<Rc<window::Main>>>> = Rc::default();
    let slot = main.clone();
    app.connect_activate(move |app| {
        if slot.borrow().is_none() {
            *slot.borrow_mut() = Some(window::Main::new(app));
        }
        if !hidden.replace(false) {
            slot.borrow().as_ref().unwrap().show();
        }
    });
    app.connect_shutdown(move |_| {
        if let Some(main) = main.borrow_mut().take() {
            main.state.shut_down();
        }
    });
    app.connect_startup(|app| {
        // Logging out or Ctrl+C in a terminal also puts the lights back.
        for signal in [2, 15] {
            let app = app.clone();
            glib_unix::unix_signal_add_local(signal, move || {
                app.quit();
                glib::ControlFlow::Break
            });
        }
        let css = gtk::CssProvider::new();
        css.load_from_string(include_str!("style.css"));
        gtk::style_context_add_provider_for_display(&gtk::gdk::Display::default().expect("a display"), &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        gtk::Window::set_default_icon_name(APP_ID);
    });
    let quit = gio::ActionEntry::builder("quit").activate(|app: &adw::Application, _, _| app.quit()).build();
    app.add_action_entries([quit]);
    app.set_accels_for_action("app.quit", &["<Control>q"]);
    app.set_accels_for_action("window.close", &["<Control>w"]);
    app.set_accels_for_action("win.preferences", &["<Control>comma"]);
    app.run()
}
