//! Getting colors out of a picture. Every backend turns the (shrunk) wallpaper into swatches:
//! colors with how much of the picture they cover, then picks a primary, a secondary and a
//! tertiary from them. Each one has its own idea of what matters.

use std::path::Path;

use crate::color::{Lab, Lch, Rgb, hue_diff};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Swatch {
    pub rgb: Rgb,
    /// share of the picture, 0..1
    pub weight: f32,
}

#[derive(Clone, Debug)]
pub struct Extracted {
    /// most to least common
    pub swatches: Vec<Swatch>,
    pub primary: Rgb,
    pub secondary: Rgb,
    pub tertiary: Rgb,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    /// k-means clustering in OKLab: the picture's main color groups
    KMeans,
    /// median cut: splits the colors into boxes of equal population, like most GIF encoders
    MedianCut,
    /// a hue histogram: the hues the picture uses most, however they're lit
    Dominant,
    /// Android's Palette: the most vivid and the most muted colors at three lightnesses
    Vibrant,
    /// Material You: one source color, scored for being common and colorful, and tonal
    /// palettes made from it
    Material,
}

impl Backend {
    pub const ALL: [Backend; 5] = [Backend::KMeans, Backend::MedianCut, Backend::Dominant, Backend::Vibrant, Backend::Material];

    pub fn name(self) -> &'static str {
        match self {
            Backend::KMeans => "kmeans",
            Backend::MedianCut => "mediancut",
            Backend::Dominant => "dominant",
            Backend::Vibrant => "vibrant",
            Backend::Material => "material",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Backend::KMeans => "k-means clusters in OKLab: the picture's main color groups",
            Backend::MedianCut => "median cut: boxes of equal population, the classic quantizer",
            Backend::Dominant => "hue histogram: the hues used most, however they're lit",
            Backend::Vibrant => "Android Palette: the most vivid and most muted colors",
            Backend::Material => "Material You: one source color, scored, with tonal palettes",
        }
    }

    pub fn parse(s: &str) -> Option<Backend> {
        let s = s.to_ascii_lowercase();
        Backend::ALL.into_iter().find(|b| b.name() == s || (s == "wal" && *b == Backend::KMeans) || (s == "android" && *b == Backend::Vibrant))
    }

    pub fn step(self, back: bool) -> Backend {
        let i = Backend::ALL.iter().position(|&b| b == self).unwrap();
        let n = Backend::ALL.len();
        Backend::ALL[if back { (i + n - 1) % n } else { (i + 1) % n }]
    }
}

/// The picture, shrunk to about 160×160 (plenty for colors, and fast), as pixels.
pub struct Picture {
    pub w: u32,
    pub h: u32,
    pub pixels: Vec<Rgb>,
}

impl Picture {
    pub fn load(path: &Path) -> anyhow::Result<Picture> {
        let img = image::ImageReader::open(path)?.with_guessed_format()?.decode()?;
        let thumb = img.thumbnail(160, 160).to_rgba8();
        let (w, h) = thumb.dimensions();
        let pixels: Vec<Rgb> = thumb.pixels().map(|p| if p[3] < 128 { None } else { Some(Rgb(p[0], p[1], p[2])) }).map(|p| p.unwrap_or_default()).collect();
        if pixels.is_empty() {
            anyhow::bail!("{}: no pixels", path.display());
        }
        Ok(Picture { w, h, pixels })
    }

    /// A smaller copy, for drawing in a terminal: `cols` × `rows` cells of two pixels each.
    pub fn cells(&self, cols: u16, rows: u16) -> Vec<Vec<(Rgb, Rgb)>> {
        let (cols, rows) = (cols.max(1) as u32, rows.max(1) as u32);
        let px = |x: u32, y: u32| {
            let sx = (x * self.w / cols).min(self.w - 1);
            let sy = (y * self.h / (rows * 2)).min(self.h - 1);
            self.pixels[(sy * self.w + sx) as usize]
        };
        (0..rows).map(|r| (0..cols).map(|c| (px(c, r * 2), px(c, r * 2 + 1))).collect()).collect()
    }
}

