//! The GTK 4 window: the same as the terminal interface, with a mouse. It too is drawn in the
//! scheme being made, so it previews the rice. Built only with `--features gui`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use gtk4 as gtk;

use crate::apps::{APPS, App};
use crate::color::Rgb;
use crate::extract::Backend;
use crate::scheme::{Ansi, Mode, Scheme};
use crate::session::Session;

struct Ui {
    s: RefCell<Session>,
    window: gtk::ApplicationWindow,
    picture: gtk::Picture,
    palette: gtk::DrawingArea,
    css: gtk::CssProvider,
    checks: Vec<gtk::CheckButton>,
    notes: Vec<gtk::Label>,
    states: Vec<gtk::Label>,
    status: gtk::Label,
    count: gtk::Label,
    /// set while the code (not the user) ticks boxes
    quiet: Cell<bool>,
}

/// Can GTK open the display? (DISPLAY can be set with nothing behind it: ssh -X gone, a tty)
pub fn available() -> bool {
    gtk::init().is_ok()
}

pub fn run(s: Session) -> anyhow::Result<()> {
    let app = gtk::Application::builder().application_id("io.github.beamyyl.vpaper").flags(gio::ApplicationFlags::NON_UNIQUE).build();
    let session = RefCell::new(Some(s));
    app.connect_activate(move |app| {
        if let Some(s) = session.borrow_mut().take() {
            build(app, s);
        }
    });
    // vpaper's own options were read already: GTK gets none
    let code = app.run_with_args::<&str>(&[]);
    if code != glib::ExitCode::SUCCESS {
        anyhow::bail!("the window couldn't open (try --tui)");
    }
    Ok(())
}

fn hex(c: Rgb) -> String {
    c.hex()
}

fn css(s: &Scheme) -> String {
    format!(
        "window, .main {{ background-color: {bg}; color: {fg}; }}
headerbar {{ background: {surface}; color: {fg}; box-shadow: none; border-bottom: 1px solid {overlay}; }}
list, row, .view {{ background-color: transparent; color: {fg}; }}
row:hover {{ background-color: {surface}; }}
.card {{ background-color: {surface}; border-radius: 12px; border: 1px solid {overlay}; }}
.title {{ color: {primary}; font-weight: bold; }}
.dim-label, .note {{ color: {muted}; opacity: 1; }}
.installed {{ color: {green}; }}
.riced {{ color: {tertiary}; }}
.config {{ color: {secondary}; }}
.ok {{ color: {green}; }}
.bad {{ color: {red}; }}
button {{ background: {overlay}; color: {fg}; border: none; box-shadow: none; }}
button:hover {{ background: mix({overlay}, {primary}, 0.25); }}
button.suggested-action {{ background: {primary}; color: {bg}; font-weight: bold; }}
button.destructive-action {{ background: {surface}; color: {red}; }}
checkbutton check {{ background: {surface}; border: 1px solid {overlay}; color: {bg}; }}
checkbutton check:checked {{ background: {primary}; border-color: {primary}; }}
scale trough {{ background: {overlay}; }}
scale highlight {{ background: {primary}; }}
scale slider {{ background: {fg}; }}
dropdown > button {{ background: {overlay}; }}
popover contents, popover arrow {{ background: {surface}; color: {fg}; }}
popover row:selected {{ background: {overlay}; }}
.status {{ color: {secondary}; }}
",
        bg = hex(s.background),
        surface = hex(s.surface),
        overlay = hex(s.overlay),
        fg = hex(s.foreground),
        muted = hex(s.muted),
        primary = hex(s.primary),
        secondary = hex(s.secondary),
        tertiary = hex(s.tertiary),
        green = hex(s.ansi[2]),
        red = hex(s.ansi[1]),
    )
}

fn label(text: &str, class: Option<&str>) -> gtk::Label {
    let l = gtk::Label::builder().label(text).xalign(0.0).build();
    if let Some(c) = class {
        l.add_css_class(c);
    }
    l
}

