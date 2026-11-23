mod apps;
mod color;
mod edit;
mod extract;
#[cfg(feature = "gui")]
mod gui;
mod paths;
mod remap;
mod rice;
mod scheme;
mod session;
mod tui;
mod util;
mod wallpaper;

use std::io::IsTerminal;
use std::path::PathBuf;

use anyhow::{Context, bail};

use apps::APPS;
use extract::Backend;
use paths::Paths;
use scheme::{Ansi, Mode, Options};
use session::Session;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn usage() -> String {
    let backends: Vec<String> = Backend::ALL.iter().map(|b| format!("  {:<11}{}", b.name(), b.about())).collect();
    format!(
        "vpaper {VERSION}: rice your apps with your wallpaper's colors

usage: vpaper [options]                 pick apps in a window (or the terminal), then rice them
       vpaper --apply APPS [options]    rice them now
       vpaper --restore [APPS]          put their colors back

  -i, --image PATH     use this picture, not the wallpaper on screen
  -b, --backend NAME   how colors are taken from it (see below)
                       [the last one used, at first kmeans]
  -m, --mode MODE      dark or light               [the last one used, at first dark]
      --ansi STYLE     the 16 terminal colors: semantic (red stays reddish...)
                       or image (the picture's colors, as pywal does)     [semantic]
      --saturation N   0 grey .. 1 as found .. 2 twice as colorful              [1]
      --contrast N     0.5 soft .. 1 .. 1.5 hard                                [1]
  -a, --apply APPS     rice these apps (comma-separated ids, installed, all)
  -r, --restore [APPS] put back the colors vpaper changed (default: every app it
                       riced); everything else you changed since stays
      --full           with --restore: put the whole config folder back from the
                       backup made before vpaper first touched it
  -n, --dry-run        with --apply: show which files would change
      --no-reload      don't tell running apps to reload
  -p, --print          show the palette and exit
      --json           print the scheme as JSON and exit
  -l, --list           list the apps: installed, configured, riced
      --backups        list the backups
      --tui            the terminal interface, even in a graphical session
      --gui            the GTK window (if vpaper was built with it)
  -h, --help           this help
  -V, --version

backends:
{}

Configs are backed up whole to ~/.local/share/vpaper/backups/APP before vpaper changes them,
and the original value of every color it changes is kept, for --restore. The palette is also
written to ~/.cache/vpaper/colors.{{json,sh,css}} for your own scripts.
",
        backends.join("\n")
    )
}

#[derive(Default)]
struct Args {
    image: Option<PathBuf>,
    backend: Option<Backend>,
    opts: Options,
    apply: Option<String>,
    restore: Option<String>,
    full: bool,
    dry_run: bool,
    no_reload: bool,
    print: bool,
    json: bool,
    list: bool,
    backups: bool,
    tui: bool,
    gui: bool,
    mode_given: bool,
}

fn parse_args() -> anyhow::Result<Args> {
    let mut a = Args::default();
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < raw.len() {
        let (flag, inline) = match raw[i].split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_string(), Some(v.to_string())),
            _ => (raw[i].clone(), None),
        };
        let mut value = |name: &str| -> anyhow::Result<String> {
            if let Some(v) = inline.clone() {
                return Ok(v);
            }
            i += 1;
            raw.get(i).cloned().with_context(|| format!("{name} needs a value"))
        };
        // an optional value: the next word, if it isn't another option
        let optional = |i: &mut usize| -> Option<String> {
            if inline.is_some() {
                return inline.clone();
            }
            match raw.get(*i + 1) {
                Some(v) if !v.starts_with('-') => {
                    *i += 1;
                    Some(v.clone())
                }
                _ => None,
            }
        };
        match flag.as_str() {
            "-h" | "--help" => {
                print!("{}", usage());
                std::process::exit(0);
            }
            "-V" | "--version" => {
                println!("vpaper {VERSION}{}", if cfg!(feature = "gui") { " (gtk4)" } else { " (tui only)" });
                std::process::exit(0);
            }
            "-i" | "--image" => a.image = Some(PathBuf::from(value(&flag)?)),
            "-b" | "--backend" => {
                let v = value(&flag)?;
                a.backend = Some(Backend::parse(&v).with_context(|| format!("no backend called {v}: {}", Backend::ALL.map(|b| b.name()).join(", ")))?);
            }
            "-m" | "--mode" => {
                a.mode_given = true;
                a.opts.mode = match value(&flag)?.as_str() {
                    "dark" | "d" => Mode::Dark,
                    "light" | "l" => Mode::Light,
                    v => bail!("--mode: dark or light, not {v}"),
                }
            }
            "--ansi" => {
                a.opts.ansi = match value(&flag)?.as_str() {
                    "semantic" => Ansi::Semantic,
                    "image" | "wal" => Ansi::Image,
                    v => bail!("--ansi: semantic or image, not {v}"),
                }
            }
            "--saturation" => a.opts.saturation = value(&flag)?.parse().ok().filter(|v: &f32| (0.0..=3.0).contains(v)).context("--saturation: 0 to 3")?,
            "--contrast" => a.opts.contrast = value(&flag)?.parse().ok().filter(|v: &f32| (0.3..=2.0).contains(v)).context("--contrast: 0.3 to 2")?,
            "-a" | "--apply" => a.apply = Some(value(&flag)?),
            "-r" | "--restore" => a.restore = Some(optional(&mut i).unwrap_or_else(|| "riced".into())),
            "--full" => a.full = true,
            "-n" | "--dry-run" => a.dry_run = true,
            "--no-reload" => a.no_reload = true,
            "-p" | "--print" => a.print = true,
            "--json" => a.json = true,
            "-l" | "--list" => a.list = true,
            "--backups" => a.backups = true,
            "--tui" => a.tui = true,
            "--gui" => a.gui = true,
            f => bail!("unknown option {f} (vpaper --help)"),
        }
        i += 1;
    }
    if a.full && a.restore.is_none() {
        bail!("--full goes with --restore");
    }
    Ok(a)
}