pub fn extract(pic: &Picture, backend: Backend) -> Extracted {
    let labs: Vec<Lab> = pic.pixels.iter().map(|p| p.lab()).collect();
    let mut ex = match backend {
        Backend::KMeans => roles(kmeans(&labs, 12, 20)),
        Backend::MedianCut => roles(median_cut(&pic.pixels, 16)),
        Backend::Dominant => roles(dominant(&labs)),
        Backend::Vibrant => vibrant(&labs),
        Backend::Material => material(&labs),
    };
    spread(&mut ex);
    ex
}

/// Three roles that are three colors. A picture of mostly one hue gives a primary and then more of
/// the same (or grey): those are replaced by its neighbours on the color wheel, whichever of
/// them is furthest from the roles already there.
pub fn spread(ex: &mut Extracted) {
    let p = ex.primary.lch();
    if p.c < 0.04 {
        // a grey picture: grey roles are right
        return;
    }
    let weak = |c: Rgb, taken: &[Lch]| {
        let x = c.lch();
        x.c < 0.04 || taken.iter().any(|t| hue_diff(t.h, x.h).abs() < 25.0)
    };
    let mut taken = vec![p];
    for role in [&mut ex.secondary, &mut ex.tertiary] {
        if weak(*role, &taken) {
            // the first that's far enough (35°) from every role; else the one furthest away
            let gap = |h: f32| taken.iter().map(|t| hue_diff(t.h, h).abs()).fold(f32::MAX, f32::min);
            let turns = [-40.0f32, 60.0, -100.0, 120.0, 180.0].map(|d| p.h + d);
            let h = turns.iter().copied().find(|&h| gap(h) >= 35.0).unwrap_or_else(|| turns.into_iter().max_by(|a, b| gap(*a).total_cmp(&gap(*b))).unwrap());
            *role = Lch::new(p.l, p.c * 0.85, h).rgb();
        }
        taken.push(role.lch());
    }
}

/// how much a color is worth as an accent: common, and colorful
fn accent_score(s: &Swatch) -> f32 {
    let x = s.rgb.lch();
    // near-black and near-white make poor accents, however common
    let light = if x.l < 0.3 || x.l > 0.95 { 0.6 } else { 1.0 };
    s.weight.powf(0.4) * (x.c + 0.015).powf(1.3) * light * if x.c < 0.03 { 0.3 } else { 1.0 }
}

/// Primary, secondary and tertiary from scored swatches: the best accent, then the best ones at
/// least 35° of hue away from those already picked (or, failing that, the next best).
fn roles(mut sw: Vec<Swatch>) -> Extracted {
    sw.sort_by(|a, b| b.weight.total_cmp(&a.weight));
    let mut ranked: Vec<&Swatch> = sw.iter().collect();
    ranked.sort_by(|a, b| accent_score(b).total_cmp(&accent_score(a)));
    let mut picked: Vec<Rgb> = vec![];
    for min_gap in [35.0, 15.0, 0.0] {
        for s in &ranked {
            if picked.len() == 3 {
                break;
            }
            if picked.contains(&s.rgb) {
                continue;
            }
            let h = s.rgb.lch();
            let far = picked.iter().all(|p| {
                let pl = p.lch();
                // greys have no hue: tell them apart by lightness
                if h.c < 0.03 || pl.c < 0.03 { (h.l - pl.l).abs() > 0.1 || min_gap == 0.0 } else { hue_diff(pl.h, h.h).abs() >= min_gap }
            });
            if far {
                picked.push(s.rgb);
            }
        }
    }
    while picked.len() < 3 {
        let last = *picked.last().unwrap_or(&Rgb(128, 128, 128));
        let l = last.lch();
        picked.push(Lch::new(l.l, l.c, l.h + 60.0).rgb());
    }
    Extracted { swatches: sw, primary: picked[0], secondary: picked[1], tertiary: picked[2] }
}

fn to_swatches(groups: Vec<(Lab, usize)>, total: usize) -> Vec<Swatch> {
    let mut out: Vec<Swatch> = vec![];
    for (lab, n) in groups.into_iter().filter(|(_, n)| *n > 0) {
        let sw = Swatch { rgb: lab.rgb(), weight: n as f32 / total.max(1) as f32 };
        // the same color twice (a big flat area split in two): one swatch
        match out.iter_mut().find(|o| o.rgb == sw.rgb) {
            Some(o) => o.weight += sw.weight,
            None => out.push(sw),
        }
    }
    out.sort_by(|a, b| b.weight.total_cmp(&a.weight));
    out
}