fn build(app: &gtk::Application, s: Session) {
    let window = gtk::ApplicationWindow::builder().application(app).title("vpaper").default_width(1040).default_height(760).build();

    // header: what's done with it
    let header = gtk::HeaderBar::new();
    let rice_btn = gtk::Button::with_label("Rice");
    rice_btn.add_css_class("suggested-action");
    let restore_btn = gtk::Button::with_label("Restore…");
    restore_btn.add_css_class("destructive-action");
    let image_btn = gtk::Button::with_label("Picture…");
    header.pack_end(&rice_btn);
    header.pack_end(&restore_btn);
    header.pack_start(&image_btn);
    window.set_titlebar(Some(&header));

    let root = gtk::Box::new(gtk::Orientation::Vertical, 12);
    root.add_css_class("main");
    root.set_margin_top(14);
    root.set_margin_bottom(10);
    root.set_margin_start(14);
    root.set_margin_end(14);

    // top: the picture, and what came out of it
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let picture = gtk::Picture::for_filename(&s.image);
    picture.set_content_fit(gtk::ContentFit::Cover);
    picture.set_size_request(340, 270);
    picture.add_css_class("card");
    picture.set_overflow(gtk::Overflow::Hidden);
    let palette = gtk::DrawingArea::new();
    palette.set_hexpand(true);
    palette.set_size_request(480, 270);
    let pal_card = gtk::Box::new(gtk::Orientation::Vertical, 0);
    pal_card.add_css_class("card");
    pal_card.set_hexpand(true);
    pal_card.append(&palette);
    top.append(&picture);
    top.append(&pal_card);
    root.append(&top);

    // how
    let controls = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    let backend = gtk::DropDown::from_strings(&Backend::ALL.map(|b| b.name()));
    backend.set_selected(Backend::ALL.iter().position(|b| *b == s.backend).unwrap_or(0) as u32);
    backend.set_tooltip_text(Some("how colors are taken from the picture"));
    let mode = gtk::DropDown::from_strings(&["dark", "light"]);
    mode.set_selected(if s.opts.mode == Mode::Dark { 0 } else { 1 });
    let ansi = gtk::DropDown::from_strings(&["semantic", "image"]);
    ansi.set_selected(if s.opts.ansi == Ansi::Semantic { 0 } else { 1 });
    ansi.set_tooltip_text(Some("terminal colors: semantic keeps red reddish, green greenish...; image uses the picture's own"));
    let sat = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 2.0, 0.05);
    sat.set_value(s.opts.saturation as f64);
    sat.set_size_request(130, -1);
    let con = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.5, 1.5, 0.05);
    con.set_value(s.opts.contrast as f64);
    con.set_size_request(130, -1);
    for (name, w) in [("backend", backend.clone().upcast::<gtk::Widget>()), ("mode", mode.clone().upcast()), ("terminal", ansi.clone().upcast()), ("saturation", sat.clone().upcast()), ("contrast", con.clone().upcast())] {
        controls.append(&label(name, Some("dim-label")));
        controls.append(&w);
    }
    root.append(&controls);

    // which apps
    let pick_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let apps_title = label("Apps", Some("title"));
    apps_title.set_hexpand(true);
    let count = label("", Some("dim-label"));
    let all_installed = gtk::Button::with_label("All installed");
    let all = gtk::Button::with_label("All");
    let none = gtk::Button::with_label("None");
    pick_row.append(&apps_title);
    pick_row.append(&count);
    pick_row.append(&all_installed);
    pick_row.append(&all);
    pick_row.append(&none);
    root.append(&pick_row);

    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::None);
    let mut checks = vec![];
    let mut notes = vec![];
    let mut states = vec![];
    for app in APPS {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        row.set_margin_top(3);
        row.set_margin_bottom(3);
        row.set_margin_start(6);
        let check = gtk::CheckButton::new();
        check.set_active(s.selected.contains(app.id));
        let name = label(app.name, None);
        name.set_width_chars(12);
        let group = label(app.group, Some("dim-label"));
        group.set_width_chars(15);
        let state = label("", None);
        state.set_width_chars(26);
        state.set_use_markup(true);
        let note = label(app.note, Some("note"));
        note.set_hexpand(true);
        note.set_ellipsize(gtk::pango::EllipsizeMode::End);
        for w in [&name, &group, &state, &note] {
            w.set_can_target(false);
        }
        row.append(&check);
        row.append(&name);
        row.append(&group);
        row.append(&state);
        row.append(&note);
        list.append(&row);
        checks.push(check);
        notes.push(note);
        states.push(state);
    }
    // a click anywhere on a row ticks it
    {
        let checks = checks.clone();
        list.set_activate_on_single_click(true);
        list.connect_row_activated(move |_, row| {
            if let Some(c) = checks.get(row.index() as usize) {
                c.set_active(!c.is_active());
            }
        });
    }
    let scroll = gtk::ScrolledWindow::builder().child(&list).vexpand(true).hscrollbar_policy(gtk::PolicyType::Never).build();
    scroll.add_css_class("card");
    root.append(&scroll);

    let status = label("", Some("status"));
    status.set_ellipsize(gtk::pango::EllipsizeMode::End);
    root.append(&status);
    window.set_child(Some(&root));

    let provider = gtk::CssProvider::new();
    gtk::style_context_add_provider_for_display(&gdk::Display::default().expect("a display"), &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);

    let ui = Rc::new(Ui { s: RefCell::new(s), window: window.clone(), picture, palette: palette.clone(), css: provider, checks, notes, states, status, count, quiet: Cell::new(false) });

    {
        let ui = ui.clone();
        palette.set_draw_func(move |_, cr, w, h| draw_palette(&ui.s.borrow(), cr, w, h));
    }
    for (i, c) in ui.checks.iter().enumerate() {
        let ui2 = ui.clone();
        c.connect_toggled(move |c| {
            if ui2.quiet.get() {
                return;
            }
            let id = APPS[i].id;
            {
                let mut s = ui2.s.borrow_mut();
                if c.is_active() {
                    s.selected.insert(id);
                } else {
                    s.selected.remove(id);
                }
            }
            ui2.refresh_count();
        });
    }
    {
        let ui = ui.clone();
        backend.connect_selected_notify(move |d| {
            let b = Backend::ALL[(d.selected() as usize).min(Backend::ALL.len() - 1)];
            ui.s.borrow_mut().set_backend(b);
            ui.say(b.about(), false);
            ui.refresh_scheme();
        });
    }
    {
        let ui = ui.clone();
        mode.connect_selected_notify(move |d| {
            {
                let mut s = ui.s.borrow_mut();
                s.opts.mode = if d.selected() == 0 { Mode::Dark } else { Mode::Light };
                s.rebuild();
            }
            ui.refresh_scheme();
        });
    }
    {
        let ui = ui.clone();
        ansi.connect_selected_notify(move |d| {
            {
                let mut s = ui.s.borrow_mut();
                s.opts.ansi = if d.selected() == 0 { Ansi::Semantic } else { Ansi::Image };
                s.rebuild();
            }
            ui.refresh_scheme();
        });
    }
    for (scale, is_sat) in [(sat.clone(), true), (con.clone(), false)] {
        let ui = ui.clone();
        scale.connect_value_changed(move |sc| {
            {
                let mut s = ui.s.borrow_mut();
                if is_sat {
                    s.opts.saturation = sc.value() as f32;
                } else {
                    s.opts.contrast = sc.value() as f32;
                }
                s.rebuild();
            }
            ui.refresh_scheme();
        });
    }
    for (btn, which) in [(all_installed, 0), (all, 1), (none, 2)] {
        let ui = ui.clone();
        btn.connect_clicked(move |_| {
            {
                let mut s = ui.s.borrow_mut();
                match which {
                    0 => s.select_installed(),
                    1 => s.select_all(),
                    _ => s.select_none(),
                }
            }
            ui.refresh_checks();
        });
    }
    {
        let ui = ui.clone();
        image_btn.connect_clicked(move |_| ui.choose_image());
    }
    {
        let ui = ui.clone();
        rice_btn.connect_clicked(move |_| ui.ask_rice());
    }
    {
        let ui = ui.clone();
        restore_btn.connect_clicked(move |_| ui.ask_restore());
    }
    // q / Escape: close; Ctrl+Return: rice
    let keys = gtk::EventControllerKey::new();
    {
        let ui = ui.clone();
        keys.connect_key_pressed(move |_, key, _, mods| {
            match key {
                gdk::Key::Escape | gdk::Key::q => ui.window.close(),
                gdk::Key::Return if mods.contains(gdk::ModifierType::CONTROL_MASK) => ui.ask_rice(),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
    }
    window.add_controller(keys);

    ui.refresh_scheme();
    ui.refresh_checks();
    {
        let s = ui.s.borrow();
        let msg = format!("colors from {} ({})", s.paths.tilde(&s.image), s.source);
        drop(s);
        ui.say(&msg, false);
    }
    window.present();

    // VPAPER_GUI_SHOT=file.png: render the window to a picture and quit (for screenshots)
    if let Ok(out) = std::env::var("VPAPER_GUI_SHOT") {
        let app = app.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(1500), move || {
            shot(&window, &out);
            app.quit();
        });
    }
}

fn shot(window: &gtk::ApplicationWindow, out: &str) {
    let (w, h) = (window.width() as f64, window.height() as f64);
    let paintable = gtk::WidgetPaintable::new(Some(window));
    let snap = gtk::Snapshot::new();
    paintable.snapshot(&snap, w, h);
    let Some(node) = snap.to_node() else { return };
    let Some(renderer) = window.native().and_then(|n| n.renderer()) else { return };
    let texture = renderer.render_texture(&node, None);
    if let Err(e) = texture.save_to_png(out) {
        eprintln!("vpaper: {out}: {e}");
    }
}

impl Ui {
    fn say(&self, msg: &str, bad: bool) {
        self.status.set_label(msg);
        if bad {
            self.status.add_css_class("bad");
        } else {
            self.status.remove_css_class("bad");
        }
    }

    fn refresh_scheme(&self) {
        self.css.load_from_string(&css(&self.s.borrow().scheme));
        self.palette.queue_draw();
    }

    fn refresh_count(&self) {
        let s = self.s.borrow();
        let installed = APPS.iter().filter(|a| a.installed()).count();
        self.count.set_label(&format!("{} picked · {installed} installed · {} supported", s.selected.len(), APPS.len()));
    }

    /// the boxes and the installed / config / riced column, from the session
    fn refresh_checks(&self) {
        self.quiet.set(true);
        let s = self.s.borrow();
        for (i, app) in APPS.iter().enumerate() {
            self.checks[i].set_active(s.selected.contains(app.id));
            let mut parts = vec![];
            if app.installed() {
                parts.push("<span foreground='SUCCESS'>installed</span>".replace("SUCCESS", &s.scheme.ansi[2].hex()));
            }
            if app.configured(&s.paths) {
                parts.push(format!("<span foreground='{}'>config</span>", s.scheme.secondary.hex()));
            } else {
                parts.push(format!("<span foreground='{}'>{}</span>", s.scheme.muted.hex(), if app.creates { "new" } else { "no config" }));
            }
            if s.riced(app) {
                parts.push(format!("<span foreground='{}'>riced</span>", s.scheme.tertiary.hex()));
            }
            self.states[i].set_markup(&parts.join("  "));
        }
        drop(s);
        self.quiet.set(false);
        self.refresh_count();
    }

    fn choose_image(self: &Rc<Self>) {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("Pictures"));
        filter.add_mime_type("image/*");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        let dialog = gtk::FileDialog::builder().title("Colors from which picture?").modal(true).filters(&filters).build();
        if let Some(dir) = self.s.borrow().image.parent() {
            dialog.set_initial_folder(Some(&gio::File::for_path(dir)));
        }
        let ui = self.clone();
        dialog.open(Some(&self.window), gio::Cancellable::NONE, move |res| {
            let Ok(file) = res else { return };
            let Some(path) = file.path() else { return };
            let r = ui.s.borrow_mut().set_image(&path);
            match r {
                Ok(()) => {
                    ui.picture.set_filename(Some(&path));
                    let msg = format!("colors from {}", ui.s.borrow().paths.tilde(&path));
                    ui.say(&msg, false);
                    ui.refresh_scheme();
                }
                Err(e) => ui.say(&format!("{e:#}"), true),
            }
        });
    }

    fn ask_rice(self: &Rc<Self>) {
        let apps = self.s.borrow().selected_apps();
        if apps.is_empty() {
            self.say("pick some apps first", true);
            return;
        }
        let names: Vec<&str> = apps.iter().map(|a| a.name).collect();
        let backups = { let s = self.s.borrow(); s.paths.tilde(&s.paths.backups()) };
        let dialog = gtk::AlertDialog::builder()
            .modal(true)
            .message(format!("Rice {} app{}?", apps.len(), if apps.len() == 1 { "" } else { "s" }))
            .detail(format!("{}\n\nOnly colors change. Each app's config folder is backed up first, to {backups}.", names.join(", ")))
            .buttons(["Cancel", "Rice"])
            .cancel_button(0)
            .default_button(1)
            .build();
        let ui = self.clone();
        dialog.choose(Some(&self.window), gio::Cancellable::NONE, move |r| {
            if r != Ok(1) {
                return;
            }
            let res = { let mut s = ui.s.borrow_mut(); s.apply(&apps, false) };
            let (mut ok, mut bad) = (0, 0);
            for (app, r) in res {
                let i = APPS.iter().position(|a| a.id == app.id).unwrap();
                let (good, msg) = match r {
                    Ok(rep) => {
                        let done = !rep.changed.is_empty() || !rep.unchanged.is_empty();
                        ok += done as usize;
                        (done, rep.summary(&ui.s.borrow().paths))
                    }
                    Err(e) => {
                        bad += 1;
                        (false, format!("error: {e:#}"))
                    }
                };
                ui.set_note(i, good, &msg);
            }
            ui.refresh_checks();
            if bad > 0 {
                ui.say(&format!("riced {ok}, {bad} failed: see the list"), true);
            } else {
                ui.say(&format!("riced {ok} app{}", if ok == 1 { "" } else { "s" }), false);
            }
        });
    }

    fn ask_restore(self: &Rc<Self>) {
        let (apps, riced): (Vec<&'static App>, Vec<&'static App>) = {
            let s = self.s.borrow();
            let picked = s.selected_apps();
            let with_backup: Vec<&App> = picked.iter().copied().filter(|a| crate::rice::backup_dir(&s.paths, a).join("original").exists()).collect();
            let riced: Vec<&App> = picked.iter().copied().filter(|a| s.riced(a)).collect();
            (with_backup, riced)
        };
        if apps.is_empty() && riced.is_empty() {
            self.say("none of the picked apps were riced by vpaper", true);
            return;
        }
        let names: Vec<&str> = riced.iter().map(|a| a.name).collect();
        let dialog = gtk::AlertDialog::builder()
            .modal(true)
            .message("Restore the picked apps?")
            .detail(format!(
                "Colors: put back only what vpaper changed ({}); anything else you changed since stays.\n\nWhole folders: replace their config folders with the backup made before vpaper first touched them. What's there now is backed up first.",
                if names.is_empty() { "nothing riced now".to_string() } else { names.join(", ") }
            ))
            .buttons(["Cancel", "Whole folders", "Colors"])
            .cancel_button(0)
            .default_button(2)
            .build();
        let ui = self.clone();
        dialog.choose(Some(&self.window), gio::Cancellable::NONE, move |r| {
            let (list, full) = match r {
                Ok(2) => (riced.clone(), false),
                Ok(1) => (apps.clone(), true),
                _ => return,
            };
            let res = { let mut s = ui.s.borrow_mut(); s.restore(&list, full) };
            let mut bad = 0;
            let n = res.len();
            for (app, r) in res {
                let i = APPS.iter().position(|a| a.id == app.id).unwrap();
                match r {
                    Ok(m) => ui.set_note(i, true, &m),
                    Err(e) => {
                        bad += 1;
                        ui.set_note(i, false, &format!("error: {e:#}"));
                    }
                }
            }
            ui.refresh_checks();
            if bad > 0 {
                ui.say(&format!("{bad} of {n} couldn't be restored"), true);
            } else {
                ui.say(&format!("restored {n} app{}", if n == 1 { "" } else { "s" }), false);
            }
        });
    }

    fn set_note(&self, i: usize, ok: bool, msg: &str) {
        let l = &self.notes[i];
        l.set_label(&format!("{} {msg}", if ok { "✓" } else { "✗" }));
        l.set_tooltip_text(Some(msg));
        l.remove_css_class("note");
        l.remove_css_class("ok");
        l.remove_css_class("bad");
        l.add_css_class(if ok { "ok" } else { "bad" });
    }
}

