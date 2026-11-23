//! A full color scheme from the wallpaper's colors: background and text tinted by the primary
//! color, the 16 terminal colors, and the accents, all at lightnesses that read well.

use crate::color::{Lch, Rgb, hue_diff, hue_mix};
use crate::extract::Extracted;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Dark,
    Light,
}

/// How the 16 terminal colors are made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ansi {
    /// red is reddish, green greenish...: each takes the nearest wallpaper hue, so programs that
    /// mean something by a color still do (errors stay red, diffs green)
    Semantic,
    /// pywal's way: the wallpaper's own colors, in order, whatever their hue
    Image,
}

#[derive(Clone, Debug)]
pub struct Options {
    pub mode: Mode,
    pub ansi: Ansi,
    /// chroma multiplier: 0 grey, 1 as found, 2 twice as colorful
    pub saturation: f32,
    /// how far apart background and text are: 0.5 soft .. 1.5 hard
    pub contrast: f32,
}

impl Default for Options {
    fn default() -> Self {
        Options { mode: Mode::Dark, ansi: Ansi::Semantic, saturation: 1.0, contrast: 1.0 }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Scheme {
    pub mode: Mode,
    pub background: Rgb,
    /// a little lighter (darker in light mode) than the background: bars, panels, inactive borders
    pub surface: Rgb,
    /// lighter still: selections, hovered things
    pub overlay: Rgb,
    pub foreground: Rgb,
    /// dim text: comments, disabled things
    pub muted: Rgb,
    pub primary: Rgb,
    pub secondary: Rgb,
    pub tertiary: Rgb,
    pub cursor: Rgb,
    pub selection_bg: Rgb,
    pub selection_fg: Rgb,
    /// color0 .. color15
    pub ansi: [Rgb; 16],
}

/// OKLCH hues of the terminal colors: red, green, yellow, blue, magenta, cyan
const ANSI_HUES: [f32; 6] = [25.0, 145.0, 95.0, 260.0, 330.0, 200.0];

pub fn build(ex: &Extracted, o: &Options) -> Scheme {
    let dark = o.mode == Mode::Dark;
    let sat = o.saturation.max(0.0);
    let p = ex.primary.lch();
    let tint_h = p.h;
    // backgrounds carry a breath of the primary hue
    let tint_c = (p.c * 0.18).min(0.03) * sat.min(1.5);
    let k = o.contrast.clamp(0.3, 2.0);
    let (bg_l, fg_l) = if dark { (0.19 - 0.04 * (k - 1.0), 0.92 + 0.03 * (k - 1.0)) } else { (0.97, 0.27 - 0.07 * (k - 1.0)) };
    let step = if dark { 0.06 } else { -0.05 };
    let at = |l: f32, c: f32| Lch::new(l.clamp(0.0, 1.0), c, tint_h).rgb();
    let background = at(bg_l, tint_c);
    let surface = at(bg_l + step, tint_c * 1.2);
    let overlay = at(bg_l + step * 2.2, tint_c * 1.4);
    let foreground = at(fg_l, tint_c * 0.6);
    let muted = at(if dark { 0.6 } else { 0.55 }, tint_c);

    // accents, at a lightness that reads on the background
    let accent = |c: Rgb| {
        let x = c.lch();
        let l = if dark { x.l.clamp(0.7, 0.84) } else { x.l.clamp(0.42, 0.56) };
        let mut out = Lch::new(l, (x.c * sat).min(0.3), x.h).rgb();
        // still too close to the background (very light pictures in light mode): push it
        let mut l = l;
        while out.contrast(background) < 3.0 && (0.05..0.95).contains(&l) {
            l += if dark { 0.02 } else { -0.02 };
            out = Lch::new(l, (x.c * sat).min(0.3), x.h).rgb();
        }
        out
    };
    let primary = accent(ex.primary);
    let secondary = accent(ex.secondary);
    let tertiary = accent(ex.tertiary);

    // the six colors, then their bright versions
    let colorful: Vec<Lch> = ex.swatches.iter().map(|s| s.rgb.lch()).filter(|c| c.c >= 0.04).collect();
    let avg_c = if colorful.is_empty() { 0.1 } else { colorful.iter().map(|c| c.c).sum::<f32>() / colorful.len() as f32 };
    let chroma = (avg_c.clamp(0.09, 0.16) * sat).min(0.25);
    let six: Vec<Lch> = match o.ansi {
        Ansi::Semantic => ANSI_HUES
            .iter()
            .map(|&target| {
                // the wallpaper hue nearest this one, if it's close enough, pulls it over
                let near = colorful.iter().min_by(|a, b| hue_diff(a.h, target).abs().total_cmp(&hue_diff(b.h, target).abs()));
                match near {
                    Some(n) if hue_diff(n.h, target).abs() <= 40.0 => Lch::new(0.0, (n.c * sat).clamp(0.08, 0.2), hue_mix(target, n.h, 0.6)),
                    // nothing near: the standard hue, leaning a little towards the primary
                    _ => Lch::new(0.0, chroma, hue_mix(target, tint_h, 0.15)),
                }
            })
            .collect(),
        Ansi::Image => {
            // the picture's colors by how common they are, colorful ones first, padded by turning
            // the primary round the hue circle
            let mut v: Vec<Lch> = ex.swatches.iter().map(|s| s.rgb.lch()).filter(|c| c.c >= 0.03).map(|c| Lch::new(0.0, (c.c * sat).min(0.25), c.h)).collect();
            let mut h = tint_h;
            while v.len() < 6 {
                h += 60.0;
                v.push(Lch::new(0.0, chroma, h));
            }
            v.truncate(6);
            v
        }
    };
    let (normal_l, bright_l): (f32, f32) = if dark { (0.72, 0.82) } else { (0.5, 0.42) };
    let mut ansi = [Rgb::default(); 16];
    ansi[0] = if dark { at(bg_l + step * 1.6, tint_c * 1.2) } else { at(0.3, tint_c) };
    ansi[7] = if dark { at(0.82, tint_c * 0.6) } else { at(0.78, tint_c) };
    ansi[8] = if dark { at(0.5, tint_c) } else { at(0.6, tint_c) };
    ansi[15] = if dark { at(0.96, tint_c * 0.4) } else { at(0.9, tint_c * 0.6) };
    for (i, c) in six.iter().enumerate() {
        let mut n = Lch::new(normal_l, c.c, c.h).rgb();
        let mut l = normal_l;
        while n.contrast(background) < 4.0 && (0.05..0.95).contains(&l) {
            l += if dark { 0.02 } else { -0.02 };
            n = Lch::new(l, c.c, c.h).rgb();
        }
        ansi[1 + i] = n;
        // brights: a step further from the background than the normal one ended up
        let bl = if dark { bright_l.max(l + 0.08) } else { bright_l.min(l - 0.06) };
        ansi[9 + i] = Lch::new(bl, (c.c * 1.1).min(0.25), c.h).rgb();
    }
    let cursor = primary;
    let selection_bg = Lch::new(if dark { 0.36 } else { 0.86 }, (primary.lch().c * 0.45).min(0.1), primary.lch().h).rgb();
    Scheme {
        mode: o.mode,
        background,
        surface,
        overlay,
        foreground,
        muted,
        primary,
        secondary,
        tertiary,
        cursor,
        selection_bg,
        selection_fg: foreground,
        ansi,
    }
}

impl Scheme {
    /// every named color, for exporting and for apps that name their own (`bg-alt`, `accent`...)
    pub fn named(&self) -> Vec<(String, Rgb)> {
        let mut v: Vec<(String, Rgb)> = vec![
            ("background".into(), self.background),
            ("surface".into(), self.surface),
            ("overlay".into(), self.overlay),
            ("foreground".into(), self.foreground),
            ("muted".into(), self.muted),
            ("primary".into(), self.primary),
            ("secondary".into(), self.secondary),
            ("tertiary".into(), self.tertiary),
            ("cursor".into(), self.cursor),
            ("selection_background".into(), self.selection_bg),
            ("selection_foreground".into(), self.selection_fg),
        ];
        for (i, c) in self.ansi.iter().enumerate() {
            v.push((format!("color{i}"), *c));
        }
        v
    }

    pub fn red(&self) -> Rgb {
        self.ansi[1]
    }
    pub fn green(&self) -> Rgb {
        self.ansi[2]
    }
    pub fn yellow(&self) -> Rgb {
        self.ansi[3]
    }

    pub fn to_json(&self, wallpaper: &str, backend: &str) -> String {
        let mut m = serde_json::Map::new();
        m.insert("wallpaper".into(), wallpaper.into());
        m.insert("backend".into(), backend.into());
        m.insert("mode".into(), if self.mode == Mode::Dark { "dark" } else { "light" }.into());
        let mut colors = serde_json::Map::new();
        for (k, c) in self.named() {
            colors.insert(k, c.hex().into());
        }
        m.insert("colors".into(), colors.into());
        serde_json::to_string_pretty(&serde_json::Value::Object(m)).unwrap() + "\n"
    }

    /// `source ~/.cache/vpaper/colors.sh`
    pub fn to_sh(&self, wallpaper: &str) -> String {
        let mut s = format!("# vpaper colors\nwallpaper='{}'\n", wallpaper.replace('\'', "'\\''"));
        for (k, c) in self.named() {
            s += &format!("{k}='{}'\n", c.hex());
        }
        s
    }

    /// `@import "~/.cache/vpaper/colors.css"`: CSS variables, and GTK's @define-color
    pub fn to_css(&self) -> String {
        let mut s = String::from("/* vpaper colors */\n:root {\n");
        for (k, c) in self.named() {
            s += &format!("  --{}: {};\n", k.replace('_', "-"), c.hex());
        }
        s += "}\n";
        for (k, c) in self.named() {
            s += &format!("@define-color {} {};\n", k.replace('_', "-"), c.hex());
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::{Backend, Picture, extract};

    fn sample() -> Extracted {
        let mut pixels = vec![Rgb(20, 30, 70); 7000];
        pixels.extend(vec![Rgb(240, 140, 40); 2500]);
        pixels.extend(vec![Rgb(255, 80, 200); 500]);
        extract(&Picture { w: 100, h: 100, pixels }, Backend::KMeans)
    }

    #[test]
    fn readable_in_both_modes() {
        let ex = sample();
        for mode in [Mode::Dark, Mode::Light] {
            for ansi in [Ansi::Semantic, Ansi::Image] {
                let s = build(&ex, &Options { mode, ansi, ..Default::default() });
                assert!(s.foreground.contrast(s.background) >= 7.0, "{mode:?} fg");
                for i in 1..7 {
                    assert!(s.ansi[i].contrast(s.background) >= 3.9, "{mode:?} {ansi:?} color{i} {:?} on {:?}", s.ansi[i], s.background);
                }
                assert!(s.primary.contrast(s.background) >= 3.0, "{mode:?} primary");
                let bg_l = s.background.lch().l;
                assert!(if mode == Mode::Dark { bg_l < 0.3 } else { bg_l > 0.9 });
            }
        }
    }

    #[test]
    fn semantic_colors_mean_their_names() {
        let s = build(&sample(), &Options::default());
        let hue = |i: usize| s.ansi[i].lch().h;
        // red near red, green near green, blue near blue (within the 40° pull)
        assert!(hue_diff(hue(1), 25.0).abs() < 45.0, "red {}", hue(1));
        assert!(hue_diff(hue(2), 145.0).abs() < 45.0, "green {}", hue(2));
        assert!(hue_diff(hue(4), 260.0).abs() < 45.0, "blue {}", hue(4));
        let grey = build(&sample(), &Options { saturation: 0.0, ..Default::default() });
        assert!(grey.primary.lch().c < 0.01);
    }
}
