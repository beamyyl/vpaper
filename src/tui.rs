//! The terminal interface. It is drawn in the scheme being made, so it shows the rice as it
//! will look: change the backend or the mode and everything changes with it.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use ratatui::Frame;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};

use crate::apps::{APPS, App};
use crate::color::Rgb;
use crate::extract::Backend;
use crate::scheme::{Ansi, Mode};
use crate::session::{self, Session};

fn col(c: Rgb) -> Color {
    Color::Rgb(c.0, c.1, c.2)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ask {
    Rice,
    Restore,
    RestoreFull,
}

pub struct Tui {
    pub s: Session,
    cursor: usize,
    top: usize,
    /// installed, configured: looked up once (and after ricing)
    found: Vec<(bool, bool)>,
    /// the last thing that happened to each app: (ok, what)
    results: BTreeMap<&'static str, (bool, String)>,
    flash: Option<(String, bool, Instant)>,
    ask: Option<Ask>,
    cmdline: Option<String>,
    help: bool,
    quit: bool,
}

const COMMANDS: [&str; 13] = ["image", "backend", "mode", "ansi", "saturation", "contrast", "select", "rice", "restore", "restore!", "export", "help", "quit"];

impl Tui {
    pub fn new(s: Session) -> Tui {
        let found = APPS.iter().map(|a| (a.installed(), a.configured(&s.paths))).collect();
        Tui { s, cursor: 0, top: 0, found, results: BTreeMap::new(), flash: None, ask: None, cmdline: None, help: false, quit: false }
    }

    fn say(&mut self, msg: impl Into<String>) {
        self.flash = Some((msg.into(), false, Instant::now()));
    }

    fn err(&mut self, msg: impl Into<String>) {
        self.flash = Some((msg.into(), true, Instant::now()));
    }

    fn current(&self) -> &'static App {
        &APPS[self.cursor]
    }

    pub fn on_key(&mut self, k: KeyEvent) {
        if let Some(line) = &mut self.cmdline {
            match k.code {
                KeyCode::Esc => self.cmdline = None,
                KeyCode::Enter => {
                    let line = self.cmdline.take().unwrap_or_default();
                    self.command(&line);
                }
                KeyCode::Backspace => {
                    if line.pop().is_none() {
                        self.cmdline = None;
                    }
                }
                KeyCode::Tab => *line = complete(line, &self.s),
                KeyCode::Char('u') if k.modifiers.contains(KeyModifiers::CONTROL) => line.clear(),
                KeyCode::Char(c) => line.push(c),
                _ => {}
            }
            return;
        }
        if let Some(ask) = self.ask {
            match k.code {
                KeyCode::Char('y') | KeyCode::Enter => {
                    self.ask = None;
                    self.act(ask);
                }
                _ => {
                    self.ask = None;
                    self.say("never mind");
                }
            }
            return;
        }
        if self.help {
            self.help = false;
            return;
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Char('q') | KeyCode::Esc => self.quit = true,
            KeyCode::Char('c') if ctrl => self.quit = true,
            KeyCode::Char('j') | KeyCode::Down => self.cursor = (self.cursor + 1).min(APPS.len() - 1),
            KeyCode::Char('k') | KeyCode::Up => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Char('g') | KeyCode::Home => self.cursor = 0,
            KeyCode::Char('G') | KeyCode::End => self.cursor = APPS.len() - 1,
            KeyCode::PageDown | KeyCode::Char('d') if k.code == KeyCode::PageDown || ctrl => self.cursor = (self.cursor + 10).min(APPS.len() - 1),
            KeyCode::PageUp | KeyCode::Char('u') if k.code == KeyCode::PageUp || ctrl => self.cursor = self.cursor.saturating_sub(10),
            KeyCode::Char(' ') | KeyCode::Char('x') => {
                let id = self.current().id;
                self.s.toggle(id);
                self.cursor = (self.cursor + 1).min(APPS.len() - 1);
            }
            KeyCode::Char('a') => {
                self.s.select_installed();
                let n = self.s.selected.len();
                self.say(format!("picked the {n} installed apps"));
            }
            KeyCode::Char('A') => {
                self.s.select_all();
                self.say(format!("picked all {} apps", APPS.len()));
            }
            KeyCode::Char('n') => {
                self.s.select_none();
                self.say("picked none");
            }
            KeyCode::Enter | KeyCode::Char('w') => {
                if self.s.selected.is_empty() {
                    self.err("pick some apps first: space, a (installed) or A (all)");
                } else {
                    self.ask = Some(Ask::Rice);
                }
            }
            KeyCode::Char('r') | KeyCode::Char('R') => {
                let full = k.code == KeyCode::Char('R');
                let riced: Vec<&App> = self.targets_for_restore();
                if riced.is_empty() {
                    self.err("none of the picked apps were riced by vpaper");
                } else {
                    self.ask = Some(if full { Ask::RestoreFull } else { Ask::Restore });
                }
            }
            KeyCode::Char('b') => {
                let b = self.s.backend.step(false);
                self.s.set_backend(b);
                self.say(b.about());
            }
            KeyCode::Char('B') => {
                let b = self.s.backend.step(true);
                self.s.set_backend(b);
                self.say(b.about());
            }
            KeyCode::Char('m') => self.s.toggle_mode(),
            KeyCode::Char('t') => {
                self.s.toggle_ansi();
                self.say(match self.s.opts.ansi {
                    Ansi::Semantic => "terminal colors: semantic (red stays reddish, green greenish...)",
                    Ansi::Image => "terminal colors: the picture's own, as pywal does",
                });
            }
            KeyCode::Char('s') | KeyCode::Char('S') => {
                let d = if k.code == KeyCode::Char('s') { 0.1 } else { -0.1 };
                self.s.opts.saturation = ((self.s.opts.saturation + d) * 10.0).round().clamp(0.0, 30.0) / 10.0;
                self.s.rebuild();
                self.say(format!("saturation {:.1}", self.s.opts.saturation));
            }
            KeyCode::Char('c') | KeyCode::Char('C') => {
                let d = if k.code == KeyCode::Char('c') { 0.1 } else { -0.1 };
                self.s.opts.contrast = ((self.s.opts.contrast + d) * 10.0).round().clamp(3.0, 20.0) / 10.0;
                self.s.rebuild();
                self.say(format!("contrast {:.1}", self.s.opts.contrast));
            }
            KeyCode::Char('i') => self.cmdline = Some("image ".into()),
            KeyCode::Char(':') => self.cmdline = Some(String::new()),
            KeyCode::Char('?') | KeyCode::F(1) => self.help = true,
            _ => {}
        }
    }

    fn targets_for_restore(&self) -> Vec<&'static App> {
        self.s.selected_apps().into_iter().filter(|a| self.s.riced(a) || (crate::rice::backup_dir(&self.s.paths, a).join("original").exists())).collect()
    }

    fn act(&mut self, ask: Ask) {
        match ask {
            Ask::Rice => {
                let list = self.s.selected_apps();
                let res = self.s.apply(&list, false);
                let (mut ok, mut bad) = (0, 0);
                for (app, r) in res {
                    let entry = match r {
                        Ok(rep) => {
                            let done = !rep.changed.is_empty() || !rep.unchanged.is_empty();
                            if done {
                                ok += 1;
                            }
                            (done, rep.summary(&self.s.paths))
                        }
                        Err(e) => {
                            bad += 1;
                            (false, format!("error: {e:#}"))
                        }
                    };
                    self.results.insert(app.id, entry);
                }
                self.found = APPS.iter().map(|a| (a.installed(), a.configured(&self.s.paths))).collect();
                if bad > 0 {
                    self.err(format!("riced {ok}, {bad} failed: see the list"));
                } else {
                    self.say(format!("riced {ok} app{}; backups in {}", if ok == 1 { "" } else { "s" }, self.s.paths.tilde(&self.s.paths.backups())));
                }
            }
            Ask::Restore | Ask::RestoreFull => {
                let full = ask == Ask::RestoreFull;
                let list: Vec<&App> = self.targets_for_restore().into_iter().filter(|a| full || self.s.riced(a)).collect();
                let res = self.s.restore(&list, full);
                let mut bad = 0;
                let n = res.len();
                for (app, r) in res {
                    let entry = match r {
                        Ok(m) => (true, m),
                        Err(e) => {
                            bad += 1;
                            (false, format!("error: {e:#}"))
                        }
                    };
                    self.results.insert(app.id, entry);
                }
                if bad > 0 {
                    self.err(format!("{bad} of {n} couldn't be restored: see the list"));
                } else {
                    self.say(format!("restored {n} app{}", if n == 1 { "" } else { "s" }));
                }
            }
        }
    }

    fn command(&mut self, line: &str) {
        let line = line.trim().trim_start_matches(':');
        let (cmd, arg) = line.split_once(char::is_whitespace).map(|(c, a)| (c, a.trim())).unwrap_or((line, ""));
        let (cmd, arg) = match cmd.split_once('=') {
            // set saturation=1.2
            _ if cmd == "set" => arg.split_once('=').map(|(k, v)| (k.trim(), v.trim())).unwrap_or((arg, "")),
            Some((k, v)) => (k, v),
            None => (cmd, arg),
        };
        match cmd {
            "" => {}
            "q" | "quit" | "q!" => self.quit = true,
            "h" | "help" => self.help = true,
            "i" | "image" | "e" | "edit" => {
                if arg.is_empty() {
                    let msg = format!("{} ({})", self.s.paths.tilde(&self.s.image), self.s.source);
                    self.say(msg);
                } else {
                    match self.s.set_image(std::path::Path::new(arg)) {
                        Ok(()) => self.say(format!("colors from {}", self.s.paths.tilde(&self.s.image))),
                        Err(e) => self.err(format!("{e:#}")),
                    }
                }
            }
            "b" | "backend" => match Backend::parse(arg) {
                Some(b) => {
                    self.s.set_backend(b);
                    self.say(b.about());
                }
                None => self.err(format!("backends: {}", Backend::ALL.map(|b| b.name()).join(", "))),
            },
            "mode" => match arg {
                "dark" => {
                    self.s.opts.mode = Mode::Dark;
                    self.s.rebuild();
                }
                "light" => {
                    self.s.opts.mode = Mode::Light;
                    self.s.rebuild();
                }
                "" => self.s.toggle_mode(),
                _ => self.err("mode: dark or light"),
            },
            "ansi" => match arg {
                "semantic" => {
                    self.s.opts.ansi = Ansi::Semantic;
                    self.s.rebuild();
                }
                "image" | "wal" => {
                    self.s.opts.ansi = Ansi::Image;
                    self.s.rebuild();
                }
                _ => self.err("ansi: semantic or image"),
            },
            "saturation" | "sat" | "contrast" => match arg.parse::<f32>() {
                Ok(v) if cmd == "contrast" && (0.3..=2.0).contains(&v) => {
                    self.s.opts.contrast = v;
                    self.s.rebuild();
                }
                Ok(v) if cmd != "contrast" && (0.0..=3.0).contains(&v) => {
                    self.s.opts.saturation = v;
                    self.s.rebuild();
                }
                _ => self.err(if cmd == "contrast" { "contrast: 0.3 to 2" } else { "saturation: 0 to 3" }),
            },
            "select" | "pick" => match arg {
                "installed" => self.s.select_installed(),
                "all" => self.s.select_all(),
                "none" => self.s.select_none(),
                _ => match session::pick(arg, &self.s.state) {
                    Ok(list) => self.s.selected = list.iter().map(|a| a.id).collect(),
                    Err(e) => self.err(format!("{e:#}")),
                },
            },
            "rice" | "apply" | "w" => {
                if self.s.selected.is_empty() {
                    self.err("pick some apps first");
                } else {
                    self.act(Ask::Rice)
                }
            }
            "restore" => self.act(Ask::Restore),
            "restore!" => self.act(Ask::RestoreFull),
            "export" => match self.s.export() {
                Ok(d) => {
                    let msg = format!("palette written to {}/colors.{{json,sh,css}}", self.s.paths.tilde(&d));
                    self.say(msg)
                }
                Err(e) => self.err(format!("{e:#}")),
            },
            _ => self.err(format!("no command {cmd}: {}", COMMANDS.join(", "))),
        }
    }
}

