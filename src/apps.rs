//! The apps vpaper can rice, and how. Terminals and the like have well-known color keys: those
//! are set one by one (and added if missing). Window managers, bars and anything styled with CSS
//! name their colors however they like: there every color is remapped in place (see remap.rs).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::color::{Lch, Rgb};
use crate::edit::{self, Append, Field, FileRecord, Plan, Section, Value};
use crate::paths::Paths;
use crate::remap::{self, Hex0x, Profile};
use crate::scheme::{Mode, Scheme};

/// What a plan builder knows.
pub struct Cx<'a> {
    pub paths: &'a Paths,
    pub s: &'a Scheme,
    /// what vpaper already did to this app's files
    pub records: &'a BTreeMap<PathBuf, FileRecord>,
}

impl Cx<'_> {
    fn cfg(&self, rel: &str) -> PathBuf {
        self.paths.config.join(rel)
    }

    /// the first of these that exists, or the first
    fn cfg_any(&self, rels: &[&str]) -> PathBuf {
        rels.iter().map(|r| self.cfg(r)).find(|p| p.exists()).unwrap_or_else(|| self.cfg(rels[0]))
    }
}

pub type Build = fn(&Cx) -> Vec<Plan>;

pub struct App {
    pub id: &'static str,
    pub name: &'static str,
    pub group: &'static str,
    /// any of these on $PATH means it's installed
    pub bins: &'static [&'static str],
    /// what gets backed up: folders in ~/.config, or ~/files
    pub dirs: &'static [&'static str],
    /// makes a config if there's none (otherwise only changes one that's there)
    pub creates: bool,
    pub note: &'static str,
    pub build: Build,
    /// run after ricing, if the app is running: to make it pick up the new colors
    pub reload: &'static [&'static [&'static str]],
}

impl App {
    pub fn installed(&self) -> bool {
        let path = std::env::var_os("PATH").unwrap_or_default();
        self.bins.iter().any(|b| std::env::split_paths(&path).any(|d| is_exec(&d.join(b))))
    }

    pub fn configured(&self, p: &Paths) -> bool {
        self.dirs.iter().any(|d| dir_path(p, d).exists())
    }

    pub fn running(&self) -> bool {
        self.bins.iter().any(|b| crate::util::running(b))
    }
}

fn is_exec(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    p.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

pub fn dir_path(p: &Paths, d: &str) -> PathBuf {
    match d.strip_prefix("~/") {
        Some(r) => p.home.join(r),
        None => p.config.join(d),
    }
}

pub fn find(id: &str) -> Option<&'static App> {
    let id = id.to_ascii_lowercase();
    APPS.iter().find(|a| a.id == id || (id == "hypr" && a.id == "hyprland") || (id == "gtk4" || id == "gtk3") && a.id == "gtk")
}

// --- helpers -------------------------------------------------------------------------------------

fn field(id: impl Into<String>, section: Section, pattern: String, value: impl Into<Value>, append: Append) -> Field {
    Field { id: id.into(), section, pattern, value: value.into(), append }
}

fn fields(path: PathBuf, headers: bool, comments: &[&str], create: bool, fields: Vec<Field>) -> Plan {
    Plan::Fields { path, fields, headers, comments: comments.iter().map(|c| c.to_string()).collect(), create }
}

fn quoted(c: Rgb) -> String {
    format!("\"{}\"", c.hex())
}

/// rrggbb + the alpha the original had (or `default`)
fn keep_alpha(c: Rgb, default: &'static str) -> Value {
    let hex = c.bare();
    Value::Map(Rc::new(move |orig: &str| {
        let o = orig.trim().trim_start_matches('#');
        let a = if o.len() == 8 && o.chars().all(|c| c.is_ascii_hexdigit()) { &o[6..] } else { default };
        format!("{hex}{a}")
    }))
}

