//! Recoloring configs vpaper has no fixed keys for (window managers, bars, CSS, tmux...): every
//! color literal is swapped for the scheme color in the same *role*, written in the same format
//! with the same alpha.
//!
//! The role comes from the original color. Greys sit somewhere between background and text, and
//! go to the same place between the scheme's background and text. The config's own main accent
//! (the hue it uses most) becomes the wallpaper's primary color. Other colors keep their meaning
//! (red stays red, green green), unless the key's name says what they are for.

use std::sync::LazyLock;

use regex::{Captures, Regex};

use crate::color::{Lch, Rgb, hue_diff};
use crate::scheme::Scheme;

/// how 8-digit `0x` colors are ordered: hyprland's 0xAARRGGBB, or 0xRRGGBBAA (mango, river)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hex0x {
    Argb,
    Rgba,
}

static LITERAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?ix)
        \#(?P<h>[0-9a-f]{8}|[0-9a-f]{6}|[0-9a-f]{3})\b
        | \b0x(?P<x>[0-9a-f]{8}|[0-9a-f]{6})\b
        | \b(?P<fn>rgba?)\(\s*(?P<fh>[0-9a-f]{8}|[0-9a-f]{6})\s*\)
        | \b(?P<cfn>rgba?)\(\s*(?P<r>\d{1,3})\s*,\s*(?P<g>\d{1,3})\s*,\s*(?P<b>\d{1,3})\s*(?P<a>,\s*[\d.]+%?\s*)?\)",
    )
    .unwrap()
});

/// the colors in a piece of text: (color, alpha 0..255)
pub fn literals(text: &str, x: Hex0x) -> Vec<(Rgb, u8)> {
    LITERAL.captures_iter(text).filter_map(|c| parse(&c, x)).collect()
}

/// where the first color in `text` starts
pub fn first_literal(text: &str, x: Hex0x) -> Option<usize> {
    LITERAL.captures_iter(text).find(|c| parse(c, x).is_some()).map(|c| c.get(0).unwrap().start())
}

fn parse(c: &Captures, x: Hex0x) -> Option<(Rgb, u8)> {
    let hex = |s: &str| -> Option<(Rgb, u8)> {
        let rgb = Rgb::parse(if s.len() == 3 { s } else { &s[..6] })?;
        let a = if s.len() == 8 { u8::from_str_radix(&s[6..8], 16).ok()? } else { 255 };
        Some((rgb, a))
    };
    if let Some(h) = c.name("h") {
        return hex(h.as_str());
    }
    if let Some(h) = c.name("x") {
        let s = h.as_str();
        if s.len() == 8 && x == Hex0x::Argb {
            let a = u8::from_str_radix(&s[..2], 16).ok()?;
            return Some((Rgb::parse(&s[2..])?, a));
        }
        return hex(s);
    }
    if let Some(h) = c.name("fh") {
        return hex(h.as_str());
    }
    if c.name("cfn").is_some() {
        let n = |k: &str| c.name(k)?.as_str().parse::<u16>().ok().filter(|v| *v <= 255).map(|v| v as u8);
        return Some((Rgb(n("r")?, n("g")?, n("b")?), 255));
    }
    None
}

/// The same literal, with a new color.
fn write(c: &Captures, x: Hex0x, new: Rgb) -> String {
    let whole = c.get(0).unwrap().as_str();
    let upper = whole.chars().filter(|c| c.is_ascii_hexdigit() && c.is_ascii_alphabetic()).all(|c| c.is_ascii_uppercase())
        && whole.chars().any(|c| c.is_ascii_uppercase());
    let case = |s: String| if upper { s.to_uppercase() } else { s };
    if let Some(h) = c.name("h") {
        let s = h.as_str();
        return match s.len() {
            8 => format!("#{}{}", case(new.bare()), &s[6..]),
            _ => format!("#{}", case(new.bare())),
        };
    }
    if let Some(h) = c.name("x") {
        let s = h.as_str();
        return match (s.len(), x) {
            (8, Hex0x::Argb) => format!("0x{}{}", &s[..2], case(new.bare())),
            (8, Hex0x::Rgba) => format!("0x{}{}", case(new.bare()), &s[6..]),
            _ => format!("0x{}", case(new.bare())),
        };
    }
    if let (Some(f), Some(h)) = (c.name("fn"), c.name("fh")) {
        let s = h.as_str();
        let alpha = if s.len() == 8 { &s[6..] } else { "" };
        return format!("{}({}{alpha})", f.as_str(), case(new.bare()));
    }
    if let Some(f) = c.name("cfn") {
        let a = c.name("a").map(|a| a.as_str().trim_start_matches(',').trim().to_string());
        return match a {
            Some(a) => format!("{}({}, {}, {}, {a})", f.as_str(), new.0, new.1, new.2),
            None => format!("{}({}, {}, {})", f.as_str(), new.0, new.1, new.2),
        };
    }
    whole.to_string()
}