/// Tab: finish the command, or its argument (backend names, modes, file names)
fn complete(line: &str, s: &Session) -> String {
    let Some((cmd, arg)) = line.split_once(' ') else {
        let hits: Vec<&str> = COMMANDS.iter().copied().filter(|c| c.starts_with(line)).collect();
        return match hits.as_slice() {
            [one] => format!("{one} "),
            _ => line.to_string(),
        };
    };
    let words: Vec<String> = match cmd {
        "backend" | "b" => Backend::ALL.iter().map(|b| b.name().to_string()).collect(),
        "mode" => vec!["dark".into(), "light".into()],
        "ansi" => vec!["semantic".into(), "image".into()],
        "select" | "pick" => ["installed", "all", "none", "riced"].iter().map(|w| w.to_string()).chain(APPS.iter().map(|a| a.id.to_string())).collect(),
        "image" | "i" | "e" | "edit" => return format!("{cmd} {}", complete_path(arg, s)),
        _ => vec![],
    };
    let hits: Vec<&String> = words.iter().filter(|w| w.starts_with(arg)).collect();
    match hits.as_slice() {
        [one] => format!("{cmd} {one}"),
        _ => line.to_string(),
    }
}

fn complete_path(arg: &str, s: &Session) -> String {
    let expanded = session::expand(&s.paths, std::path::Path::new(if arg.is_empty() { "./" } else { arg }));
    let (dir, stem) = if arg.ends_with('/') || arg.is_empty() {
        (expanded.clone(), String::new())
    } else {
        (expanded.parent().map(|p| p.to_path_buf()).unwrap_or_default(), expanded.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default())
    };
    let mut hits: Vec<(String, bool)> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            (n.starts_with(&stem) && (!n.starts_with('.') || stem.starts_with('.'))).then(|| (n, e.path().is_dir()))
        })
        .collect();
    hits.sort();
    if hits.is_empty() {
        return arg.to_string();
    }
    // the longest common start
    let first = &hits[0].0;
    let mut common = first.len();
    for (h, _) in &hits[1..] {
        common = common.min(first.chars().zip(h.chars()).take_while(|(a, b)| a == b).count());
    }
    let mut done: String = first.chars().take(common).collect();
    if hits.len() == 1 && hits[0].1 {
        done.push('/');
    }
    let base = match arg.rfind('/') {
        Some(i) => &arg[..=i],
        None => "",
    };
    format!("{base}{done}")
}

