//! Finding the wallpaper that's on screen now. Every desktop and wallpaper tool keeps it somewhere
//! else; this asks them in turn, most specific first.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::paths::Paths;

fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).stderr(std::process::Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn is_image(p: &Path) -> bool {
    p.is_file()
        && p.extension().and_then(|e| e.to_str()).map(|e| ["jpg", "jpeg", "png", "webp", "bmp", "gif", "jxl", "avif"].contains(&e.to_ascii_lowercase().as_str())).unwrap_or(true)
}

/// file:///a%20b.jpg → /a b.jpg; ~ → home
fn to_path(s: &str, p: &Paths) -> PathBuf {
    let s = s.trim().trim_matches(|c| c == '\'' || c == '"');
    let s = s.strip_prefix("file://").unwrap_or(s);
    let b = s.as_bytes();
    let mut bytes = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            bytes.push(v);
            i += 3;
            continue;
        }
        bytes.push(b[i]);
        i += 1;
    }
    let out = String::from_utf8_lossy(&bytes).into_owned();
    match out.strip_prefix("~/") {
        Some(rest) => p.home.join(rest),
        None => PathBuf::from(out),
    }
}

/// Where the wallpaper is, and who said so.
pub fn detect(p: &Paths) -> Option<(PathBuf, &'static str)> {
    type Finder = fn(&Paths) -> Option<PathBuf>;
    let finders: [(&str, Finder); 12] = [
        ("swww", swww),
        ("hyprpaper", hyprpaper),
        ("swaybg", swaybg),
        ("waypaper", waypaper),
        ("KDE Plasma", plasma),
        ("XFCE", xfce),
        ("GNOME", gnome),
        ("Cinnamon / MATE", cinnamon_mate),
        ("feh", feh),
        ("nitrogen", nitrogen),
        ("sway / i3 / hyprland config", wm_config),
        ("~/.config/background", |p| Some(p.config.join("background"))),
    ];
    for (who, f) in finders {
        if let Some(path) = f(p)
            && is_image(&path)
        {
            return Some((path, who));
        }
    }
    None
}

fn swww(p: &Paths) -> Option<PathBuf> {
    // "eDP-1: 1920x1080, scale: 1, currently displaying: image: /path/to.png"
    let out = run("swww", &["query"]).or_else(|| run("awww", &["query"]))?;
    out.lines().find_map(|l| l.split_once("image: ").map(|(_, img)| to_path(img, p)))
}

fn hyprpaper(p: &Paths) -> Option<PathBuf> {
    // "eDP-1 = /path/to.png"
    let out = run("hyprctl", &["hyprpaper", "listactive"])?;
    out.lines().find_map(|l| l.split_once(" = ").map(|(_, img)| to_path(img, p)))
}

