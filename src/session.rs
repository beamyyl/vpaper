//! What the TUI, the GUI and the command line share: the picture, the scheme made from it, the
//! apps picked, and doing it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::apps::{self, APPS, App};
use crate::extract::{self, Backend, Extracted, Picture};
use crate::paths::Paths;
use crate::rice::{self, Last, Opts, Report, State};
use crate::scheme::{self, Ansi, Mode, Options, Scheme};
use crate::util;

pub struct Session {
    pub paths: Paths,
    pub image: PathBuf,
    /// who said this is the wallpaper ("GNOME", "--image"...)
    pub source: String,
    pub picture: Picture,
    pub backend: Backend,
    pub opts: Options,
    pub extracted: Extracted,
    pub scheme: Scheme,
    pub state: State,
    /// app ids
    pub selected: BTreeSet<&'static str>,
    pub reload: bool,
}

impl Session {
    pub fn new(paths: Paths, image: PathBuf, source: String, backend: Backend, opts: Options) -> anyhow::Result<Session> {
        let picture = Picture::load(&image).map_err(|e| anyhow::anyhow!("{}: {e}", paths.tilde(&image)))?;
        let extracted = extract::extract(&picture, backend);
        let scheme = scheme::build(&extracted, &opts);
        let state = rice::State::load(&paths)?;
        // what vpaper riced before is what you'll most likely want riced again
        let selected = APPS.iter().filter(|a| state.riced(a.id)).map(|a| a.id).collect();
        Ok(Session { paths, image, source, picture, backend, opts, extracted, scheme, state, selected, reload: true })
    }

    /// after changing the backend or options
    pub fn recompute(&mut self) {
        self.extracted = extract::extract(&self.picture, self.backend);
        self.scheme = scheme::build(&self.extracted, &self.opts);
    }

    /// just the scheme, after changing options (no need to look at the picture again)
    pub fn rebuild(&mut self) {
        self.scheme = scheme::build(&self.extracted, &self.opts);
    }

    pub fn set_image(&mut self, path: &Path) -> anyhow::Result<()> {
        let path = expand(&self.paths, path);
        self.picture = Picture::load(&path).map_err(|e| anyhow::anyhow!("{}: {e}", self.paths.tilde(&path)))?;
        self.image = path;
        self.source = "chosen".into();
        self.recompute();
        Ok(())
    }

    pub fn set_backend(&mut self, b: Backend) {
        self.backend = b;
        self.recompute();
    }

    pub fn toggle_mode(&mut self) {
        self.opts.mode = if self.opts.mode == Mode::Dark { Mode::Light } else { Mode::Dark };
        self.rebuild();
    }

    pub fn toggle_ansi(&mut self) {
        self.opts.ansi = if self.opts.ansi == Ansi::Semantic { Ansi::Image } else { Ansi::Semantic };
        self.rebuild();
    }

    pub fn toggle(&mut self, id: &'static str) {
        if !self.selected.remove(id) {
            self.selected.insert(id);
        }
    }

    pub fn select_installed(&mut self) {
        self.selected = APPS.iter().filter(|a| a.installed()).map(|a| a.id).collect();
    }

    pub fn select_all(&mut self) {
        self.selected = APPS.iter().map(|a| a.id).collect();
    }

    pub fn select_none(&mut self) {
        self.selected.clear();
    }