// --- drawing -------------------------------------------------------------------------------------

pub fn draw(f: &mut Frame, t: &mut Tui) {
    let s = &t.s.scheme;
    let area = f.area();
    let base = Style::default().bg(col(s.background)).fg(col(s.foreground));
    f.render_widget(Block::default().style(base), area);
    if area.width < 50 || area.height < 16 {
        f.render_widget(Paragraph::new("vpaper needs at least 50×16").style(base), area);
        return;
    }
    let top_h = (area.height.saturating_sub(4) / 2).clamp(9, 13);
    let [header, top, apps, footer] = Layout::vertical([Constraint::Length(1), Constraint::Length(top_h), Constraint::Min(4), Constraint::Length(1)]).areas(area);
    draw_header(f, t, header);
    // the picture as wide as its shape wants, at most half the screen
    let pic = &t.s.picture;
    let aspect = pic.w as f32 / pic.h.max(1) as f32;
    let pic_w = ((top_h.saturating_sub(2) as f32 * 2.0 * aspect).round() as u16 + 2).clamp(12, area.width / 2);
    let [left, right] = Layout::horizontal([Constraint::Length(pic_w), Constraint::Min(30)]).areas(top);
    draw_picture(f, t, left);
    draw_palette(f, t, right);
    draw_apps(f, t, apps);
    draw_footer(f, t, footer);
    if let Some(ask) = t.ask {
        draw_ask(f, t, ask, area);
    }
    if t.help {
        draw_help(f, t, area);
    }
}

