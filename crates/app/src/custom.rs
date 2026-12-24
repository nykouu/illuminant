//! Adding, editing and removing the user's own effects.

use crate::shader::{Inputs, Program, EXAMPLE};
use crate::state::{Change, State};
use crate::{import, library};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use illuminant_engine::media::Picture;
use illuminant_engine::settings::{Choice, Custom, CustomKind};
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

const SHADERS: [&str; 6] = ["glsl", "frag", "fs", "fsh", "shader", "txt"];

pub fn menu() -> gio::Menu {
    let menu = gio::Menu::new();
    menu.append(Some("_Video or Picture…"), Some("win.add-media"));
    menu.append(Some("_Shader File…"), Some("win.add-shader"));
    menu.append(Some("_Write or Paste a Shader…"), Some("win.new-shader"));
    menu
}

pub fn add_actions(state: &Rc<State>, window: &adw::ApplicationWindow, toasts: &adw::ToastOverlay) {
    let open = |name: &str, title: &'static str, filter: gtk::FileFilter| {
        let (st, t) = (state.clone(), toasts.clone());
        gio::ActionEntry::builder(name)
            .activate(move |w: &adw::ApplicationWindow, _, _| {
                let dialog = gtk::FileDialog::builder().title(title).default_filter(&filter).build();
                let (st, t) = (st.clone(), t.clone());
                dialog.open(Some(w), gio::Cancellable::NONE, move |file| {
                    if let Some(path) = file.ok().and_then(|f| f.path()) {
                        add_file(&st, &t, &path);
                    }
                });
            })
            .build()
    };
    let media = gtk::FileFilter::new();
    media.set_name(Some("Videos and Pictures"));
    media.add_mime_type("video/*");
    media.add_mime_type("image/*");
    let shaders = gtk::FileFilter::new();
    shaders.set_name(Some("Shaders"));
    SHADERS.iter().for_each(|s| shaders.add_suffix(s));
    let st = state.clone();
    let new = gio::ActionEntry::builder("new-shader").activate(move |w: &adw::ApplicationWindow, _, _| edit_shader(&st, w, None, "My Shader", EXAMPLE)).build();
    let add = [open("add-media", "Add Video or Picture", media), open("add-shader", "Add Shader", shaders), new];
    window.add_action_entries(add);
}

fn say(toasts: &adw::ToastOverlay, text: &str) {
    let toast = adw::Toast::new(text);
    toast.set_use_markup(false);
    toasts.add_toast(toast);
}

/// Adds the effect to the list and plays it.
fn finish(state: &Rc<State>, id: String, name: String, kind: CustomKind) {
    state.change(Change::Light, |s| {
        s.effect = Choice::Custom(id.clone());
        s.lights = true;
        s.custom.push(Custom { id, name, kind });
    });
}

pub fn add_file(state: &Rc<State>, toasts: &adw::ToastOverlay, path: &Path) {
    let name = path.file_stem().map_or("Custom".into(), |n| n.to_string_lossy().replace(['_', '-'], " ").trim().to_string());
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    if SHADERS.contains(&ext.as_str()) {
        let source = match std::fs::metadata(path).map(|m| m.len()) {
            Ok(size) if size < 1 << 20 => std::fs::read_to_string(path).map_err(|e| e.to_string()),
            Ok(_) => Err("the file is too large".into()),
            Err(e) => Err(e.to_string()),
        };
        // Straight to the editor, which shows how it looks or what's wrong.
        return match source {
            Ok(source) => edit_shader(state, toasts, None, &name, &source),
            Err(e) => say(toasts, &format!("Couldn’t read “{name}”: {e}")),
        };
    }

    let busy = adw::Toast::builder().title(format!("Adding “{name}”…")).timeout(0).use_markup(false).build();
    toasts.add_toast(busy.clone());
    let (tell, told) = async_channel::bounded(1);
    let file = path.to_path_buf();
    std::thread::spawn(move || {
        let _ = tell.send_blocking(import::media(&file));
    });
    let (st, toasts) = (state.clone(), toasts.clone());
    glib::spawn_future_local(async move {
        let result = told.recv().await.unwrap_or(Err("something went wrong".into()));
        busy.dismiss();
        let saved = result.and_then(|(film, cut)| {
            let id = st.settings().new_custom_id();
            st.library.save_film(&id, &film).map_err(|e| e.to_string())?;
            Ok((id, cut))
        });
        match saved {
            Ok((id, cut)) => {
                finish(&st, id, name, CustomKind::Film);
                if cut {
                    say(&toasts, &library::too_long());
                }
            }
            Err(e) => say(&toasts, &format!("Couldn’t add “{name}”: {e}")),
        }
    });
}