/// Every line with a color in it, recolored by role; lines are grouped by what comes before
/// their first color (`col.active_border = `, `client.focused`, `  background-color: `...).
fn remap_file(cx: &Cx, path: PathBuf, comments: &[&str], x: Hex0x) -> Option<Plan> {
    let text = std::fs::read_to_string(&path).ok()?;
    let rec = cx.records.get(&path);
    let is_comment = |l: &str| comments.iter().any(|c| l.trim_start().starts_with(c));
    let mut prefixes: Vec<String> = vec![];
    let mut current: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for l in text.lines().filter(|l| !is_comment(l)) {
        let Some(start) = remap::first_literal(l, x) else { continue };
        let prefix = l[..start].trim_start().to_string();
        if !prefixes.contains(&prefix) {
            prefixes.push(prefix.clone());
        }
        current.entry(prefix).or_default().push(l[start..].to_string());
    }
    // the config's own colors, as the user had them
    let mut values: Vec<String> = vec![];
    for p in &prefixes {
        match rec.and_then(|r| r.fields.get(p)) {
            Some(f) => values.extend(f.originals.iter().cloned()),
            None => values.extend(current[p].iter().cloned()),
        }
    }
    let prof = Profile::of(values.iter().map(String::as_str), x);
    let s = cx.s.clone();
    let fields = prefixes
        .into_iter()
        .map(|p| {
            let (s, key) = (s.clone(), p.clone());
            // a line that starts with its color: only lines that do
            let pattern = if p.is_empty() { r"^\s*((?i:#[0-9a-f]{3,8}\b|0x[0-9a-f]{6,8}\b|rgba?\().*)$".to_string() } else { format!(r"^\s*{}(.*)$", regex::escape(&p)) };
            field(p, Section::Any, pattern, Value::Map(Rc::new(move |v: &str| remap::recolor(v, &key, &prof, &s, x))), Append::No)
        })
        .collect();
    Some(Plan::Fields { path, fields, headers: false, comments: comments.iter().map(|c| c.to_string()).collect(), create: false })
}

fn remap_files(cx: &Cx, paths: Vec<PathBuf>, comments: &[&str], x: Hex0x) -> Vec<Plan> {
    let mut seen = vec![];
    paths
        .into_iter()
        .filter(|p| {
            let c = p.canonicalize().unwrap_or(p.clone());
            let new = !seen.contains(&c);
            seen.push(c);
            new
        })
        .filter_map(|p| remap_file(cx, p, comments, x))
        .collect()
}

/// files with this extension in a config folder (not in subfolders)
fn files_in(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_file() && p.extension().is_some_and(|e| e == ext)).collect();
    v.sort();
    v
}

/// n colors from a to b, the short way round the hue circle
fn ramp(a: Rgb, b: Rgb, n: usize) -> Vec<Rgb> {
    let (a, b) = (a.lch(), b.lch());
    (0..n)
        .map(|i| {
            let t = if n > 1 { i as f32 / (n - 1) as f32 } else { 0.0 };
            Lch::new(a.l + (b.l - a.l) * t, a.c + (b.c - a.c) * t, crate::color::hue_mix(a.h, b.h, t)).rgb()
        })
        .collect()
}

// --- terminals -----------------------------------------------------------------------------------

const ANSI_NAMES: [&str; 8] = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"];

fn alacritty(cx: &Cx) -> Vec<Plan> {
    let s = cx.s;
    let path = cx.cfg_any(&["alacritty/alacritty.toml"]);
    let mut v: Vec<(&str, &str, Rgb)> = vec![
        ("colors.primary", "background", s.background),
        ("colors.primary", "foreground", s.foreground),
        ("colors.cursor", "text", s.background),
        ("colors.cursor", "cursor", s.cursor),
        ("colors.selection", "text", s.selection_fg),
        ("colors.selection", "background", s.selection_bg),
    ];
    for (i, n) in ANSI_NAMES.iter().enumerate() {
        v.push(("colors.normal", n, s.ansi[i]));
    }
    for (i, n) in ANSI_NAMES.iter().enumerate() {
        v.push(("colors.bright", n, s.ansi[8 + i]));
    }
    let f = v
        .into_iter()
        .map(|(sec, key, c)| field(format!("{sec}.{key}"), Section::Named(sec.into()), edit::toml(key), quoted(c), Append::Line(format!("{key} = {}", quoted(c)))))
        .collect();
    vec![fields(path, true, &["#"], true, f)]
}

fn kitty(cx: &Cx) -> Vec<Plan> {
    let s = cx.s;
    let mut v: Vec<(String, Rgb)> = [
        ("background", s.background),
        ("foreground", s.foreground),
        ("cursor", s.cursor),
        ("cursor_text_color", s.background),
        ("selection_background", s.selection_bg),
        ("selection_foreground", s.selection_fg),
        ("url_color", s.secondary),
        ("active_border_color", s.primary),
        ("inactive_border_color", s.overlay),
        ("bell_border_color", s.red()),
        ("active_tab_background", s.primary),
        ("active_tab_foreground", s.background),
        ("inactive_tab_background", s.surface),
        ("inactive_tab_foreground", s.muted),
        ("tab_bar_background", s.background),
        ("mark1_background", s.primary),
        ("mark2_background", s.secondary),
        ("mark3_background", s.tertiary),
    ]
    .into_iter()
    .map(|(k, c)| (k.to_string(), c))
    .collect();
    v.extend((0..16).map(|i| (format!("color{i}"), s.ansi[i])));
    let f = v.into_iter().map(|(k, c)| field(k.clone(), Section::Any, edit::spaced(&k), c.hex(), Append::Line(format!("{k} {}", c.hex())))).collect();
    vec![fields(cx.cfg("kitty/kitty.conf"), false, &["#"], true, f)]
}