    pub fn selected_apps(&self) -> Vec<&'static App> {
        APPS.iter().filter(|a| self.selected.contains(a.id)).collect()
    }

    /// Rice the selected apps; one result each. The state is saved after every app, so an error
    /// halfway leaves an accurate record of what was done.
    pub fn apply(&mut self, apps: &[&'static App], dry_run: bool) -> Vec<(&'static App, anyhow::Result<Report>)> {
        let o = Opts { reload: self.reload, dry_run };
        let mut out = vec![];
        // what's on disk now, not what was there when this window opened
        let _lock = match self.fresh_state() {
            Ok(l) => l,
            Err(e) => return apps.iter().map(|a| (*a, Err(anyhow::anyhow!("{e:#}")))).collect(),
        };
        for app in apps {
            let r = rice::apply(&self.paths, &mut self.state, app, &self.scheme, &o);
            if !dry_run && let Err(e) = self.state.save(&self.paths) {
                out.push((*app, Err(e)));
                break;
            }
            out.push((*app, r));
        }
        if !dry_run && out.iter().any(|(_, r)| r.as_ref().is_ok_and(|r| !r.changed.is_empty() || !r.unchanged.is_empty())) {
            let s = &self.scheme;
            self.state.last = Some(Last {
                wallpaper: self.image.display().to_string(),
                backend: self.backend.name().into(),
                mode: if s.mode == Mode::Dark { "dark" } else { "light" }.into(),
                primary: s.primary.hex(),
                secondary: s.secondary.hex(),
                tertiary: s.tertiary.hex(),
                at: util::now(),
            });
            let _ = self.state.save(&self.paths);
            let _ = self.export();
        }
        out
    }

    pub fn restore(&mut self, apps: &[&'static App], full: bool) -> Vec<(&'static App, anyhow::Result<String>)> {
        let mut out = vec![];
        let _lock = match self.fresh_state() {
            Ok(l) => l,
            Err(e) => return apps.iter().map(|a| (*a, Err(anyhow::anyhow!("{e:#}")))).collect(),
        };
        for app in apps {
            let r = rice::restore(&self.paths, &mut self.state, app, full);
            if let Err(e) = self.state.save(&self.paths) {
                out.push((*app, Err(e)));
                break;
            }
            out.push((*app, r));
        }
        out
    }

    /// Lock the state and read it again: another vpaper may have changed it since this one
    /// started. Saving goes on under the lock this returns.
    fn fresh_state(&mut self) -> anyhow::Result<std::fs::File> {
        let lock = State::lock(&self.paths)?;
        self.state = State::load(&self.paths)?;
        Ok(lock)
    }

    /// ~/.cache/vpaper/colors.{json,sh,css}: the palette, for scripts and anything else
    pub fn export(&self) -> anyhow::Result<PathBuf> {
        let dir = &self.paths.cache;
        std::fs::create_dir_all(dir)?;
        let img = self.image.display().to_string();
        std::fs::write(dir.join("colors.json"), self.scheme.to_json(&img, self.backend.name()))?;
        std::fs::write(dir.join("colors.sh"), self.scheme.to_sh(&img))?;
        std::fs::write(dir.join("colors.css"), self.scheme.to_css())?;
        Ok(dir.clone())
    }

    pub fn riced(&self, app: &App) -> bool {
        self.state.riced(app.id)
    }
}

/// ~ and relative paths
pub fn expand(p: &Paths, path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    let path = match s.strip_prefix("~/") {
        Some(r) => p.home.join(r),
        None => path.to_path_buf(),
    };
    let path = if path.is_relative() { std::env::current_dir().map(|d| d.join(&path)).unwrap_or(path) } else { path };
    std::fs::canonicalize(&path).unwrap_or(path)
}

/// app names from the command line: ids, "installed", "all", "riced"
pub fn pick(names: &str, state: &State) -> anyhow::Result<Vec<&'static App>> {
    let mut out: Vec<&'static App> = vec![];
    for n in names.split([',', ' ']).map(str::trim).filter(|n| !n.is_empty()) {
        let add: Vec<&'static App> = match n {
            "all" => APPS.iter().collect(),
            "installed" => APPS.iter().filter(|a| a.installed()).collect(),
            "riced" => APPS.iter().filter(|a| state.riced(a.id)).collect(),
            _ => vec![apps::find(n).ok_or_else(|| anyhow::anyhow!("no app called {n} (vpaper --list)"))?],
        };
        for a in add {
            if !out.iter().any(|o| o.id == a.id) {
                out.push(a);
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_windows_at_once() {
        let home = std::env::temp_dir().join(format!("vpaper-session-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let p = Paths::for_home(home.clone());
        let conf = p.config.join("kitty/kitty.conf");
        std::fs::create_dir_all(conf.parent().unwrap()).unwrap();
        let original = "font_size 12\nbackground #1a1b26\ninclude theme.conf\n";
        std::fs::write(&conf, original).unwrap();
        let pic = |name: &str, c: [u8; 3]| {
            let path = home.join(name);
            let mut im = image::RgbImage::new(32, 32);
            for (x, _, px) in im.enumerate_pixels_mut() {
                *px = if x < 20 { image::Rgb(c) } else { image::Rgb([20, 20, 30]) };
            }
            im.save(&path).unwrap();
            path
        };
        let kitty = crate::apps::find("kitty").unwrap();
        let mut one = Session::new(p.clone(), pic("a.png", [240, 140, 40]), "test".into(), Backend::KMeans, Options::default()).unwrap();
        let mut two = Session::new(p.clone(), pic("b.png", [40, 140, 240]), "test".into(), Backend::KMeans, Options::default()).unwrap();
        one.reload = false;
        two.reload = false;
        // rice, rice, rice from both windows
        for _ in 0..3 {
            assert!(one.apply(&[kitty], false)[0].1.is_ok());
            assert!(two.apply(&[kitty], false)[0].1.is_ok());
        }
        // restoring from the window that opened before any of it
        let r = one.restore(&[kitty], false);
        assert!(r[0].1.is_ok(), "{:?}", r[0].1);
        assert_eq!(std::fs::read_to_string(&conf).unwrap(), original);
        std::fs::remove_dir_all(home).ok();
    }
}