/// Shown above the sliders while a custom effect plays.
pub fn controls(state: &Rc<State>) -> gtk::Box {
    let column = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    let name = adw::EntryRow::builder().title("Name").show_apply_button(true).build();
    list.append(&name);
    let problem = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["error"]).build();
    let edit = gtk::Button::with_label("Edit Shader…");
    let delete = gtk::Button::with_label("Delete Effect…");
    list.set_margin_bottom(6);
    column.append(&list);
    column.append(&problem);
    column.append(&edit);
    column.append(&delete);

    let current = |st: &State| match &st.settings().effect {
        Choice::Custom(id) => st.settings().custom(id).cloned(),
        _ => None,
    };
    let st = state.clone();
    name.connect_apply(move |r| {
        let text = r.text().trim().to_string();
        if let (Some(c), false) = (current(&st), text.is_empty()) {
            st.change(Change::Light, |s| s.custom.iter_mut().filter(|x| x.id == c.id).for_each(|x| x.name = text.clone()));
        }
    });
    let st = state.clone();
    edit.connect_clicked(move |b| {
        if let Some(c) = current(&st) {
            edit_shader(&st, b, Some(c.id.clone()), &c.name, &st.library.shader_source(&c.id));
        }
    });
    let st = state.clone();
    delete.connect_clicked(move |b| {
        let Some(c) = current(&st) else { return };
        let used = Choice::Custom(c.id.clone());
        let scenes = st.settings().scenes.iter().filter(|s| s.effect == used).count();
        let mut body = match c.kind {
            CustomKind::Film => "The original file is not touched.",
            CustomKind::Shader => "Its source is deleted as well.",
        }
        .to_string();
        if scenes > 0 {
            body += &format!(" {scenes} scene{} using it will be deleted too.", if scenes == 1 { "" } else { "s" });
        }
        let dialog =
            adw::AlertDialog::builder().heading(format!("Delete “{}”?", c.name)).body(body).close_response("cancel").default_response("cancel").build();
        dialog.add_responses(&[("cancel", "_Cancel"), ("delete", "_Delete")]);
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        let st = st.clone();
        dialog.connect_response(Some("delete"), move |_, _| {
            st.change(Change::Light, |s| s.forget_custom(&c.id));
            st.library.delete(&c);
        });
        dialog.present(Some(b));
    });

    let (st, c) = (state.clone(), column.clone());
    let shown: RefCell<Option<Custom>> = RefCell::default();
    let update = move || {
        let now = current(&st);
        c.set_visible(now.is_some());
        let Some(custom) = now else {
            shown.take();
            return;
        };
        let why = st.library.problem(&custom.id);
        problem.set_visible(why.is_some());
        problem.set_label(why.as_ref().map_or("", |_| "This shader has a problem. Edit it to see what’s wrong."));
        edit.set_visible(custom.kind == CustomKind::Shader);
        if shown.borrow().as_ref() != Some(&custom) {
            // Keeps the apply button from showing up.
            name.set_show_apply_button(false);
            name.set_text(&custom.name);
            name.set_show_apply_button(true);
            *shown.borrow_mut() = Some(custom);
        }
    };
    update();
    state.on_change(move |c| {
        if c == Change::Light {
            update();
        }
    });
    column
}

fn texture(p: &Picture) -> gdk::MemoryTexture {
    let bytes = glib::Bytes::from(&p.rgb);
    gdk::MemoryTexture::new(p.w as i32, p.h as i32, gdk::MemoryFormat::R8g8b8, &bytes, p.w * 3)
}