fn foot(cx: &Cx) -> Vec<Plan> {
    let s = cx.s;
    // foot 1.22 renamed [colors] to [colors-dark]: use whichever the file has
    let sec = || Section::FirstOf(vec!["colors-dark".into(), "colors".into()]);
    let mut v: Vec<(String, String)> = vec![
        ("background".into(), s.background.bare()),
        ("foreground".into(), s.foreground.bare()),
        ("cursor".into(), format!("{} {}", s.background.bare(), s.cursor.bare())),
        ("selection-foreground".into(), s.selection_fg.bare()),
        ("selection-background".into(), s.selection_bg.bare()),
        ("urls".into(), s.secondary.bare()),
    ];
    v.extend((0..8).map(|i| (format!("regular{i}"), s.ansi[i].bare())));
    v.extend((0..8).map(|i| (format!("bright{i}"), s.ansi[8 + i].bare())));
    let f = v.into_iter().map(|(k, c)| field(k.clone(), sec(), edit::ini(&k), c.clone(), Append::Line(format!("{k}={c}")))).collect();
    vec![fields(cx.cfg("foot/foot.ini"), true, &["#", ";"], true, f)]
}

fn ghostty(cx: &Cx) -> Vec<Plan> {
    let s = cx.s;
    let path = cx.cfg_any(&["ghostty/config", "ghostty/config.ghostty"]);
    let mut f: Vec<Field> = [
        ("background", s.background),
        ("foreground", s.foreground),
        ("cursor-color", s.cursor),
        ("cursor-text", s.background),
        ("selection-background", s.selection_bg),
        ("selection-foreground", s.selection_fg),
    ]
    .into_iter()
    .map(|(k, c)| field(k, Section::Any, edit::ini(k), c.hex(), Append::Line(format!("{k} = {}", c.hex()))))
    .collect();
    for i in 0..16 {
        let c = s.ansi[i].hex();
        f.push(field(format!("palette{i}"), Section::Any, format!(r"^\s*palette\s*=\s*{i}\s*=\s*(\S+)"), c.clone(), Append::Line(format!("palette = {i}={c}"))));
    }
    vec![fields(path, false, &["#"], true, f)]
}

// --- window managers -----------------------------------------------------------------------------

fn hyprland(cx: &Cx) -> Vec<Plan> {
    let mut v = remap_files(cx, vec![cx.cfg("hypr/hyprland.conf")], &["#"], Hex0x::Argb);
    v.extend(remap_files(cx, vec![cx.cfg("hypr/hyprland.lua")], &["--"], Hex0x::Argb));
    v.extend(remap_files(cx, vec![cx.cfg("hypr/hyprlock.conf")], &["#"], Hex0x::Argb));
    v
}

fn sway(cx: &Cx) -> Vec<Plan> {
    remap_files(cx, vec![cx.cfg("sway/config")], &["#"], Hex0x::Rgba)
}

fn i3(cx: &Cx) -> Vec<Plan> {
    remap_files(cx, vec![cx.cfg("i3/config")], &["#"], Hex0x::Rgba)
}

fn niri(cx: &Cx) -> Vec<Plan> {
    remap_files(cx, vec![cx.cfg("niri/config.kdl")], &["//"], Hex0x::Rgba)
}

fn labwc(cx: &Cx) -> Vec<Plan> {
    remap_files(cx, vec![cx.cfg("labwc/themerc-override")], &["#"], Hex0x::Rgba)
}

fn mango(cx: &Cx) -> Vec<Plan> {
    remap_files(cx, vec![cx.cfg("mango/config.conf")], &["#"], Hex0x::Rgba)
}

// --- bars, launchers, notifications ------------------------------------------------------------

fn waybar(cx: &Cx) -> Vec<Plan> {
    remap_files(cx, files_in(&cx.cfg("waybar"), "css"), &["/*", "*", "//"], Hex0x::Rgba)
}

