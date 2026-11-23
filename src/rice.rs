//! Ricing an app and taking it back: backups of its whole config folder, the record of every
//! original color (in ~/.local/share/vpaper/state.json), and putting them back.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::apps::{self, App, Cx};
use crate::edit::{self, FileRecord, Outcome};
use crate::paths::Paths;
use crate::scheme::Scheme;
use crate::util;

/// how many dated backups to keep per app, besides the first one
const KEEP: usize = 5;

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub apps: BTreeMap<String, AppState>,
    /// the last scheme applied
    #[serde(default)]
    pub last: Option<Last>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct AppState {
    pub files: BTreeMap<PathBuf, FileRecord>,
    /// when it was first and last riced
    pub first: u64,
    pub last: u64,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Last {
    pub wallpaper: String,
    pub backend: String,
    pub mode: String,
    pub primary: String,
    pub secondary: String,
    pub tertiary: String,
    pub at: u64,
}

impl State {
    pub fn load(p: &Paths) -> anyhow::Result<State> {
        match std::fs::read_to_string(p.state()) {
            Ok(s) => serde_json::from_str(&s).map_err(|e| anyhow::anyhow!("{}: {e}", p.state().display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(&self, p: &Paths) -> anyhow::Result<()> {
        std::fs::create_dir_all(&p.data)?;
        let tmp = p.state().with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)? + "\n")?;
        std::fs::rename(tmp, p.state())?;
        Ok(())
    }

    /// Hold this while reading, changing and saving the state, so two vpapers (a window and a
    /// command, say) can't overwrite each other's record of the original colors.
    pub fn lock(p: &Paths) -> anyhow::Result<std::fs::File> {
        std::fs::create_dir_all(&p.data)?;
        let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(p.data.join("lock"))?;
        f.lock()?;
        Ok(f)
    }

    pub fn riced(&self, id: &str) -> bool {
        self.apps.get(id).is_some_and(|a| !a.files.is_empty())
    }
}

/// FNV-1a: stable across Rust versions, unlike DefaultHasher
pub fn checksum(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

fn file_sum(path: &Path) -> Option<String> {
    std::fs::read(path).ok().map(|b| checksum(&b))
}

// A checksum of each file as vpaper last left it, one small file each in
// ~/.local/share/vpaper/written (kept out of state.json, so that whatever happens to that, these
// survive). A file with no record that still matches is one whose record was lost: its colors are
// vpaper's, and its originals come from the first backup.

fn marker(p: &Paths, path: &Path) -> PathBuf {
    p.data.join("written").join(checksum(path.as_os_str().as_encoded_bytes()))
}

fn written(p: &Paths, path: &Path) -> Option<String> {
    let s = std::fs::read_to_string(marker(p, path)).ok()?;
    let (sum, of) = s.split_once('\n')?;
    (Path::new(of.trim_end_matches('\n')) == path).then(|| sum.to_string())
}

fn set_written(p: &Paths, path: &Path, sum: &str) -> anyhow::Result<()> {
    std::fs::create_dir_all(p.data.join("written"))?;
    std::fs::write(marker(p, path), format!("{sum}\n{}\n", path.display()))?;
    Ok(())
}

fn forget_written(p: &Paths, app: &App) {
    let dirs: Vec<PathBuf> = app.dirs.iter().map(|d| apps::dir_path(p, d)).collect();
    for e in std::fs::read_dir(p.data.join("written")).into_iter().flatten().flatten() {
        let of = std::fs::read_to_string(e.path()).ok().and_then(|s| s.lines().nth(1).map(PathBuf::from));
        if of.is_some_and(|of| dirs.iter().any(|d| of.starts_with(d))) {
            std::fs::remove_file(e.path()).ok();
        }
    }
}

// --- backups -------------------------------------------------------------------------------------

pub fn backup_dir(p: &Paths, app: &App) -> PathBuf {
    p.backups().join(app.id)
}

/// the backups of an app, oldest first: ("original" first, then the dated ones)
pub fn backups(p: &Paths, app: &App) -> Vec<PathBuf> {
    let dir = backup_dir(p, app);
    let mut v: Vec<PathBuf> = std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    v.sort_by_key(|p| (p.file_name().is_none_or(|n| n != "original"), p.file_name().map(|n| n.to_owned())));
    v
}

/// Copy everything of the app's (its config folders, or files) to backups/<app>/<label>.
pub fn backup(p: &Paths, app: &App) -> anyhow::Result<Option<PathBuf>> {
    let existing: Vec<&str> = app.dirs.iter().copied().filter(|d| apps::dir_path(p, d).exists()).collect();
    if existing.is_empty() {
        return Ok(None);
    }
    let root = backup_dir(p, app);
    let label = if root.join("original").exists() { util::stamp(util::now()).replace([' ', ':'], "-") } else { "original".into() };
    let mut dest = root.join(&label);
    let mut n = 1;
    while dest.exists() {
        n += 1;
        dest = root.join(format!("{label}-{n}"));
    }
    std::fs::create_dir_all(&dest)?;
    for d in existing {
        let name = d.trim_start_matches("~/");
        copy(&apps::dir_path(p, d), &dest.join(name))?;
    }
    // the first one stays; of the dated ones, the newest few
    let dated: Vec<PathBuf> = backups(p, app).into_iter().filter(|b| b.file_name().is_some_and(|n| n != "original")).collect();
    if dated.len() > KEEP {
        for old in &dated[..dated.len() - KEEP] {
            std::fs::remove_dir_all(old).ok();
        }
    }
    Ok(Some(dest))
}

/// Where a config file is in an app's first backup.
fn in_original(p: &Paths, app: &App, path: &Path) -> Option<PathBuf> {
    let original = backup_dir(p, app).join("original");
    if !original.exists() {
        return None;
    }
    app.dirs.iter().find_map(|d| {
        let live = apps::dir_path(p, d);
        let name = d.trim_start_matches("~/");
        if path == live {
            Some(original.join(name))
        } else {
            path.strip_prefix(&live).ok().map(|rel| original.join(name).join(rel))
        }
    })
}

/// The record a file would have had, made from its copy in the first backup: what vpaper would
/// have noted, had it been applying the plan to that copy.
fn record_from_backup(p: &Paths, app: &App, plan: &edit::Plan) -> anyhow::Result<FileRecord> {
    let path = plan.path();
    let mut rec = FileRecord::default();
    let Some(copy) = in_original(p, app, path).filter(|c| c.is_file()) else {
        // not in the backup: vpaper made it
        rec.created = true;
        return Ok(rec);
    };
    let tmp = p.data.join(format!("recover-{}", std::process::id()));
    std::fs::create_dir_all(&tmp)?;
    let scratch = tmp.join("file");
    std::fs::copy(&copy, &scratch)?;
    let scratch_plan = match plan {
        edit::Plan::Fields { fields, headers, comments, create, .. } => {
            edit::Plan::Fields { path: scratch.clone(), fields: fields.clone(), headers: *headers, comments: comments.clone(), create: *create }
        }
        edit::Plan::Whole { content, .. } => edit::Plan::Whole { path: scratch.clone(), content: content.clone() },
    };
    let r = edit::apply(&scratch_plan, &mut rec);
    std::fs::remove_dir_all(&tmp).ok();
    r?;
    Ok(rec)
}

/// cp -a, more or less: links stay links
fn copy(from: &Path, to: &Path) -> anyhow::Result<()> {
    let meta = std::fs::symlink_metadata(from)?;
    if meta.file_type().is_symlink() {
        let target = std::fs::read_link(from)?;
        std::os::unix::fs::symlink(target, to)?;
    } else if meta.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            copy(&e.path(), &to.join(e.file_name()))?;
        }
        std::fs::set_permissions(to, meta.permissions())?;
    } else if meta.is_file() {
        std::fs::copy(from, to)?;
    }
    // sockets, fifos: not config
    Ok(())
}

// --- ricing --------------------------------------------------------------------------------------

#[derive(Debug, Default)]
pub struct Report {
    pub changed: Vec<PathBuf>,
    pub unchanged: Vec<PathBuf>,
    /// files it could have changed, and why it didn't
    pub skipped: Vec<(PathBuf, &'static str)>,
    pub backup: Option<PathBuf>,
    pub reloaded: bool,
}

impl Report {
    pub fn summary(&self, p: &Paths) -> String {
        let mut parts = vec![];
        if !self.changed.is_empty() {
            parts.push(format!("changed {}", self.changed.iter().map(|f| p.tilde(f)).collect::<Vec<_>>().join(", ")));
        }
        if !self.unchanged.is_empty() && self.changed.is_empty() {
            parts.push("already these colors".into());
        }
        if self.changed.is_empty() && self.unchanged.is_empty() {
            let why: Vec<&str> = self.skipped.iter().map(|s| s.1).collect();
            parts.push(if why.is_empty() { "nothing to change".into() } else { why[0].into() });
        }
        if self.reloaded {
            parts.push("reloaded".into());
        }
        parts.join("; ")
    }
}

pub struct Opts {
    pub reload: bool,
    /// show what would change, write nothing
    pub dry_run: bool,
}

/// Rice one app with a scheme.
pub fn apply(p: &Paths, state: &mut State, app: &App, s: &Scheme, o: &Opts) -> anyhow::Result<Report> {
    let mut rep = Report::default();
    let empty = BTreeMap::new();
    let records = state.apps.get(app.id).map(|a| &a.files).unwrap_or(&empty);
    let mut plans = (app.build)(&Cx { paths: p, s, records });
    // A file still exactly as vpaper left it, but with no record of what it had before (lost
    // to another vpaper saving an older state, say): its colors are vpaper's, not the user's.
    // Recording them as the originals would make the last rice the thing --restore goes back
    // to, so the originals are taken from the first backup instead.
    let mut recovered: BTreeMap<PathBuf, FileRecord> = BTreeMap::new();
    for plan in &plans {
        let path = plan.path();
        let known = state.apps.get(app.id).is_some_and(|a| a.files.contains_key(path));
        if !known && written(p, path).is_some_and(|w| file_sum(path).as_ref() == Some(&w)) {
            recovered.insert(path.to_path_buf(), record_from_backup(p, app, plan)?);
        }
    }
    if !recovered.is_empty() && !o.dry_run {
        let entry = state.apps.entry(app.id.to_string()).or_insert_with(|| AppState { first: util::now(), ..Default::default() });
        entry.files.extend(recovered);
        // again, now that the remapped configs can see their real original colors
        plans = (app.build)(&Cx { paths: p, s, records: &state.apps[app.id].files });
    }
    if plans.is_empty() {
        rep.skipped.push((apps::dir_path(p, app.dirs[0]), "no config to change"));
        return Ok(rep);
    }
    if o.dry_run {
        for plan in &plans {
            rep.changed.push(plan.path().to_path_buf());
        }
        return Ok(rep);
    }
    // the folder as it is now, before anything is touched
    let will_write = plans.iter().any(|pl| pl.path().exists() || matches!(pl, edit::Plan::Whole { .. }) || app.creates);
    if will_write {
        rep.backup = backup(p, app)?;
    }
    let now = util::now();
    let mut state_written: Vec<(PathBuf, String)> = vec![];
    let entry = state.apps.entry(app.id.to_string()).or_insert_with(|| AppState { first: now, ..Default::default() });
    for plan in &plans {
        let path = plan.path().to_path_buf();
        let rec = entry.files.entry(path.clone()).or_default();
        let res = edit::apply(plan, rec);
        let untouched = *rec == FileRecord::default() || (rec.fields.is_empty() && !rec.created && rec.original.is_none());
        match res {
            Ok(Outcome::Changed) => rep.changed.push(path.clone()),
            Ok(Outcome::Unchanged) => rep.unchanged.push(path.clone()),
            Ok(Outcome::NoFile) => rep.skipped.push((path.clone(), "no config to change")),
            Ok(Outcome::NothingToChange) => rep.skipped.push((path.clone(), "no colors in its config")),
            Err(e) => {
                if untouched {
                    entry.files.remove(&path);
                }
                return Err(e.context(p.tilde(&path)));
            }
        }
        if untouched {
            entry.files.remove(&path);
        } else if let Some(sum) = file_sum(&path) {
            state_written.push((path.clone(), sum));
        } else {
            state_written.push((path.clone(), String::new()));
        }
    }
    entry.last = now;
    if entry.files.is_empty() {
        state.apps.remove(app.id);
    }
    for (path, sum) in state_written {
        if sum.is_empty() {
            std::fs::remove_file(marker(p, &path)).ok();
        } else {
            set_written(p, &path, &sum)?;
        }
    }
    if o.reload && !rep.changed.is_empty() && app.running() {
        for cmd in app.reload {
            rep.reloaded |= util::run_quiet(cmd);
        }
    }
    Ok(rep)
}

/// Put an app's colors back as they were before vpaper; everything else in its config stays as
/// it is now. `full`: put the whole folder back from its first backup instead (what's there now
/// is backed up first).
pub fn restore(p: &Paths, state: &mut State, app: &App, full: bool) -> anyhow::Result<String> {
    if full {
        let original = backup_dir(p, app).join("original");
        if !original.exists() {
            anyhow::bail!("{}: no backup", app.id);
        }
        let now = backup(p, app)?;
        for d in app.dirs {
            let name = d.trim_start_matches("~/");
            let src = original.join(name);
            let dst = apps::dir_path(p, d);
            if !src.exists() {
                continue;
            }
            if dst.is_dir() {
                std::fs::remove_dir_all(&dst)?;
            } else if dst.exists() {
                std::fs::remove_file(&dst)?;
            }
            copy(&src, &dst)?;
        }
        state.apps.remove(app.id);
        forget_written(p, app);
        return Ok(format!("folder back from {}{}", p.tilde(&original), now.map(|n| format!(" (what was there: {})", p.tilde(&n))).unwrap_or_default()));
    }
    let Some(a) = state.apps.get(app.id) else {
        anyhow::bail!("{}: not riced by vpaper", app.id);
    };
    let mut done = vec![];
    for (path, rec) in &a.files {
        edit::restore(path, rec).map_err(|e| e.context(p.tilde(path)))?;
        done.push(p.tilde(path));
    }
    state.apps.remove(app.id);
    forget_written(p, app);
    Ok(format!("colors back in {}", done.join(", ")))
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::{Backend, Picture, extract};
    use crate::scheme::{Options, build};

    fn home(name: &str) -> Paths {
        let h = std::env::temp_dir().join(format!("vpaper-rice-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&h);
        Paths::for_home(h)
    }

    fn scheme(c: crate::color::Rgb) -> Scheme {
        let mut pixels = vec![crate::color::Rgb(20, 20, 30); 6000];
        pixels.extend(vec![c; 4000]);
        build(&extract(&Picture { w: 100, h: 100, pixels }, Backend::KMeans), &Options::default())
    }

    const O: Opts = Opts { reload: false, dry_run: false };

    #[test]
    fn rice_twice_and_restore() {
        let p = home("alacritty");
        let dir = p.config.join("alacritty");
        std::fs::create_dir_all(dir.join("themes")).unwrap();
        let original = "[font]\nsize = 12\n\n[colors.primary]\nbackground = \"#1a1b26\"\n";
        std::fs::write(dir.join("alacritty.toml"), original).unwrap();
        std::fs::write(dir.join("themes/x.toml"), "theme").unwrap();
        let app = apps::find("alacritty").unwrap();
        let mut st = State::default();
        let r = apply(&p, &mut st, app, &scheme(crate::color::Rgb(240, 140, 40)), &O).unwrap();
        assert_eq!(r.changed.len(), 1);
        // the whole folder was backed up, as it was
        let b = r.backup.unwrap();
        assert!(b.ends_with("original"));
        assert_eq!(std::fs::read_to_string(b.join("alacritty/alacritty.toml")).unwrap(), original);
        assert_eq!(std::fs::read_to_string(b.join("alacritty/themes/x.toml")).unwrap(), "theme");
        // many more wallpapers: the first backup stays, of the rest the newest five
        for i in 0..8u8 {
            apply(&p, &mut st, app, &scheme(crate::color::Rgb(40, 140, 30 * i)), &O).unwrap();
        }
        let all = backups(&p, app);
        assert_eq!(all.len(), 1 + KEEP);
        assert_eq!(std::fs::read_to_string(all[0].join("alacritty/alacritty.toml")).unwrap(), original);
        let s2 = scheme(crate::color::Rgb(40, 140, 240));
        apply(&p, &mut st, app, &s2, &O).unwrap();
        let now = std::fs::read_to_string(dir.join("alacritty.toml")).unwrap();
        assert!(now.contains(&s2.background.hex()) && now.contains("size = 12"));
        // state survives a save and load
        st.save(&p).unwrap();
        let mut st = State::load(&p).unwrap();
        assert!(st.riced("alacritty"));
        // the user changes their font meanwhile
        std::fs::write(dir.join("alacritty.toml"), now.replace("size = 12", "size = 15")).unwrap();
        restore(&p, &mut st, app, false).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("alacritty.toml")).unwrap(), original.replace("size = 12", "size = 15"));
        assert!(!st.riced("alacritty"));
        // or the whole folder back
        apply(&p, &mut st, app, &s2, &O).unwrap();
        restore(&p, &mut st, app, true).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("alacritty.toml")).unwrap(), original);
        std::fs::remove_dir_all(&p.home).ok();
    }

    #[test]
    fn a_lost_record_doesnt_lose_the_originals() {
        let p = home("lost");
        let dir = p.config.join("alacritty");
        std::fs::create_dir_all(&dir).unwrap();
        let original = "[font]\nsize = 12\n\n[colors.primary]\nbackground = \"#1a1b26\"\n";
        std::fs::write(dir.join("alacritty.toml"), original).unwrap();
        // hyprland too: remapped, so its new colors depend on the originals
        std::fs::create_dir_all(p.config.join("hypr")).unwrap();
        let hypr = "general {\n    col.active_border = rgba(7aa2f7ff)\n    col.inactive_border = rgba(24283bff)\n}\n";
        std::fs::write(p.config.join("hypr/hyprland.conf"), hypr).unwrap();
        let a = apps::find("alacritty").unwrap();
        let h = apps::find("hyprland").unwrap();

        // two windows open at once, both starting from no state
        let mut one = State::default();
        let mut two = State::default();
        apply(&p, &mut one, a, &scheme(crate::color::Rgb(240, 140, 40)), &O).unwrap();
        apply(&p, &mut one, h, &scheme(crate::color::Rgb(240, 140, 40)), &O).unwrap();
        one.save(&p).unwrap();
        // the second doesn't know the first riced anything: it would note the rice as the originals
        let s2 = scheme(crate::color::Rgb(40, 200, 120));
        apply(&p, &mut two, a, &s2, &O).unwrap();
        apply(&p, &mut two, h, &s2, &O).unwrap();
        let hypr_riced = std::fs::read_to_string(p.config.join("hypr/hyprland.conf")).unwrap();
        two.save(&p).unwrap();

        // ...but the originals came from the backup: the remap worked from the real colors, the
        // same as a clean rice with s2
        let clean = home("lost-clean");
        std::fs::create_dir_all(clean.config.join("hypr")).unwrap();
        std::fs::write(clean.config.join("hypr/hyprland.conf"), hypr).unwrap();
        apply(&clean, &mut State::default(), h, &s2, &O).unwrap();
        assert_eq!(hypr_riced, std::fs::read_to_string(clean.config.join("hypr/hyprland.conf")).unwrap());
        // and restoring gives the real originals
        let mut st = State::load(&p).unwrap();
        restore(&p, &mut st, a, false).unwrap();
        restore(&p, &mut st, h, false).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("alacritty.toml")).unwrap(), original);
        assert_eq!(std::fs::read_to_string(p.config.join("hypr/hyprland.conf")).unwrap(), hypr);
        assert!(std::fs::read_dir(p.data.join("written")).unwrap().next().is_none());

        // a file the user changed themselves after a restore is theirs: not taken from the backup
        let mine = original.replace("#1a1b26", "#282828");
        std::fs::write(dir.join("alacritty.toml"), &mine).unwrap();
        apply(&p, &mut st, a, &s2, &O).unwrap();
        restore(&p, &mut st, a, false).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("alacritty.toml")).unwrap(), mine);
        std::fs::remove_dir_all(&p.home).ok();
        std::fs::remove_dir_all(&clean.home).ok();
    }

    #[test]
    fn no_config_no_trace() {
        let p = home("none");
        let mut st = State::default();
        let app = apps::find("hyprland").unwrap();
        let r = apply(&p, &mut st, app, &scheme(crate::color::Rgb(240, 140, 40)), &O).unwrap();
        assert!(r.changed.is_empty() && r.backup.is_none());
        assert!(!st.riced("hyprland") && st.apps.is_empty());
    }
}