fn boxed<'a>(t: &Tui, title: &'a str, extra: Option<String>) -> Block<'a> {
    let s = &t.s.scheme;
    let mut b = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(col(s.overlay)))
        .title(Span::styled(format!(" {title} "), Style::default().fg(col(s.primary)).add_modifier(Modifier::BOLD)));
    if let Some(e) = extra {
        b = b.title(Line::from(Span::styled(format!(" {e} "), Style::default().fg(col(s.muted)))).right_aligned());
    }
    b
}

fn draw_header(f: &mut Frame, t: &Tui, area: Rect) {
    let s = &t.s.scheme;
    let o = &t.s.opts;
    let left = Line::from(vec![
        Span::styled(" vpaper ", Style::default().fg(col(s.background)).bg(col(s.primary)).add_modifier(Modifier::BOLD)),
        Span::raw(" "),
        Span::styled(t.s.paths.tilde(&t.s.image), Style::default().fg(col(s.foreground))),
        Span::styled(format!("  ({})", t.s.source), Style::default().fg(col(s.muted))),
    ]);
    let dim = Style::default().fg(col(s.muted));
    let hi = Style::default().fg(col(s.secondary));
    let right = Line::from(vec![
        Span::styled(t.s.backend.name(), hi),
        Span::styled(" · ", dim),
        Span::styled(if o.mode == Mode::Dark { "dark" } else { "light" }, hi),
        Span::styled(" · ", dim),
        Span::styled(if o.ansi == Ansi::Semantic { "semantic" } else { "image" }, hi),
        Span::styled(format!(" · sat {:.1} · contrast {:.1} ", o.saturation, o.contrast), dim),
    ])
    .right_aligned();
    f.render_widget(Paragraph::new(left), area);
    f.render_widget(Paragraph::new(right), area);
}