/// Lloyd's k-means with k-means++ seeding (deterministic: the same picture, the same colors).
pub fn kmeans(labs: &[Lab], k: usize, iters: usize) -> Vec<Swatch> {
    let k = k.min(labs.len()).max(1);
    let mut rng: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        (rng >> 11) as f64 / (1u64 << 53) as f64
    };
    let mut centers = vec![labs[labs.len() / 2]];
    let mut d2: Vec<f32> = labs.iter().map(|p| p.dist2(centers[0])).collect();
    while centers.len() < k {
        let sum: f64 = d2.iter().map(|&d| d as f64).sum();
        if sum <= 0.0 {
            break;
        }
        let mut target = next() * sum;
        let mut pick = labs.len() - 1;
        for (i, &d) in d2.iter().enumerate() {
            target -= d as f64;
            if target <= 0.0 {
                pick = i;
                break;
            }
        }
        centers.push(labs[pick]);
        for (i, p) in labs.iter().enumerate() {
            d2[i] = d2[i].min(p.dist2(labs[pick]));
        }
    }
    let mut assign = vec![0usize; labs.len()];
    for _ in 0..iters {
        let mut sums = vec![(0.0f32, 0.0f32, 0.0f32, 0usize); centers.len()];
        let mut moved = false;
        for (i, p) in labs.iter().enumerate() {
            let best = (0..centers.len()).min_by(|&a, &b| p.dist2(centers[a]).total_cmp(&p.dist2(centers[b]))).unwrap();
            moved |= assign[i] != best;
            assign[i] = best;
            let s = &mut sums[best];
            s.0 += p.l;
            s.1 += p.a;
            s.2 += p.b;
            s.3 += 1;
        }
        for (c, s) in centers.iter_mut().zip(&sums) {
            if s.3 > 0 {
                let n = s.3 as f32;
                *c = Lab { l: s.0 / n, a: s.1 / n, b: s.2 / n };
            }
        }
        if !moved {
            break;
        }
    }
    let mut counts = vec![0usize; centers.len()];
    for a in assign {
        counts[a] += 1;
    }
    to_swatches(centers.into_iter().zip(counts).collect(), labs.len())
}

/// Median cut: keep splitting the box with the widest channel range at its median.
pub fn median_cut(px: &[Rgb], n: usize) -> Vec<Swatch> {
    let mut boxes: Vec<Vec<Rgb>> = vec![px.to_vec()];
    while boxes.len() < n {
        // the box with the widest range (times its size, so big boxes split first)
        let range = |b: &Vec<Rgb>| -> (usize, u8) {
            let ch = |f: fn(&Rgb) -> u8| {
                let (lo, hi) = b.iter().map(f).fold((255, 0), |(lo, hi), v| (lo.min(v), hi.max(v)));
                hi.saturating_sub(lo)
            };
            let r = [ch(|p| p.0), ch(|p| p.1), ch(|p| p.2)];
            let i = (0..3).max_by_key(|&i| r[i]).unwrap();
            (i, r[i])
        };
        let Some((bi, _)) = boxes.iter().enumerate().filter(|(_, b)| b.len() > 1).max_by_key(|(_, b)| range(b).1 as usize * (b.len() as f64).sqrt() as usize) else { break };
        let mut b = boxes.swap_remove(bi);
        let (ch, r) = range(&b);
        if r == 0 {
            boxes.push(b);
            break;
        }
        b.sort_by_key(|p| [p.0, p.1, p.2][ch]);
        let tail = b.split_off(b.len() / 2);
        boxes.push(b);
        boxes.push(tail);
    }
    let groups = boxes
        .into_iter()
        .map(|b| {
            let n = b.len();
            let (mut l, mut a, mut bb) = (0.0, 0.0, 0.0);
            for p in &b {
                let x = p.lab();
                l += x.l;
                a += x.a;
                bb += x.b;
            }
            let k = n.max(1) as f32;
            (Lab { l: l / k, a: a / k, b: bb / k }, n)
        })
        .collect();
    to_swatches(groups, px.len())
}