/// What a config's colors were: its main accent, to send to the primary.
#[derive(Clone, Copy, Debug)]
pub struct Profile {
    pub accent: Option<Lch>,
    /// lightness of its background and its text (its most common dark and light greys)
    pub bg_l: f32,
    pub fg_l: f32,
    /// chroma under which a color counts as a (tinted) grey: relative to the config's most
    /// colorful color, so Tokyo Night's blue-grey comments are greys and Nord's soft blues aren't
    pub grey_c: f32,
}

impl Default for Profile {
    fn default() -> Self {
        Profile { accent: None, bg_l: 0.21, fg_l: 0.84, grey_c: 0.06 }
    }
}

impl Profile {
    fn is_grey(&self, l: Lch) -> bool {
        l.c < self.grey_c || (l.c < self.grey_c + 0.02 && (l.l < 0.3 || l.l > 0.85))
    }
}

impl Profile {
    /// from all the original values of a file
    pub fn of<'a>(values: impl IntoIterator<Item = &'a str>, x: Hex0x) -> Profile {
        // count colorful literals by hue slice (30°); the fullest slice holds the accent
        let all: Vec<(Rgb, u8)> = values.into_iter().flat_map(|v| literals(v, x)).collect();
        let cmax = all.iter().filter(|(_, a)| *a > 0).map(|(c, _)| c.lch().c).fold(0.0, f32::max);
        let mut prof = Profile { grey_c: (cmax * 0.45).clamp(0.045, 0.075), ..Profile::default() };
        let mut slices: Vec<Vec<(Rgb, usize)>> = vec![vec![]; 12];
        let mut greys: Vec<(Rgb, usize)> = vec![];
        {
            for &(c, a) in &all {
                let l = c.lch();
                if a == 0 || (l.c < 0.01 && (l.l < 0.02 || l.l > 0.995)) {
                    continue;
                }
                if prof.is_grey(l) {
                    match greys.iter_mut().find(|g| g.0 == c) {
                        Some(g) => g.1 += 1,
                        None => greys.push((c, 1)),
                    }
                    continue;
                }
                if is_red(l, &prof) {
                    continue;
                }
                let s = &mut slices[(l.h / 30.0) as usize % 12];
                match s.iter_mut().find(|e| e.0 == c) {
                    Some(e) => e.1 += 1,
                    None => s.push((c, 1)),
                }
            }
        }
        // the fullest slice, and its most common color
        let best = slices.iter().max_by_key(|s| s.iter().map(|e| e.1).sum::<usize>()).and_then(|s| s.iter().max_by_key(|e| e.1)).map(|e| e.0.lch());
        // most common, and the darker (lighter) one on a tie
        let side = |dark: bool| {
            greys
                .iter()
                .filter(|g| (g.0.lch().l < 0.5) == dark)
                .max_by(|a, b| a.1.cmp(&b.1).then_with(|| if dark { b.0.lch().l.total_cmp(&a.0.lch().l) } else { a.0.lch().l.total_cmp(&b.0.lch().l) }))
                .map(|g| g.0.lch().l)
        };
        // with a single dark (light) grey, there's no telling whether it's the background (text)
        let distinct = |dark: bool| greys.iter().filter(|g| (g.0.lch().l < 0.5) == dark).count();
        if distinct(true) >= 2 {
            prof.bg_l = side(true).unwrap_or(prof.bg_l);
        }
        if distinct(false) >= 2 {
            prof.fg_l = side(false).unwrap_or(prof.fg_l);
        }
        prof.accent = best;
        prof
    }
}

/// reds mean "urgent" nearly everywhere: never the accent
fn is_red(l: Lch, prof: &Profile) -> bool {
    !prof.is_grey(l) && hue_diff(l.h, 20.0).abs() < 22.0
}