fn draw_picture(f: &mut Frame, t: &Tui, area: Rect) {
    let b = boxed(t, "wallpaper", None);
    let inner = b.inner(area);
    f.render_widget(b, area);
    let pic = &t.s.picture;
    let aspect = pic.w as f32 / pic.h.max(1) as f32;
    // fit, keeping its shape (a cell is two pixels tall)
    let (mut cols, mut rows) = (inner.width, ((inner.width as f32 / aspect) / 2.0).round() as u16);
    if rows > inner.height {
        rows = inner.height;
        cols = ((rows as f32 * 2.0 * aspect).round() as u16).min(inner.width);
    }
    let x0 = inner.x + (inner.width - cols) / 2;
    let y0 = inner.y + (inner.height - rows) / 2;
    let cells = pic.cells(cols, rows);
    let buf = f.buffer_mut();
    for (r, row) in cells.iter().enumerate() {
        for (c, (top, bottom)) in row.iter().enumerate() {
            if let Some(cell) = buf.cell_mut((x0 + c as u16, y0 + r as u16)) {
                cell.set_symbol("▀").set_fg(col(*top)).set_bg(col(*bottom));
            }
        }
    }
}

fn chip(c: Rgb, w: usize) -> Span<'static> {
    Span::styled(" ".repeat(w), Style::default().bg(col(c)))
}

fn draw_palette(f: &mut Frame, t: &Tui, area: Rect) {
    let s = &t.s.scheme;
    let b = boxed(t, "palette", Some(t.s.backend.about().to_string()));
    let inner = b.inner(area);
    f.render_widget(b, area);
    let w = inner.width as usize;
    let dim = Style::default().fg(col(s.muted));
    let label = |l: &str| Span::styled(format!("{l:<10}"), dim);
    let mut lines: Vec<Line> = vec![];

    // what the picture is made of, each as wide as it's common
    let bar = w.saturating_sub(10);
    let mut found = vec![label("found")];
    let sw = &t.s.extracted.swatches;
    let mut used = 0;
    for (i, x) in sw.iter().enumerate() {
        let n = if i + 1 == sw.len() { bar.saturating_sub(used) } else { ((x.weight * bar as f32).round() as usize).max(1).min(bar.saturating_sub(used)) };
        if n == 0 {
            break;
        }
        used += n;
        found.push(chip(x.rgb, n));
    }
    lines.push(Line::from(found));
    lines.push(Line::default());

    let role = |name: &str, c: Rgb| -> Vec<Span<'static>> { vec![chip(c, 3), Span::styled(format!(" {name} "), Style::default().fg(col(c))), Span::styled(format!("{}   ", c.hex()), dim)] };
    let mut roles = vec![label("accents")];
    roles.extend(role("primary", s.primary));
    roles.extend(role("secondary", s.secondary));
    roles.extend(role("tertiary", s.tertiary));
    lines.push(Line::from(roles));

    let mut base = vec![label("base")];
    for (n, c) in [("bg", s.background), ("surface", s.surface), ("overlay", s.overlay), ("muted", s.muted), ("fg", s.foreground)] {
        base.push(chip(c, 2));
        base.push(Span::styled(format!(" {n}  "), dim));
    }
    lines.push(Line::from(base));

    for (name, range) in [("terminal", 0..8), ("", 8..16)] {
        let mut l = vec![label(name)];
        for i in range {
            l.push(chip(s.ansi[i], 4));
            l.push(Span::raw(" "));
        }
        lines.push(Line::from(l));
    }
    lines.push(Line::default());

    // a shell, as it will look
    let a = &s.ansi;
    let st = |c: Rgb| Style::default().fg(col(c));
    lines.push(Line::from(vec![
        label("preview"),
        Span::styled("~/rice ", st(s.primary).add_modifier(Modifier::BOLD)),
        Span::styled("main ", st(s.secondary)),
        Span::styled("❯ ", st(s.tertiary)),
        Span::styled("git status ", st(s.foreground)),
        Span::styled("# the rice", st(s.muted).add_modifier(Modifier::ITALIC)),
    ]));
    lines.push(Line::from(vec![
        Span::raw(" ".repeat(10)),
        Span::styled("modified: ", st(a[1])),
        Span::styled("kitty.conf  ", st(s.foreground)),
        Span::styled("new file: ", st(a[2])),
        Span::styled("vpaper.theme  ", st(s.foreground)),
        Span::styled(" 3 ahead ", Style::default().fg(col(s.background)).bg(col(a[4]))),
        Span::raw(" "),
        Span::styled(" warn ", Style::default().fg(col(s.background)).bg(col(a[3]))),
    ]));
    f.render_widget(Paragraph::new(lines), inner);
}