/// `id` is `None` for a new shader.
fn edit_shader(state: &Rc<State>, parent: &impl IsA<gtk::Widget>, id: Option<String>, name: &str, source: &str) {
    let dialog = adw::Dialog::builder().title(if id.is_some() { "Edit Shader" } else { "New Shader" }).content_width(760).content_height(720).build();
    let cancel = gtk::Button::with_mnemonic("_Cancel");
    let save = gtk::Button::builder().label("_Save").use_underline(true).css_classes(["suggested-action"]).build();
    let header = adw::HeaderBar::builder().show_start_title_buttons(false).show_end_title_buttons(false).build();
    header.pack_start(&cancel);
    header.pack_end(&save);

    let title = adw::EntryRow::builder().title("Name").text(name).build();
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    list.append(&title);
    let preview = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).css_classes(["stage"]).overflow(gtk::Overflow::Hidden).build();
    // As an overlay, the picture doesn't ask for its own height.
    let preview_box = gtk::Overlay::builder().child(&gtk::Box::builder().height_request(180).build()).build();
    preview_box.add_overlay(&preview);
    preview.update_property(&[gtk::accessible::Property::Label("Preview")]);
    let text = gtk::TextView::builder()
        .monospace(true)
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(12)
        .bottom_margin(12)
        .left_margin(12)
        .right_margin(12)
        .css_classes(["shader-text", "monospace"])
        .build();
    text.update_property(&[gtk::accessible::Property::Label("Shader source")]);
    text.buffer().set_text(source);
    text.buffer().place_cursor(&text.buffer().start_iter());
    let scroller = gtk::ScrolledWindow::builder().child(&text).vexpand(true).css_classes(["card"]).overflow(gtk::Overflow::Hidden).build();
    let error = gtk::Label::builder().xalign(0.0).wrap(true).selectable(true).css_classes(["error", "monospace"]).lines(5).build();
    error.set_ellipsize(gtk::pango::EllipsizeMode::End);
    let column =
        gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).margin_top(12).margin_bottom(12).margin_start(12).margin_end(12).build();
    column.append(&list);
    column.append(&preview_box);
    column.append(&scroller);
    column.append(&error);
    let view = adw::ToolbarView::builder().content(&column).build();
    view.add_top_bar(&header);
    dialog.set_child(Some(&view));

    // Compiles shortly after typing stops.
    let program: Rc<RefCell<Option<Program>>> = Rc::default();
    let works = Rc::new(std::cell::Cell::new(false));
    let read = |b: &gtk::TextBuffer| b.text(&b.start_iter(), &b.end_iter(), false).to_string();
    let compile = {
        let (st, program, works, save, title, buffer) = (state.clone(), program.clone(), works.clone(), save.clone(), title.clone(), text.buffer());
        move || {
            let result = st.library.renderer().and_then(|r| r.compile(&read(&buffer)));
            works.set(result.is_ok());
            error.set_visible(result.is_err());
            match result {
                Ok(new) => {
                    if let (Some(old), Ok(r)) = (program.borrow_mut().replace(new), st.library.renderer()) {
                        r.forget(old);
                    }
                }
                Err(e) => error.set_label(&e),
            }
            save.set_sensitive(works.get() && !title.text().trim().is_empty());
        }
    };
    compile();
    let waiting: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
    text.buffer().connect_changed(move |_| {
        if let Some(old) = waiting.borrow_mut().take() {
            old.remove();
        }
        let (compile, done) = (compile.clone(), waiting.clone());
        let source = glib::timeout_add_local_once(Duration::from_millis(350), move || {
            done.borrow_mut().take();
            compile();
        });
        *waiting.borrow_mut() = Some(source);
    });
    let (s, w) = (save.clone(), works.clone());
    title.connect_changed(move |t| s.set_sensitive(w.get() && !t.text().trim().is_empty()));

    let (st, d, held) = (state.clone(), dialog.downgrade(), program.clone());
    let (started, mut frame) = (Instant::now(), 0);
    let mut resume = started;
    glib::timeout_add_local(Duration::from_millis(33), move || {
        if d.upgrade().is_none_or(|d| d.root().is_none()) && frame > 0 {
            if let (Some(p), Ok(r)) = (held.borrow_mut().take(), st.library.renderer()) {
                r.forget(p);
            }
            return glib::ControlFlow::Break;
        }
        frame += 1;
        let now = Instant::now();
        if let (true, Some(p), Ok(r)) = (now >= resume, &*held.borrow(), st.library.renderer()) {
            let colors = library::shader_colors(&st.settings().tuning());
            preview.set_paintable(Some(&texture(&r.render(p, &Inputs { time: started.elapsed().as_secs_f32(), frame, colors }))));
            let took = now.elapsed();
            if took > Duration::from_millis(16) {
                resume = Instant::now() + took * 3;
            }
        }
        glib::ControlFlow::Continue
    });

    let d = dialog.clone();
    cancel.connect_clicked(move |_| {
        d.close();
    });
    let (st, d, buffer) = (state.clone(), dialog.downgrade(), text.buffer());
    save.connect_clicked(move |b| {
        // The text may have changed since it was last tried.
        let source = read(&buffer);
        match st.library.renderer().and_then(|r| r.compile(&source).map(|p| r.forget(p))) {
            Ok(()) => {}
            Err(_) => return b.set_sensitive(false),
        }
        let target = id.clone().unwrap_or_else(|| st.settings().new_custom_id());
        if let Err(e) = st.library.save_shader(&target, &source) {
            b.set_tooltip_text(Some(&format!("Couldn’t save: {e}")));
            return b.set_sensitive(false);
        }
        let name = title.text().trim().to_string();
        match &id {
            None => finish(&st, target, name, CustomKind::Shader),
            Some(id) => st.change(Change::Light, |s| s.custom.iter_mut().filter(|c| c.id == *id).for_each(|c| c.name = name.clone())),
        }
        if let Some(d) = d.upgrade() {
            d.close();
        }
    });
    dialog.present(Some(parent));
    if name == "My Shader" {
        text.grab_focus();
    }
}