fn polybar(cx: &Cx) -> Vec<Plan> {
    remap_files(cx, vec![cx.cfg_any(&["polybar/config.ini", "polybar/config"])], &[";", "#"], Hex0x::Argb)
}

fn rofi(cx: &Cx) -> Vec<Plan> {
    remap_files(cx, files_in(&cx.cfg("rofi"), "rasi"), &["//", "/*", "*"], Hex0x::Rgba)
}

fn wofi(cx: &Cx) -> Vec<Plan> {
    remap_files(cx, files_in(&cx.cfg("wofi"), "css"), &["/*", "*"], Hex0x::Rgba)
}

fn swaync(cx: &Cx) -> Vec<Plan> {
    remap_files(cx, files_in(&cx.cfg("swaync"), "css"), &["/*", "*"], Hex0x::Rgba)
}

fn tmux(cx: &Cx) -> Vec<Plan> {
    remap_files(cx, vec![cx.cfg("tmux/tmux.conf"), cx.paths.home.join(".tmux.conf")], &["#"], Hex0x::Rgba)
}

fn fuzzel(cx: &Cx) -> Vec<Plan> {
    let s = cx.s;
    let f = [
        ("background", s.background, "ee"),
        ("text", s.foreground, "ff"),
        ("prompt", s.primary, "ff"),
        ("placeholder", s.muted, "ff"),
        ("input", s.foreground, "ff"),
        ("match", s.primary, "ff"),
        ("selection", s.overlay, "ff"),
        ("selection-text", s.foreground, "ff"),
        ("selection-match", s.secondary, "ff"),
        ("counter", s.muted, "ff"),
        ("border", s.primary, "ff"),
    ]
    .into_iter()
    .map(|(k, c, a)| field(k, Section::Named("colors".into()), edit::ini(k), keep_alpha(c, a), Append::Line(format!("{k}={}{a}", c.bare()))))
    .collect();
    vec![fields(cx.cfg("fuzzel/fuzzel.ini"), true, &["#"], true, f)]
}

fn dunst(cx: &Cx) -> Vec<Plan> {
    let s = cx.s;
    let mut f = vec![field("global.frame_color", Section::Named("global".into()), edit::ini("frame_color"), quoted(s.primary), Append::Line(format!("frame_color = {}", quoted(s.primary))))];
    f.push(field("global.separator_color", Section::Named("global".into()), edit::ini("separator_color"), "frame", Append::No));
    for (sec, frame) in [("urgency_low", s.overlay), ("urgency_normal", s.primary), ("urgency_critical", s.red())] {
        for (k, c) in [("background", s.background), ("foreground", s.foreground), ("frame_color", frame), ("highlight", frame)] {
            let append = if k == "highlight" { Append::No } else { Append::Line(format!("{k} = {}", quoted(c))) };
            f.push(field(format!("{sec}.{k}"), Section::Named(sec.into()), edit::ini(k), quoted(c), append));
        }
    }
    vec![fields(cx.cfg("dunst/dunstrc"), true, &["#", ";"], true, f)]
}

fn mako(cx: &Cx) -> Vec<Plan> {
    let s = cx.s;
    let mut f: Vec<Field> = [("background-color", s.background), ("text-color", s.foreground), ("border-color", s.primary)]
        .into_iter()
        .map(|(k, c)| field(k, Section::Top, edit::ini(k), c.hex(), Append::Line(format!("{k}={}", c.hex()))))
        .collect();
    let pc = format!("over {}", s.overlay.hex());
    f.push(field("progress-color", Section::Top, edit::ini("progress-color"), pc.clone(), Append::Line(format!("progress-color={pc}"))));
    f.push(field(
        "critical.border-color",
        Section::Named("urgency=critical".into()),
        edit::ini("border-color"),
        s.red().hex(),
        Append::Line(format!("border-color={}", s.red().hex())),
    ));
    vec![fields(cx.cfg("mako/config"), true, &["#"], true, f)]
}

// --- tools ---------------------------------------------------------------------------------------

fn cava(cx: &Cx) -> Vec<Plan> {
    let s = cx.s;
    let sec = || Section::Named("color".into());
    // bottom to top: secondary, through the primary, to the tertiary
    let mut ramp8 = ramp(s.secondary, s.primary, 5);
    ramp8.extend(ramp(s.primary, s.tertiary, 4).into_iter().skip(1));
    let mut f = vec![
        field("gradient", sec(), edit::ini("gradient"), "1", Append::Line("gradient = 1".into())),
        field("gradient_count", sec(), edit::ini("gradient_count"), "8", Append::Line("gradient_count = 8".into())),
    ];
    for (i, c) in ramp8.iter().enumerate() {
        let k = format!("gradient_color_{}", i + 1);
        let v = format!("'{}'", c.hex());
        f.push(field(k.clone(), sec(), edit::ini(&k), v.clone(), Append::Line(format!("{k} = {v}"))));
    }
    vec![fields(cx.cfg("cava/config"), true, &["#", ";"], true, f)]
}