fn draw_apps(f: &mut Frame, t: &mut Tui, area: Rect) {
    let s = t.s.scheme.clone();
    let n = t.s.selected.len();
    let installed = t.found.iter().filter(|f| f.0).count();
    let b = boxed(t, "apps", Some(format!("{n} picked · {installed} installed · {} supported", APPS.len())));
    let inner = b.inner(area);
    f.render_widget(b, area);
    let h = inner.height as usize;
    if t.cursor < t.top {
        t.top = t.cursor;
    }
    if t.cursor >= t.top + h {
        t.top = t.cursor + 1 - h;
    }
    let dim = Style::default().fg(col(s.muted));
    let mut lines = vec![];
    for (i, app) in APPS.iter().enumerate().skip(t.top).take(h) {
        let here = i == t.cursor;
        let picked = t.s.selected.contains(app.id);
        let (inst, conf) = t.found[i];
        let riced = t.s.riced(app);
        let mut row = vec![
            Span::styled(if picked { " ◉ " } else { " ○ " }, Style::default().fg(col(if picked { s.primary } else { s.overlay }))),
            Span::styled(format!("{:<11}", app.name), Style::default().fg(col(if inst { s.foreground } else { s.muted })).add_modifier(if picked { Modifier::BOLD } else { Modifier::empty() })),
            Span::styled(format!("{:<15}", app.group), dim),
            Span::styled(format!("{:<10}", if inst { "installed" } else { "" }), Style::default().fg(col(s.ansi[2]))),
            Span::styled(format!("{:<10}", if conf { "config" } else if app.creates { "new" } else { "no config" }), if conf { Style::default().fg(col(s.secondary)) } else { dim }),
            Span::styled(format!("{:<7}", if riced { "riced" } else { "" }), Style::default().fg(col(s.tertiary))),
        ];
        let used: usize = row.iter().map(|s| s.content.chars().count()).sum();
        let room = (inner.width as usize).saturating_sub(used);
        // the last column fills the row, so the cursor's bar goes all the way across
        let fill = |text: String| -> String {
            let n = text.chars().count();
            if n > room { text.chars().take(room.saturating_sub(1)).collect::<String>() + "…" } else { text + &" ".repeat(room - n) }
        };
        match t.results.get(app.id) {
            Some((ok, msg)) => row.push(Span::styled(fill(format!("{} {msg}", if *ok { "✓" } else { "✗" })), Style::default().fg(col(if *ok { s.ansi[2] } else { s.ansi[1] })))),
            None => row.push(Span::styled(fill(app.note.to_string()), dim)),
        }
        let mut line = Line::from(row);
        if here {
            line = line.style(Style::default().bg(col(s.surface)));
        }
        lines.push(line);
    }
    f.render_widget(Paragraph::new(lines), inner);
}

fn draw_footer(f: &mut Frame, t: &Tui, area: Rect) {
    let s = &t.s.scheme;
    if let Some(line) = &t.cmdline {
        let l = Line::from(vec![Span::styled(":", Style::default().fg(col(s.primary))), Span::raw(line.clone()), Span::styled("█", Style::default().fg(col(s.cursor)))]);
        f.render_widget(Paragraph::new(l), area);
        return;
    }
    if let Some((msg, err, _)) = &t.flash {
        let style = Style::default().fg(col(if *err { s.ansi[1] } else { s.secondary }));
        f.render_widget(Paragraph::new(Line::from(Span::styled(format!(" {msg}"), style))), area);
        return;
    }
    let key = |k: &str| Span::styled(format!(" {k}"), Style::default().fg(col(s.primary)).add_modifier(Modifier::BOLD));
    let what = |w: &str| Span::styled(format!(" {w} "), Style::default().fg(col(s.muted)));
    let mut l = vec![];
    for (k, w) in [("space", "pick"), ("a", "installed"), ("A", "all"), ("n", "none"), ("⏎", "rice"), ("r", "restore"), ("b", "backend"), ("m", "mode"), ("i", "image"), ("?", "help"), ("q", "quit")] {
        l.push(key(k));
        l.push(what(w));
    }
    f.render_widget(Paragraph::new(Line::from(l)), area);
}