fn main() {
    if let Err(e) = run() {
        eprintln!("vpaper: {e:#}");
        std::process::exit(1);
    }
}

/// a colored block, for the terminal
fn swatch(c: color::Rgb) -> String {
    format!("\x1b[48;2;{};{};{}m    \x1b[0m", c.0, c.1, c.2)
}

fn run() -> anyhow::Result<()> {
    let a = parse_args()?;
    let p = Paths::from_env();

    if a.list {
        let state = rice::State::load(&p)?;
        println!("{:<11}{:<16}{:<11}{:<8}{:<7}what changes", "app", "kind", "installed", "config", "riced");
        for app in APPS {
            let yn = |b: bool| if b { "yes" } else { "-" };
            println!("{:<11}{:<16}{:<11}{:<8}{:<7}{}", app.id, app.group, yn(app.installed()), yn(app.configured(&p)), yn(state.riced(app.id)), app.note);
        }
        return Ok(());
    }
    if a.backups {
        let mut any = false;
        for app in APPS {
            for b in rice::backups(&p, app) {
                any = true;
                println!("{:<11}{}", app.id, p.tilde(&b));
            }
        }
        if !any {
            println!("no backups yet");
        }
        return Ok(());
    }
    if let Some(names) = &a.restore {
        let _lock = rice::State::lock(&p)?;
        let mut state = rice::State::load(&p)?;
        let list = session::pick(names, &state)?;
        if list.is_empty() {
            println!("nothing to restore: vpaper hasn't riced anything");
            return Ok(());
        }
        let mut failed = false;
        for app in list {
            match rice::restore(&p, &mut state, app, a.full) {
                Ok(msg) => println!("{:<11}{msg}", app.id),
                Err(e) => {
                    failed = true;
                    println!("{:<11}{e:#}", app.id)
                }
            }
            state.save(&p)?;
        }
        if failed {
            std::process::exit(1);
        }
        return Ok(());
    }

    let (image, source) = match &a.image {
        Some(i) => (session::expand(&p, i), "--image".to_string()),
        None => match wallpaper::detect(&p) {
            Some((path, who)) => (path, who.to_string()),
            None => bail!("can't tell what your wallpaper is: give it with --image PATH"),
        },
    };
    // the backend and mode used last time, unless told otherwise
    let last = rice::State::load(&p)?.last;
    let backend = a.backend.or_else(|| last.as_ref().and_then(|l| Backend::parse(&l.backend))).unwrap_or(Backend::KMeans);
    let mut opts = a.opts.clone();
    if !a.mode_given && last.as_ref().is_some_and(|l| l.mode == "light") {
        opts.mode = Mode::Light;
    }
    let mut s = Session::new(p.clone(), image, source, backend, opts)?;
    s.reload = !a.no_reload;

    if a.json {
        print!("{}", s.scheme.to_json(&s.image.display().to_string(), backend.name()));
        return Ok(());
    }
    if a.print {
        print_palette(&s);
        return Ok(());
    }
    if let Some(names) = &a.apply {
        let list = session::pick(names, &s.state)?;
        let mut failed = false;
        for (app, r) in s.apply(&list, a.dry_run) {
            match r {
                Ok(rep) if a.dry_run => println!("{:<11}would change {}", app.id, rep.changed.iter().map(|f| p.tilde(f)).collect::<Vec<_>>().join(", ")),
                Ok(rep) => println!("{:<11}{}", app.id, rep.summary(&p)),
                Err(e) => {
                    failed = true;
                    println!("{:<11}error: {e:#}", app.id)
                }
            }
        }
        if failed {
            std::process::exit(1);
        }
        return Ok(());
    }

    // the interface: a window if there's a screen and vpaper has GTK, else the terminal
    let graphical = std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some();
    if a.gui && !cfg!(feature = "gui") {
        bail!("this vpaper was built without the GTK window (cargo build --features gui)");
    }
    #[cfg(feature = "gui")]
    if a.gui || (graphical && !a.tui) {
        if gui::available() {
            return gui::run(s);
        }
        if a.gui {
            bail!("GTK can't open the display (vpaper --tui works without one)");
        }
    }
    let _ = graphical;
    if !std::io::stdout().is_terminal() {
        bail!("no terminal to draw in: use --apply, --print or --json");
    }
    tui::run(s)
}

fn print_palette(s: &Session) {
    let p = &s.paths;
    let sc = &s.scheme;
    println!("{} ({}), {}", p.tilde(&s.image), s.source, s.backend.name());
    println!();
    print!("found      ");
    for sw in s.extracted.swatches.iter().take(12) {
        print!("{}", swatch(sw.rgb));
    }
    println!();
    for (name, c) in [("primary", sc.primary), ("secondary", sc.secondary), ("tertiary", sc.tertiary), ("background", sc.background), ("surface", sc.surface), ("foreground", sc.foreground)] {
        println!("{name:<11}{} {}", swatch(c), c.hex());
    }
    print!("terminal   ");
    for c in &sc.ansi[..8] {
        print!("{}", swatch(*c));
    }
    print!("\n           ");
    for c in &sc.ansi[8..] {
        print!("{}", swatch(*c));
    }
    println!();
}