/// A histogram of hue (24 slices) for colorful pixels, and lightness (5 steps) for grey ones;
/// each peak becomes a swatch, the average of its pixels.
pub fn dominant(labs: &[Lab]) -> Vec<Swatch> {
    const HUES: usize = 24;
    let mut bins: Vec<(f32, f32, f32, usize)> = vec![(0.0, 0.0, 0.0, 0); HUES + 5];
    for p in labs {
        let c = p.lch();
        let i = if c.c < 0.035 { HUES + ((c.l * 5.0) as usize).min(4) } else { (c.h / (360.0 / HUES as f32)) as usize % HUES };
        let b = &mut bins[i];
        b.0 += p.l;
        b.1 += p.a;
        b.2 += p.b;
        b.3 += 1;
    }
    // peaks: hue slices fuller than both neighbours (ties count), and the grey steps as they are
    let n = |i: usize| bins[i].3;
    let mut groups = vec![];
    for i in 0..HUES {
        let (l, r) = (n((i + HUES - 1) % HUES), n((i + 1) % HUES));
        if n(i) > 0 && n(i) >= l && n(i) >= r {
            // the peak takes its neighbours' pixels too
            let mut sum = bins[i];
            for j in [(i + HUES - 1) % HUES, (i + 1) % HUES] {
                sum.0 += bins[j].0;
                sum.1 += bins[j].1;
                sum.2 += bins[j].2;
                sum.3 += bins[j].3;
            }
            let k = sum.3 as f32;
            groups.push((Lab { l: sum.0 / k, a: sum.1 / k, b: sum.2 / k }, sum.3));
        }
    }
    for b in &bins[HUES..] {
        if b.3 > 0 {
            let k = b.3 as f32;
            groups.push((Lab { l: b.0 / k, a: b.1 / k, b: b.2 / k }, b.3));
        }
    }
    to_swatches(groups, labs.len())
}

/// Android's Palette targets: for each, the swatch closest to its lightness and colorfulness,
/// weighted by how common it is.
fn vibrant(labs: &[Lab]) -> Extracted {
    let sw = kmeans(labs, 16, 20);
    // (name, target lightness, min, max lightness, wants colorful)
    const TARGETS: [(f32, f32, f32, bool); 6] = [
        (0.62, 0.45, 0.80, true),  // vibrant
        (0.80, 0.68, 1.00, true),  // light vibrant
        (0.38, 0.00, 0.50, true),  // dark vibrant
        (0.62, 0.45, 0.80, false), // muted
        (0.80, 0.68, 1.00, false), // light muted
        (0.38, 0.00, 0.50, false), // dark muted
    ];
    let max_w = sw.iter().map(|s| s.weight).fold(0.0, f32::max).max(1e-6);
    let mut used: Vec<Rgb> = vec![];
    let mut found: Vec<Option<Rgb>> = vec![];
    for (tl, lo, hi, vivid) in TARGETS {
        let best = sw
            .iter()
            .filter(|s| !used.contains(&s.rgb))
            .filter(|s| {
                let c = s.rgb.lch();
                (lo..=hi).contains(&c.l) && if vivid { c.c >= 0.08 } else { c.c < 0.1 }
            })
            .max_by(|a, b| {
                let score = |s: &Swatch| {
                    let c = s.rgb.lch();
                    let sat = if vivid { c.c / 0.25 } else { 1.0 - c.c / 0.1 };
                    sat.min(1.0) * 3.0 + (1.0 - (c.l - tl).abs() * 2.0) * 6.0 + s.weight / max_w * 1.0
                };
                score(a).total_cmp(&score(b))
            })
            .map(|s| s.rgb);
        if let Some(c) = best {
            used.push(c);
        }
        found.push(best);
    }
    let mut ex = roles(sw);
    // vibrant, then light vibrant or muted, then dark vibrant: whatever the picture has
    let pick = |order: &[usize]| order.iter().find_map(|&i| found[i]);
    if let Some(p) = pick(&[0, 1, 2]) {
        ex.primary = p;
    }
    if let Some(s) = pick(&[1, 3, 4]).filter(|c| *c != ex.primary) {
        ex.secondary = s;
    }
    if let Some(t) = pick(&[2, 5, 4]).filter(|c| *c != ex.primary && *c != ex.secondary) {
        ex.tertiary = t;
    }
    ex
}