fn popup(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width.saturating_sub(2));
    let h = h.min(area.height.saturating_sub(2));
    Rect { x: area.x + (area.width - w) / 2, y: area.y + (area.height - h) / 2, width: w, height: h }
}

fn draw_ask(f: &mut Frame, t: &Tui, ask: Ask, area: Rect) {
    let s = &t.s.scheme;
    let names = |apps: Vec<&App>| apps.iter().map(|a| a.id).collect::<Vec<_>>().join(", ");
    let (title, body) = match ask {
        Ask::Rice => (
            "rice",
            vec![
                format!("Rice {} with these colors?", names(t.s.selected_apps())),
                String::new(),
                "Only colors change. Each app's config folder is backed up".into(),
                format!("first, to {}.", t.s.paths.tilde(&t.s.paths.backups())),
            ],
        ),
        Ask::Restore => (
            "restore",
            vec![
                format!("Put the colors back in {}?", names(t.targets_for_restore().into_iter().filter(|a| t.s.riced(a)).collect())),
                String::new(),
                "Only what vpaper changed goes back; anything else you've".into(),
                "changed in those configs since stays.".into(),
            ],
        ),
        Ask::RestoreFull => (
            "restore whole folders",
            vec![
                format!("Put back the whole config folders of {}?", names(t.targets_for_restore())),
                String::new(),
                "They're replaced by the backup made before vpaper first".into(),
                "touched them. What's there now is backed up first.".into(),
            ],
        ),
    };
    let width = body.iter().map(|l| l.chars().count()).max().unwrap_or(30) as u16 + 6;
    let r = popup(area, width.max(40), body.len() as u16 + 5);
    f.render_widget(Clear, r);
    let b = boxed(t, title, None).style(Style::default().bg(col(s.surface)));
    let inner = b.inner(r);
    f.render_widget(b, r);
    let mut lines: Vec<Line> = body.into_iter().map(|l| Line::from(format!(" {l}"))).collect();
    lines.push(Line::default());
    lines.push(Line::from(vec![
        Span::styled(" y", Style::default().fg(col(s.primary)).add_modifier(Modifier::BOLD)),
        Span::styled(" yes   ", Style::default().fg(col(s.muted))),
        Span::styled("n", Style::default().fg(col(s.primary)).add_modifier(Modifier::BOLD)),
        Span::styled(" no", Style::default().fg(col(s.muted))),
    ]));
    f.render_widget(Paragraph::new(lines).style(Style::default().fg(col(s.foreground))), inner);
}

const HELP: &[(&str, &str)] = &[
    ("j k ↑ ↓", "move (g G: first, last; ^d ^u: by ten)"),
    ("space x", "pick the app or not"),
    ("a", "pick all the installed apps"),
    ("A", "pick every app in the list"),
    ("n", "pick none"),
    ("⏎ w", "rice the picked apps (asks first)"),
    ("r", "put the picked apps' colors back"),
    ("R", "put their whole config folders back from the first backup"),
    ("b B", "next / previous way of taking colors from the picture"),
    ("m", "dark or light"),
    ("t", "terminal colors: semantic or the picture's own"),
    ("s S", "more / less saturation"),
    ("c C", "more / less contrast"),
    ("i", "colors from another picture (Tab completes file names)"),
    (":", "a command: image backend mode ansi saturation contrast select rice restore restore! export quit"),
    ("q Esc", "quit"),
];

fn draw_help(f: &mut Frame, t: &Tui, area: Rect) {
    let s = &t.s.scheme;
    let r = popup(area, 92, HELP.len() as u16 + 4);
    f.render_widget(Clear, r);
    let b = boxed(t, "keys", Some("any key closes".into())).style(Style::default().bg(col(s.surface)));
    let inner = b.inner(r);
    f.render_widget(b, r);
    let lines: Vec<Line> = HELP
        .iter()
        .map(|(k, w)| Line::from(vec![Span::styled(format!(" {k:<10}"), Style::default().fg(col(s.primary)).add_modifier(Modifier::BOLD)), Span::styled(*w, Style::default().fg(col(s.foreground)))]))
        .collect();
    f.render_widget(Paragraph::new(lines), inner);
}