/// The new color for an original one.
pub fn role(key: &str, orig: Rgb, prof: &Profile, s: &Scheme) -> Rgb {
    let x = orig.lch();
    // pure black and white are usually meant (shadows, "no color"): left alone
    if x.c < 0.01 && (x.l < 0.02 || x.l > 0.995) {
        return orig;
    }
    let k = key.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| k.contains(w));
    if prof.is_grey(x) || (x.c < 0.1 && has(&["grey", "gray", "disabled", "inactive", "muted", "comment", "dim"])) {
        return grey(x.l, prof, s);
    }
    if has(&["urgent", "alert", "error", "critical", "danger"]) {
        return s.red();
    }
    if has(&["warn"]) {
        return s.yellow();
    }
    if has(&["success"]) {
        return s.green();
    }
    if has(&["secondary"]) {
        return s.secondary;
    }
    if has(&["tertiary"]) {
        return s.tertiary;
    }
    if let Some(a) = prof.accent
        && hue_diff(a.h, x.h).abs() <= 30.0
    {
        // the accent family: the primary, as much lighter or darker as this one was
        let p = s.primary.lch();
        if (x.l - a.l).abs() < 0.015 && (x.c - a.c).abs() < 0.015 {
            return s.primary;
        }
        let c = if a.c > 0.0 { p.c * (x.c / a.c).clamp(0.4, 1.3) } else { p.c };
        return Lch::new((p.l + (x.l - a.l)).clamp(0.1, 0.97), c, p.h).rgb();
    }
    if has(&["primary", "accent", "focus", "select", "highlight"]) && !has(&["inactive", "unfocus"]) {
        return s.primary;
    }
    // its hue's terminal color: red, green, yellow, blue, magenta, cyan
    let hues: Vec<(usize, f32)> = (1..7).map(|i| (i, s.ansi[i].lch().h)).collect();
    let canon = [25.0, 145.0, 95.0, 260.0, 330.0, 200.0];
    let i = (0..6).min_by(|&a, &b| hue_diff(canon[a], x.h).abs().total_cmp(&hue_diff(canon[b], x.h).abs())).unwrap();
    let target = s.ansi[hues[i].0].lch();
    if (x.l - 0.72).abs() < 0.04 {
        return s.ansi[hues[i].0];
    }
    // lighter or darker than a usual accent: keep that
    Lch::new((target.l + (x.l - 0.72) * 0.8).clamp(0.1, 0.97), target.c, target.h).rgb()
}

/// A grey's place between the config's background and text, at the same place between the
/// scheme's.
fn grey(l: f32, prof: &Profile, s: &Scheme) -> Rgb {
    let span = (prof.fg_l - prof.bg_l).abs().max(0.2) * (prof.fg_l - prof.bg_l).signum();
    let t = (l - prof.bg_l) / if span == 0.0 { 0.63 } else { span };
    if t.abs() < 0.02 {
        return s.background;
    }
    if (t - 1.0).abs() < 0.02 {
        return s.foreground;
    }
    let (b, f) = (s.background.lch(), s.foreground.lch());
    let tc = t.clamp(0.0, 1.0);
    // lighter than the text or darker than the background goes on that way, a little
    let target = b.l + t * (f.l - b.l);
    Lch::new(target.clamp(0.02, 0.99), b.c + (f.c - b.c) * tc, b.h).rgb()
}