fn zathura(cx: &Cx) -> Vec<Plan> {
    let s = cx.s;
    let f = [
        ("default-bg", s.background),
        ("default-fg", s.foreground),
        ("statusbar-bg", s.surface),
        ("statusbar-fg", s.foreground),
        ("inputbar-bg", s.background),
        ("inputbar-fg", s.foreground),
        ("notification-bg", s.surface),
        ("notification-fg", s.foreground),
        ("notification-error-bg", s.red()),
        ("notification-error-fg", s.background),
        ("notification-warning-bg", s.yellow()),
        ("notification-warning-fg", s.background),
        ("highlight-color", s.secondary),
        ("highlight-active-color", s.primary),
        ("completion-bg", s.surface),
        ("completion-fg", s.foreground),
        ("completion-highlight-bg", s.primary),
        ("completion-highlight-fg", s.background),
        ("index-bg", s.background),
        ("index-fg", s.foreground),
        ("index-active-bg", s.overlay),
        ("index-active-fg", s.foreground),
        ("recolor-lightcolor", s.background),
        ("recolor-darkcolor", s.foreground),
    ]
    .into_iter()
    .map(|(k, c)| {
        let v = quoted(c);
        field(k, Section::Any, format!(r"^\s*set\s+{}\s+(.*?)\s*$", regex::escape(k)), v.clone(), Append::Line(format!("set {k} {v}")))
    })
    .collect();
    vec![fields(cx.cfg("zathura/zathurarc"), false, &["#"], true, f)]
}

fn btop(cx: &Cx) -> Vec<Plan> {
    let s = cx.s;
    let t = |k: &str, c: Rgb| format!("theme[{k}]=\"{}\"\n", c.hex());
    let mut th = String::from("# btop theme by vpaper, from the wallpaper\n");
    for (k, c) in [
        ("main_bg", s.background),
        ("main_fg", s.foreground),
        ("title", s.foreground),
        ("hi_fg", s.primary),
        ("selected_bg", s.overlay),
        ("selected_fg", s.foreground),
        ("inactive_fg", s.muted),
        ("graph_text", s.muted),
        ("meter_bg", s.overlay),
        ("proc_misc", s.secondary),
        ("cpu_box", s.primary),
        ("mem_box", s.secondary),
        ("net_box", s.tertiary),
        ("proc_box", s.primary),
        ("div_line", s.overlay),
    ] {
        th += &t(k, c);
    }
    let three = |name: &str, a: Rgb, b: Rgb| {
        let r = ramp(a, b, 3);
        t(&format!("{name}_start"), r[0]) + &t(&format!("{name}_mid"), r[1]) + &t(&format!("{name}_end"), r[2])
    };
    th += &three("temp", s.green(), s.red());
    th += &three("cpu", s.secondary, s.primary);
    th += &three("free", s.overlay, s.green());
    th += &three("cached", s.overlay, s.tertiary);
    th += &three("available", s.overlay, s.secondary);
    th += &three("used", s.overlay, s.primary);
    th += &three("download", s.overlay, s.secondary);
    th += &three("upload", s.overlay, s.tertiary);
    th += &three("process", s.secondary, s.primary);
    vec![
        Plan::Whole { path: cx.cfg("btop/themes/vpaper.theme"), content: th },
        // btop.conf is btop's own (it rewrites it on exit): only switch the theme if it's there
        fields(cx.cfg("btop/btop.conf"), false, &["#"], false, vec![field("color_theme", Section::Any, edit::ini("color_theme"), "\"vpaper\"", Append::No)]),
    ]
}