pub fn run(s: Session) -> anyhow::Result<()> {
    let mut t = Tui::new(s);
    let mut terminal = ratatui::init();
    let res = (|| -> anyhow::Result<()> {
        loop {
            if t.flash.as_ref().is_some_and(|f| f.2.elapsed() > Duration::from_secs(6)) {
                t.flash = None;
            }
            terminal.draw(|f| draw(f, &mut t))?;
            if event::poll(Duration::from_millis(500))? {
                match event::read()? {
                    Event::Key(k) if k.kind == KeyEventKind::Press => t.on_key(k),
                    _ => {}
                }
            }
            if t.quit {
                return Ok(());
            }
        }
    })();
    ratatui::restore();
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::Paths;
    use crate::scheme::Options;

    fn session(name: &str) -> (Session, std::path::PathBuf) {
        let home = std::env::temp_dir().join(format!("vpaper-tui-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        // a small picture: orange over navy
        let img = home.join("wall.png");
        let mut im = image::RgbImage::new(64, 36);
        for (x, y, p) in im.enumerate_pixels_mut() {
            *p = if y < 20 { image::Rgb([230, 120 + (x as u8), 40]) } else { image::Rgb([20, 30, 70]) };
        }
        im.save(&img).unwrap();
        let p = Paths::for_home(home.clone());
        (Session::new(p, img, "test".into(), Backend::KMeans, Options::default()).unwrap(), home)
    }

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    #[test]
    fn draws_and_keys_work() {
        let (s, home) = session("keys");
        let mut t = Tui::new(s);
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 34)).unwrap();
        term.draw(|f| draw(f, &mut t)).unwrap();
        let text: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(text.contains("vpaper") && text.contains("Alacritty") && text.contains("primary"));
        // pick all, then none
        t.on_key(key('A'));
        assert_eq!(t.s.selected.len(), APPS.len());
        t.on_key(key('n'));
        assert!(t.s.selected.is_empty());
        // backend and mode change the scheme
        let before = t.s.scheme.background;
        t.on_key(key('m'));
        assert_ne!(t.s.scheme.background, before);
        t.on_key(key('b'));
        assert_eq!(t.s.backend, Backend::MedianCut);
        // rice one, asked first
        t.on_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE)); // alacritty (cursor 0)
        t.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(t.ask, Some(Ask::Rice));
        term.draw(|f| draw(f, &mut t)).unwrap();
        t.on_key(key('y'));
        assert!(home.join(".config/alacritty/alacritty.toml").exists());
        assert!(t.s.riced(&APPS[0]));
        // and back
        t.on_key(key('r'));
        t.on_key(key('y'));
        assert!(!home.join(".config/alacritty/alacritty.toml").exists());
        // the command line
        t.on_key(key(':'));
        for c in "backend mat".chars() {
            t.on_key(key(c));
        }
        t.on_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(t.cmdline.as_deref(), Some("backend material"));
        t.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(t.s.backend, Backend::Material);
        // help, drawn small and large
        t.on_key(key('?'));
        for (w, h) in [(50, 16), (200, 60), (30, 8)] {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
            term.draw(|f| draw(f, &mut t)).unwrap();
        }
        std::fs::remove_dir_all(home).ok();
    }

    /// VPAPER_SHOT=file.ans cargo test shot: the screen, with its colors, for looking at
    #[test]
    fn shot() {
        let Ok(out) = std::env::var("VPAPER_SHOT") else { return };
        let img = std::env::var("VPAPER_SHOT_IMAGE").ok();
        let (mut s, home) = session("shot");
        if let Some(i) = img {
            s.set_image(std::path::Path::new(&i)).unwrap();
        }
        let mut t = Tui::new(s);
        t.s.selected = ["alacritty", "kitty", "hyprland", "waybar", "btop", "vbars"].into_iter().collect();
        t.results.insert("kitty", (true, "changed ~/.config/kitty/kitty.conf; reloaded".into()));
        let (w, h) = (130u16, 36u16);
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        term.draw(|f| draw(f, &mut t)).unwrap();
        let buf = term.backend().buffer();
        // x y codepoint fg bg, for a rasterizer
        let mut ans = String::new();
        let rgb = |c: Color| match c {
            Color::Rgb(r, g, b) => format!("{r},{g},{b}"),
            _ => "-".into(),
        };
        for y in 0..h {
            for x in 0..w {
                let c = &buf[(x, y)];
                let ch = c.symbol().chars().next().unwrap_or(' ') as u32;
                ans += &format!("{x} {y} {ch} {} {}\n", rgb(c.fg), rgb(c.bg));
            }
        }
        std::fs::write(out, ans).unwrap();
        std::fs::remove_dir_all(home).ok();
    }
}