// --- the palette, drawn ----------------------------------------------------------------------------

fn set(cr: &gtk::cairo::Context, c: Rgb) {
    cr.set_source_rgb(c.0 as f64 / 255.0, c.1 as f64 / 255.0, c.2 as f64 / 255.0);
}

fn rounded(cr: &gtk::cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w / 2.0).min(h / 2.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -std::f64::consts::FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, std::f64::consts::FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, std::f64::consts::FRAC_PI_2, std::f64::consts::PI);
    cr.arc(x + r, y + r, r, std::f64::consts::PI, 1.5 * std::f64::consts::PI);
    cr.close_path();
}

fn text(cr: &gtk::cairo::Context, x: f64, y: f64, c: Rgb, size: f64, bold: bool, t: &str) -> f64 {
    cr.select_font_face("monospace", gtk::cairo::FontSlant::Normal, if bold { gtk::cairo::FontWeight::Bold } else { gtk::cairo::FontWeight::Normal });
    cr.set_font_size(size);
    set(cr, c);
    cr.move_to(x, y);
    let _ = cr.show_text(t);
    cr.text_extents(t).map(|e| e.x_advance()).unwrap_or(0.0)
}

fn draw_palette(s: &Session, cr: &gtk::cairo::Context, w: i32, _h: i32) {
    let sc = &s.scheme;
    let w = w as f64;
    let pad = 16.0;
    let inner = w - pad * 2.0;
    let mut y = pad;

    // what the picture is made of
    text(cr, pad, y + 11.0, sc.muted, 11.0, false, &format!("found · {}", s.backend.about()));
    y += 18.0;
    let mut x = pad;
    let sw = &s.extracted.swatches;
    rounded(cr, pad, y, inner, 22.0, 8.0);
    cr.save().ok();
    cr.clip();
    for (i, sw_) in sw.iter().enumerate() {
        let ww = if i + 1 == sw.len() { pad + inner - x } else { (sw_.weight as f64 * inner).max(2.0) };
        set(cr, sw_.rgb);
        cr.rectangle(x, y, ww + 0.5, 22.0);
        let _ = cr.fill();
        x += ww;
    }
    cr.restore().ok();
    y += 36.0;

    // the accents, big
    let col_w = inner / 3.0;
    for (i, (name, c)) in [("primary", sc.primary), ("secondary", sc.secondary), ("tertiary", sc.tertiary)].into_iter().enumerate() {
        let x = pad + i as f64 * col_w;
        set(cr, c);
        rounded(cr, x, y, 34.0, 34.0, 9.0);
        let _ = cr.fill();
        text(cr, x + 44.0, y + 14.0, c, 13.0, true, name);
        text(cr, x + 44.0, y + 30.0, sc.muted, 11.0, false, &c.hex());
    }
    y += 48.0;

    // background to text
    let mut x = pad;
    for (name, c) in [("bg", sc.background), ("surface", sc.surface), ("overlay", sc.overlay), ("muted", sc.muted), ("fg", sc.foreground)] {
        set(cr, c);
        rounded(cr, x, y, 18.0, 18.0, 5.0);
        let _ = cr.fill_preserve();
        set(cr, sc.overlay);
        cr.set_line_width(1.0);
        let _ = cr.stroke();
        x += 24.0 + text(cr, x + 24.0, y + 13.0, sc.muted, 11.0, false, name) + 14.0;
    }
    y += 30.0;

    // the 16 terminal colors
    let cw = ((inner - 7.0 * 6.0) / 8.0).min(52.0);
    for row in 0..2 {
        for i in 0..8 {
            set(cr, sc.ansi[row * 8 + i]);
            rounded(cr, pad + i as f64 * (cw + 6.0), y, cw, 16.0, 5.0);
            let _ = cr.fill();
        }
        y += 21.0;
    }
    y += 12.0;

    // a shell, as it will look
    let a = &sc.ansi;
    let mut x = pad;
    for (t, c, b) in [("~/rice ", sc.primary, true), ("main ", sc.secondary, false), ("❯ ", sc.tertiary, true), ("git status ", sc.foreground, false), ("# the rice", sc.muted, false)] {
        x += text(cr, x, y + 12.0, c, 13.0, b, t);
    }
    y += 20.0;
    let mut x = pad;
    for (t, c) in [("modified: ", a[1]), ("kitty.conf  ", sc.foreground), ("new: ", a[2]), ("vpaper.theme  ", sc.foreground), ("3 ahead", a[4])] {
        x += text(cr, x, y + 12.0, c, 13.0, false, t);
    }
}