fn gtk(cx: &Cx) -> Vec<Plan> {
    let s = cx.s;
    let colors = [
        ("accent_color", s.primary),
        ("accent_bg_color", s.primary),
        ("accent_fg_color", s.background),
        ("window_bg_color", s.background),
        ("window_fg_color", s.foreground),
        ("view_bg_color", s.background),
        ("view_fg_color", s.foreground),
        ("headerbar_bg_color", s.surface),
        ("headerbar_fg_color", s.foreground),
        ("headerbar_backdrop_color", s.background),
        ("sidebar_bg_color", s.surface),
        ("sidebar_fg_color", s.foreground),
        ("card_bg_color", s.surface),
        ("card_fg_color", s.foreground),
        ("popover_bg_color", s.surface),
        ("popover_fg_color", s.foreground),
        ("dialog_bg_color", s.surface),
        ("dialog_fg_color", s.foreground),
        ("destructive_bg_color", s.red()),
        ("destructive_color", s.red()),
        ("success_color", s.green()),
        ("warning_color", s.yellow()),
        ("error_color", s.red()),
        // GTK 3 themes (Adwaita's names)
        ("theme_bg_color", s.background),
        ("theme_fg_color", s.foreground),
        ("theme_base_color", s.background),
        ("theme_text_color", s.foreground),
        ("theme_selected_bg_color", s.primary),
        ("theme_selected_fg_color", s.background),
    ];
    ["gtk-4.0/gtk.css", "gtk-3.0/gtk.css"]
        .into_iter()
        .map(|rel| {
            let f = colors
                .iter()
                .map(|(k, c)| field(*k, Section::Any, format!(r"^\s*@define-color\s+{k}\s+([^;]*);"), c.hex(), Append::Line(format!("@define-color {k} {};", c.hex()))))
                .collect();
            fields(cx.cfg(rel), false, &["/*", "*", "//"], true, f)
        })
        .collect()
}

fn nvim(cx: &Cx) -> Vec<Plan> {
    vec![Plan::Whole { path: cx.cfg("nvim/colors/vpaper.lua"), content: nvim_scheme(cx.s) }]
}

/// a small, complete Neovim colorscheme
fn nvim_scheme(s: &Scheme) -> String {
    let a = &s.ansi;
    let mut out = format!(
        "-- vpaper: colors from the wallpaper. :colorscheme vpaper\nvim.cmd('highlight clear')\nvim.o.background = '{}'\nvim.g.colors_name = 'vpaper'\nlocal h = function(g, o) vim.api.nvim_set_hl(0, g, o) end\n",
        if s.mode == Mode::Dark { "dark" } else { "light" }
    );
    let groups: Vec<(&str, String)> = vec![
        ("Normal", format!("fg = '{}', bg = '{}'", s.foreground.hex(), s.background.hex())),
        ("NormalFloat", format!("fg = '{}', bg = '{}'", s.foreground.hex(), s.surface.hex())),
        ("FloatBorder", format!("fg = '{}', bg = '{}'", s.primary.hex(), s.surface.hex())),
        ("Cursor", format!("fg = '{}', bg = '{}'", s.background.hex(), s.cursor.hex())),
        ("CursorLine", format!("bg = '{}'", s.surface.hex())),
        ("CursorLineNr", format!("fg = '{}', bold = true", s.primary.hex())),
        ("LineNr", format!("fg = '{}'", s.ansi[8].hex())),
        ("Visual", format!("bg = '{}'", s.selection_bg.hex())),
        ("Search", format!("fg = '{}', bg = '{}'", s.background.hex(), s.secondary.hex())),
        ("IncSearch", format!("fg = '{}', bg = '{}'", s.background.hex(), s.primary.hex())),
        ("CurSearch", "link = 'IncSearch'".into()),
        ("StatusLine", format!("fg = '{}', bg = '{}'", s.foreground.hex(), s.surface.hex())),
        ("StatusLineNC", format!("fg = '{}', bg = '{}'", s.muted.hex(), s.surface.hex())),
        ("WinSeparator", format!("fg = '{}'", s.overlay.hex())),
        ("VertSplit", "link = 'WinSeparator'".into()),
        ("Pmenu", format!("fg = '{}', bg = '{}'", s.foreground.hex(), s.surface.hex())),
        ("PmenuSel", format!("fg = '{}', bg = '{}'", s.background.hex(), s.primary.hex())),
        ("PmenuThumb", format!("bg = '{}'", s.overlay.hex())),
        ("TabLine", format!("fg = '{}', bg = '{}'", s.muted.hex(), s.surface.hex())),
        ("TabLineSel", format!("fg = '{}', bg = '{}'", s.background.hex(), s.primary.hex())),
        ("TabLineFill", format!("bg = '{}'", s.background.hex())),
        ("Folded", format!("fg = '{}', bg = '{}'", s.muted.hex(), s.surface.hex())),
        ("SignColumn", format!("bg = '{}'", s.background.hex())),
        ("NonText", format!("fg = '{}'", s.overlay.hex())),
        ("MatchParen", format!("fg = '{}', bold = true, underline = true", s.primary.hex())),
        ("Title", format!("fg = '{}', bold = true", s.primary.hex())),
        ("Directory", format!("fg = '{}'", s.primary.hex())),
        ("ErrorMsg", format!("fg = '{}'", a[1].hex())),
        ("WarningMsg", format!("fg = '{}'", a[3].hex())),
        ("Comment", format!("fg = '{}', italic = true", s.muted.hex())),
        ("Constant", format!("fg = '{}'", s.tertiary.hex())),
        ("String", format!("fg = '{}'", a[2].hex())),
        ("Character", "link = 'String'".into()),
        ("Number", format!("fg = '{}'", a[3].hex())),
        ("Boolean", "link = 'Number'".into()),
        ("Identifier", format!("fg = '{}'", s.foreground.hex())),
        ("Function", format!("fg = '{}'", s.primary.hex())),
        ("Statement", format!("fg = '{}'", s.secondary.hex())),
        ("Keyword", format!("fg = '{}', italic = true", s.secondary.hex())),
        ("Operator", format!("fg = '{}'", a[6].hex())),
        ("PreProc", format!("fg = '{}'", a[5].hex())),
        ("Type", format!("fg = '{}'", a[4].hex())),
        ("Special", format!("fg = '{}'", a[6].hex())),
        ("Delimiter", format!("fg = '{}'", s.muted.hex())),
        ("Todo", format!("fg = '{}', bg = '{}', bold = true", s.background.hex(), a[3].hex())),
        ("DiagnosticError", format!("fg = '{}'", a[1].hex())),
        ("DiagnosticWarn", format!("fg = '{}'", a[3].hex())),
        ("DiagnosticInfo", format!("fg = '{}'", a[4].hex())),
        ("DiagnosticHint", format!("fg = '{}'", a[6].hex())),
        ("DiffAdd", format!("fg = '{}'", a[2].hex())),
        ("DiffChange", format!("fg = '{}'", a[3].hex())),
        ("DiffDelete", format!("fg = '{}'", a[1].hex())),
        ("Added", "link = 'DiffAdd'".into()),
        ("Changed", "link = 'DiffChange'".into()),
        ("Removed", "link = 'DiffDelete'".into()),
        ("@variable", format!("fg = '{}'", s.foreground.hex())),
        ("@property", format!("fg = '{}'", a[12].hex())),
        ("@constructor", format!("fg = '{}'", a[4].hex())),
    ];
    for (g, o) in groups {
        out += &format!("h('{g}', {{ {o} }})\n");
    }
    for i in 0..16 {
        out += &format!("vim.g.terminal_color_{i} = '{}'\n", s.ansi[i].hex());
    }
    out
}