/// Every color literal in `text`, recolored. `key` names what the line is for.
pub fn recolor(text: &str, key: &str, prof: &Profile, s: &Scheme, x: Hex0x) -> String {
    LITERAL
        .replace_all(text, |c: &Captures| match parse(c, x) {
            // fully transparent: nothing to see, leave it
            Some((_, 0)) | None => c[0].to_string(),
            Some((rgb, _)) => match role(key, rgb, prof, s) {
                same if same == rgb => c[0].to_string(),
                new => write(c, x, new),
            },
        })
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::{Backend, Picture, extract};
    use crate::scheme::{Options, build};

    fn scheme() -> Scheme {
        // an orange wallpaper
        let mut pixels = vec![Rgb(40, 25, 20); 6000];
        pixels.extend(vec![Rgb(240, 140, 40); 4000]);
        build(&extract(&Picture { w: 100, h: 100, pixels }, Backend::KMeans), &Options::default())
    }

    #[test]
    fn formats_survive() {
        let s = scheme();
        let text = "rgba(1a1b26ee) 0xff1a1b26 #1A1B26 #1a1b2680 rgb(26, 27, 38) rgba(26,27,38,0.5) #00000000 #fff";
        let p = Profile { bg_l: Rgb(26, 27, 38).lch().l, ..Profile::of([text], Hex0x::Argb) };
        let out = recolor("rgba(1a1b26ee) 0xff1a1b26 #1A1B26 #1a1b2680 rgb(26, 27, 38) rgba(26,27,38,0.5) #00000000 #fff", "x", &p, &s, Hex0x::Argb);
        let parts: Vec<&str> = out.split(' ').collect();
        let bg = s.background.bare();
        assert_eq!(parts[0], format!("rgba({bg}ee)"));
        assert_eq!(parts[1], format!("0xff{bg}"));
        assert_eq!(parts[2], format!("#{}", bg.to_uppercase()));
        assert_eq!(parts[3], format!("#{bg}80"));
        assert!(out.contains(&format!("rgb({}, {}, {})", s.background.0, s.background.1, s.background.2)));
        assert!(out.contains(", 0.5)"));
        assert!(out.contains("#00000000"), "transparent untouched: {out}");
        assert!(out.ends_with("#fff"), "pure white untouched: {out}");
        // mango's 0xRRGGBBAA
        let out = recolor("0x1a1b26ff 0x24283bff", "bordercolor", &Profile::of(["0x1a1b26ff 0x24283bff"], Hex0x::Rgba), &s, Hex0x::Rgba);
        let out = out.split(' ').next().unwrap().to_string();
        assert_eq!(out, format!("0x{bg}ff"));
        // not colors
        let tmux = "#[fg=#7aa2f7]#I #{b:pane_current_path} #HOME";
        let out = recolor(tmux, "x", &p, &s, Hex0x::Rgba);
        assert!(out.contains("#I #{b:pane_current_path} #HOME"), "{out}");
    }

    #[test]
    fn roles() {
        let s = scheme();
        // tokyo night: blue is its accent
        let tokyo = ["#1a1b26", "#7aa2f7", "#7aa2f7", "#f7768e", "#9ece6a", "#c0caf5", "#24283b", "#7dcfff"];
        let prof = Profile::of(tokyo, Hex0x::Rgba);
        let r = |c: &str, key: &str| role(key, Rgb::parse(c).unwrap(), &prof, &s);
        assert_eq!(r("#1a1b26", "bg"), s.background);
        assert_eq!(r("#7aa2f7", "border"), s.primary);
        assert_eq!(r("#f7768e", "x"), s.red());
        let fg = r("#c0caf5", "fg");
        assert!(fg.contrast(s.background) > 7.0);
        // green stays green-ish, and isn't the primary
        let g = r("#9ece6a", "x").lch();
        assert!(hue_diff(g.h, s.green().lch().h).abs() < 5.0);
        // its name can say what it's for
        assert_eq!(r("#9ece6a", "client.urgent"), s.red());
        // greys keep their order
        // tokyo's blue-greys are greys
        for c in ["#565f89", "#a9b1d6", "#414868"] {
            assert!(r(c, "x").lch().c < 0.05, "{c} → {:?}", r(c, "x"));
        }
        // nord's soft blues aren't
        let nord = Profile::of(["#2e3440", "#3b4252", "#88c0d0", "#81a1c1", "#5e81ac", "#eceff4", "#d8dee9"], Hex0x::Rgba);
        assert!(role("x", Rgb::parse("#88c0d0").unwrap(), &nord, &s).lch().c > 0.05);
        // one dark grey alone isn't taken for the background
        let lone = Profile::of(["rgba(7aa2f7ff)", "rgba(24283bff)"], Hex0x::Argb);
        assert_ne!(role("inactive_border", Rgb::parse("#24283b").unwrap(), &lone, &s), s.background);
        let ls: Vec<f32> = ["#16161e", "#1a1b26", "#24283b", "#414868", "#565f89", "#a9b1d6", "#c0caf5"].iter().map(|c| r(c, "x").lch().l).collect();
        assert!(ls.windows(2).all(|w| w[0] <= w[1] + 1e-4), "{ls:?}");
    }
}