/// Material You's idea: score colors for being common *and* colorful (greys can't be the source),
/// prefer hues that cover much of the picture, then derive the rest from that one source color.
fn material(labs: &[Lab]) -> Extracted {
    let sw = kmeans(labs, 24, 20);
    // how much of the picture is near each hue (±15°)
    let hue_share = |h: f32| -> f32 { sw.iter().filter(|s| { let c = s.rgb.lch(); c.c >= 0.03 && hue_diff(c.h, h).abs() <= 15.0 }).map(|s| s.weight).sum() };
    let source = sw
        .iter()
        .filter(|s| s.rgb.lch().c >= 0.04)
        .max_by(|a, b| {
            let score = |s: &Swatch| {
                let c = s.rgb.lch();
                // proportion of the hue matters most, then chroma near 0.14 (Material's 48 in CAM16)
                hue_share(c.h) * 70.0 + (c.c - 0.14).abs().mul_add(-60.0, 10.0).max(-10.0)
            };
            score(a).total_cmp(&score(b))
        })
        .map(|s| s.rgb)
        .unwrap_or(Rgb(66, 133, 244)); // Material's fallback blue
    let s = source.lch();
    // Material's key colors: primary (chroma 48), secondary (16), tertiary (hue + 60, chroma 24)
    let primary = Lch::new(0.7, s.c.max(0.13), s.h).rgb();
    let secondary = Lch::new(0.7, 0.05, s.h).rgb();
    let tertiary = Lch::new(0.7, 0.09, s.h + 60.0).rgb();
    let mut ex = roles(sw);
    ex.primary = primary;
    ex.secondary = secondary;
    ex.tertiary = tertiary;
    ex
}

#[cfg(test)]
mod tests {
    use super::*;

    /// a picture: mostly dark blue, some orange, a little bright pink
    fn sample() -> Picture {
        let mut pixels = vec![Rgb(20, 30, 70); 7000];
        pixels.extend(vec![Rgb(240, 140, 40); 2500]);
        pixels.extend(vec![Rgb(255, 80, 200); 500]);
        Picture { w: 100, h: 100, pixels }
    }

    #[test]
    fn every_backend_finds_the_colors() {
        let pic = sample();
        for b in Backend::ALL {
            let ex = extract(&pic, b);
            assert!(!ex.swatches.is_empty(), "{b:?}");
            let w: f32 = ex.swatches.iter().map(|s| s.weight).sum();
            assert!((w - 1.0).abs() < 0.01, "{b:?} weights sum to {w}");
            // the three roles differ
            assert!(ex.primary != ex.secondary && ex.secondary != ex.tertiary, "{b:?}: {ex:?}");
            // something orange-ish or pink-ish leads: the colorful parts, not the dull blue
            let h = ex.primary.lch();
            assert!(h.c > 0.08, "{b:?} primary {:?} isn't colorful", ex.primary);
        }
        // k-means: the biggest cluster is the dark blue
        let ex = extract(&pic, Backend::KMeans);
        let top = ex.swatches[0].rgb;
        assert!(top.2 > top.0 && ex.swatches[0].weight > 0.6, "{top:?}");
    }

    #[test]
    fn one_hue_pictures_get_three_colors() {
        // shades of purple, like a lot of wallpapers
        let pixels: Vec<Rgb> = (0..10000).map(|i| { let v = (i % 200) as u8; Rgb(v / 2 + 20, 0, v + 40) }).collect();
        let pic = Picture { w: 100, h: 100, pixels };
        for b in Backend::ALL {
            let ex = extract(&pic, b);
            let h: Vec<f32> = [ex.primary, ex.secondary, ex.tertiary].iter().map(|c| c.lch().h).collect();
            for (i, j) in [(0, 1), (0, 2), (1, 2)] {
                assert!(hue_diff(h[i], h[j]).abs() >= 24.0, "{b:?}: {h:?}");
            }
            assert!(ex.secondary.lch().c > 0.04, "{b:?} secondary is grey");
        }
    }

    #[test]
    fn grey_pictures_work() {
        let pixels: Vec<Rgb> = (0..10000).map(|i| { let v = (i % 256) as u8; Rgb(v, v, v) }).collect();
        let pic = Picture { w: 100, h: 100, pixels };
        for b in Backend::ALL {
            let ex = extract(&pic, b);
            assert!(!ex.swatches.is_empty(), "{b:?}");
        }
    }
}