// --- the vim-style family: vrain, vbars, vtop, vimgram ------------------------------------------

/// `set color=#primary:#secondary` in a vimrc-style file
fn family(cx: &Cx, rel: &str) -> Vec<Plan> {
    let v = format!("{}:{}", cx.s.primary.hex(), cx.s.secondary.hex());
    let f = field("color", Section::Any, r"^\s*set\s+colou?r\s*=\s*(\S+)".into(), v.clone(), Append::Line(format!("set color={v}")));
    vec![fields(cx.cfg(rel), false, &["\"", "#"], true, vec![f])]
}

fn vimgram(cx: &Cx) -> Vec<Plan> {
    let v = format!("{}:{}", cx.s.primary.hex(), cx.s.secondary.hex());
    // not anchored: the whole JSON may be on one line
    let f = field("colorscheme", Section::Any, r#""colorscheme"\s*:\s*"([^"]*)""#.into(), v, Append::Json("colorscheme".into()));
    // vimgram needs its login there first: never made
    vec![fields(cx.cfg("vimgram/config.json"), false, &[], false, vec![f])]
}

macro_rules! app {
    ($id:literal, $name:literal, $group:literal, [$($bin:literal),*], [$($dir:literal),*], $creates:literal, $note:literal, $build:expr, [$([$($r:literal),*]),*]) => {
        App { id: $id, name: $name, group: $group, bins: &[$($bin),*], dirs: &[$($dir),*], creates: $creates, note: $note, build: $build, reload: &[$(&[$($r),*]),*] }
    };
}

pub static APPS: &[App] = &[
    app!("alacritty", "Alacritty", "terminal", ["alacritty"], ["alacritty"], true, "colors.* in alacritty.toml; reloads by itself", alacritty, []),
    app!("kitty", "kitty", "terminal", ["kitty"], ["kitty"], true, "color keys in kitty.conf, after any theme include", kitty, [["pkill", "-USR1", "-x", "kitty"]]),
    app!("foot", "foot", "terminal", ["foot"], ["foot"], true, "[colors] in foot.ini; new windows get them", foot, []),
    app!("ghostty", "Ghostty", "terminal", ["ghostty"], ["ghostty"], true, "colors and palette in its config; overrides any theme", ghostty, [["pkill", "-USR2", "-x", "ghostty"]]),
    app!("hyprland", "Hyprland", "window manager", ["Hyprland", "hyprland"], ["hypr"], false, "every color in hyprland.conf / .lua and hyprlock.conf", hyprland, [["hyprctl", "reload"]]),
    app!("sway", "sway", "window manager", ["sway"], ["sway"], false, "every color in the sway config", sway, [["swaymsg", "reload"]]),
    app!("i3", "i3", "window manager", ["i3"], ["i3"], false, "every color in the i3 config", i3, [["i3-msg", "reload"]]),
    app!("niri", "niri", "window manager", ["niri"], ["niri"], false, "every color in config.kdl; reloads by itself", niri, []),
    app!("labwc", "labwc", "window manager", ["labwc"], ["labwc"], false, "every color in themerc-override", labwc, [["labwc", "--reconfigure"]]),
    app!("mango", "MangoWC", "window manager", ["mango"], ["mango"], false, "every color in config.conf", mango, []),
    app!("waybar", "Waybar", "bar", ["waybar"], ["waybar"], false, "every color in its CSS files", waybar, [["pkill", "-USR2", "-x", "waybar"]]),
    app!("polybar", "Polybar", "bar", ["polybar"], ["polybar"], false, "every color in its config", polybar, [["polybar-msg", "cmd", "restart"]]),
    app!("rofi", "rofi", "launcher", ["rofi"], ["rofi"], false, "every color in its .rasi files", rofi, []),
    app!("wofi", "wofi", "launcher", ["wofi"], ["wofi"], false, "every color in its CSS", wofi, []),
    app!("fuzzel", "fuzzel", "launcher", ["fuzzel"], ["fuzzel"], true, "[colors] in fuzzel.ini", fuzzel, []),
    app!("dunst", "dunst", "notifications", ["dunst"], ["dunst"], true, "frame and urgency colors in dunstrc", dunst, [["dunstctl", "reload"]]),
    app!("mako", "mako", "notifications", ["mako"], ["mako"], true, "colors in mako's config", mako, [["makoctl", "reload"]]),
    app!("swaync", "SwayNC", "notifications", ["swaync"], ["swaync"], false, "every color in its CSS", swaync, [["swaync-client", "-rs"]]),
    app!("tmux", "tmux", "tool", ["tmux"], ["tmux", "~/.tmux.conf"], false, "every color in tmux.conf; source it to see them", tmux, []),
    app!("btop", "btop", "tool", ["btop"], ["btop"], true, "a vpaper theme in btop/themes, chosen in btop.conf", btop, []),
    app!("cava", "cava", "tool", ["cava"], ["cava"], true, "an 8-color gradient in [color]", cava, [["pkill", "-USR1", "-x", "cava"]]),
    app!("zathura", "zathura", "tool", ["zathura"], ["zathura"], true, "colors in zathurarc", zathura, []),
    app!("nvim", "Neovim", "tool", ["nvim"], ["nvim"], true, "colors/vpaper.lua: :colorscheme vpaper", nvim, []),
    app!("gtk", "GTK 3 / 4", "desktop", ["gtk4-launch", "gtk-launch", "gnome-shell"], ["gtk-4.0", "gtk-3.0"], true, "@define-color in gtk.css: libadwaita apps' accent and surfaces", gtk, []),
    app!("vrain", "vrain", "family", ["vrain"], ["vrain"], true, "set color=primary:secondary in vrainrc", |cx| family(cx, "vrain/vrainrc"), []),
    app!("vbars", "vbars", "family", ["vbars"], ["vbars"], true, "set color=primary:secondary in vbarsrc", |cx| family(cx, "vbars/vbarsrc"), []),
    app!("vtop", "vtop", "family", ["vtop"], ["vtop"], true, "set color=primary:secondary in vtoprc", |cx| family(cx, "vtop/vtoprc"), []),
    app!("vimgram", "vimgram", "family", ["vimgram"], ["vimgram"], false, "its colorscheme, primary to secondary", vimgram, []),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique() {
        let mut ids: Vec<&str> = APPS.iter().map(|a| a.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), APPS.len());
    }
}