/// the -i argument of a running swaybg
fn swaybg(p: &Paths) -> Option<PathBuf> {
    for e in std::fs::read_dir("/proc").ok()?.flatten() {
        let Ok(cmd) = std::fs::read(e.path().join("cmdline")) else { continue };
        let args: Vec<String> = cmd.split(|&b| b == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
        if args.first().is_some_and(|a| a.ends_with("swaybg"))
            && let Some(i) = args.iter().position(|a| a == "-i" || a == "--image")
        {
            return args.get(i + 1).map(|a| to_path(a, p));
        }
    }
    None
}

fn waypaper(p: &Paths) -> Option<PathBuf> {
    let ini = std::fs::read_to_string(p.config.join("waypaper/config.ini")).ok()?;
    ini.lines().find_map(|l| l.trim().strip_prefix("wallpaper").and_then(|r| r.trim_start().strip_prefix('=')).map(|v| to_path(v, p)))
}

fn plasma(p: &Paths) -> Option<PathBuf> {
    let rc = std::fs::read_to_string(p.config.join("plasma-org.kde.plasma.desktop-appletsrc")).ok()?;
    // the last Image= in a [Wallpaper][org.kde.image] group
    let mut in_wall = false;
    let mut found = None;
    for l in rc.lines() {
        if l.starts_with('[') {
            in_wall = l.contains("[Wallpaper]");
        } else if in_wall && let Some(v) = l.strip_prefix("Image=") {
            found = Some(to_path(v, p));
        }
    }
    found
}

fn xfce(p: &Paths) -> Option<PathBuf> {
    let props = run("xfconf-query", &["-c", "xfce4-desktop", "-l"])?;
    let prop = props.lines().find(|l| l.ends_with("/last-image"))?;
    run("xfconf-query", &["-c", "xfce4-desktop", "-p", prop]).map(|v| to_path(&v, p))
}

fn gsetting(schema: &str, key: &str) -> Option<String> {
    run("gsettings", &["get", schema, key]).map(|s| s.trim().to_string()).filter(|s| s != "''" && !s.is_empty())
}

fn gnome(p: &Paths) -> Option<PathBuf> {
    let dark = gsetting("org.gnome.desktop.interface", "color-scheme").is_some_and(|s| s.contains("dark"));
    let key = if dark { "picture-uri-dark" } else { "picture-uri" };
    let uri = gsetting("org.gnome.desktop.background", key).or_else(|| gsetting("org.gnome.desktop.background", "picture-uri"))?;
    let path = to_path(&uri, p);
    // GNOME's own wallpapers can be XML slideshows: take their first picture
    if path.extension().is_some_and(|e| e == "xml") {
        let xml = std::fs::read_to_string(&path).ok()?;
        let start = xml.find("<file>")? + 6;
        let end = xml[start..].find("</file>")? + start;
        return Some(to_path(&xml[start..end], p));
    }
    Some(path)
}

fn cinnamon_mate(p: &Paths) -> Option<PathBuf> {
    gsetting("org.cinnamon.desktop.background", "picture-uri")
        .or_else(|| gsetting("org.mate.background", "picture-filename"))
        .map(|u| to_path(&u, p))
}

fn feh(p: &Paths) -> Option<PathBuf> {
    // feh --no-fehbg --bg-fill '/path/to.png'
    let s = std::fs::read_to_string(p.home.join(".fehbg")).ok()?;
    let line = s.lines().find(|l| l.contains("feh"))?;
    let start = line.find('\'')?;
    let end = line[start + 1..].find('\'')? + start + 1;
    Some(to_path(&line[start + 1..end], p))
}

fn nitrogen(p: &Paths) -> Option<PathBuf> {
    let s = std::fs::read_to_string(p.config.join("nitrogen/bg-saved.cfg")).ok()?;
    s.lines().find_map(|l| l.strip_prefix("file=").map(|v| to_path(v, p)))
}

/// output * bg /path fill (sway), exec feh --bg-fill /path (i3), wallpaper = ,/path (hyprpaper.conf)
fn wm_config(p: &Paths) -> Option<PathBuf> {
    let files = [p.config.join("sway/config"), p.config.join("i3/config"), p.config.join("hypr/hyprpaper.conf")];
    for f in files {
        let Ok(s) = std::fs::read_to_string(&f) else { continue };
        for l in s.lines().map(str::trim).filter(|l| !l.starts_with('#')) {
            let words: Vec<&str> = l.split_whitespace().collect();
            let candidate = if let Some(i) = words.iter().position(|w| *w == "bg" || *w == "--bg-fill" || *w == "--bg-scale" || *w == "--bg-center") {
                words.get(i + 1).map(|w| w.to_string())
            } else if l.starts_with("wallpaper") || l.starts_with("preload") {
                l.split_once('=').map(|(_, v)| v.rsplit(',').next().unwrap_or(v).trim().to_string())
            } else {
                None
            };
            if let Some(c) = candidate {
                let path = to_path(&c, p);
                if is_image(&path) {
                    return Some(path);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris() {
        let p = Paths::for_home(PathBuf::from("/home/x"));
        assert_eq!(to_path("'file:///home/x/My%20Pics/a.jpg'", &p), PathBuf::from("/home/x/My Pics/a.jpg"));
        assert_eq!(to_path("~/w.png", &p), PathBuf::from("/home/x/w.png"));
        assert_eq!(to_path("/plain/path.png", &p), PathBuf::from("/plain/path.png"));
        assert_eq!(to_path("file:///home/x/%E3%81%82.png", &p), PathBuf::from("/home/x/あ.png"));
    }

    #[test]
    fn from_config_files() {
        let tmp = std::env::temp_dir().join(format!("vpaper-wall-{}", std::process::id()));
        let p = Paths::for_home(tmp.clone());
        std::fs::create_dir_all(p.config.join("sway")).unwrap();
        let img = tmp.join("wall.png");
        std::fs::write(&img, b"not really").unwrap();
        std::fs::write(p.config.join("sway/config"), format!("# output * bg /nope fill\noutput * bg {} fill\n", img.display())).unwrap();
        assert_eq!(wm_config(&p), Some(img.clone()));
        std::fs::write(tmp.join(".fehbg"), format!("#!/bin/sh\nfeh --no-fehbg --bg-fill '{}'\n", img.display())).unwrap();
        assert_eq!(feh(&p), Some(img));
        std::fs::remove_dir_all(tmp).ok();
    }
}
