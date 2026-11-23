//! Colors: sRGB, OKLab / OKLCH (where "lighter", "more colorful" and "the same hue" mean what eyes
//! think they mean), and hex.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct Rgb(pub u8, pub u8, pub u8);

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Lab {
    pub l: f32,
    pub a: f32,
    pub b: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Lch {
    /// 0 black .. 1 white
    pub l: f32,
    /// 0 grey .. ~0.37
    pub c: f32,
    /// degrees
    pub h: f32,
}

fn to_lin(v: u8) -> f32 {
    let v = v as f32 / 255.0;
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn from_lin(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let v = if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (v * 255.0).round() as u8
}

impl Rgb {
    pub fn parse(s: &str) -> Option<Rgb> {
        let h = s.trim().trim_start_matches('#').trim_start_matches("0x");
        let v = |i: usize, n: usize| u8::from_str_radix(h.get(i..i + n)?, 16).ok();
        match h.len() {
            6 | 8 => Some(Rgb(v(0, 2)?, v(2, 2)?, v(4, 2)?)),
            3 => Some(Rgb(v(0, 1)? * 17, v(1, 1)? * 17, v(2, 1)? * 17)),
            _ => None,
        }
    }

    /// `#rrggbb`
    pub fn hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }

    /// `rrggbb`
    pub fn bare(self) -> String {
        format!("{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }

    pub fn lab(self) -> Lab {
        let (r, g, b) = (to_lin(self.0), to_lin(self.1), to_lin(self.2));
        let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
        let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
        let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
        Lab {
            l: 0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
            a: 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
            b: 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
        }
    }

    pub fn lch(self) -> Lch {
        self.lab().lch()
    }

    /// relative luminance, for contrast ratios
    pub fn luminance(self) -> f32 {
        0.2126 * to_lin(self.0) + 0.7152 * to_lin(self.1) + 0.0722 * to_lin(self.2)
    }

    pub fn contrast(self, o: Rgb) -> f32 {
        let (a, b) = (self.luminance(), o.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }
}

impl Lab {
    pub fn lch(self) -> Lch {
        Lch { l: self.l, c: self.a.hypot(self.b), h: (self.b as f64).atan2(self.a as f64).to_degrees().rem_euclid(360.0) as f32 }
    }

    pub fn dist2(self, o: Lab) -> f32 {
        (self.l - o.l).powi(2) + (self.a - o.a).powi(2) + (self.b - o.b).powi(2)
    }

    fn lin(self) -> [f32; 3] {
        let l_ = (self.l + 0.3963377774 * self.a + 0.2158037573 * self.b).powi(3);
        let m_ = (self.l - 0.1055613458 * self.a - 0.0638541728 * self.b).powi(3);
        let s_ = (self.l - 0.0894841775 * self.a - 1.2914855480 * self.b).powi(3);
        [
            4.0767416621 * l_ - 3.3077115913 * m_ + 0.2309699292 * s_,
            -1.2684380046 * l_ + 2.6097574011 * m_ - 0.3413193965 * s_,
            -0.0041960863 * l_ - 0.7034186168 * m_ + 1.7076147010 * s_,
        ]
    }

    pub fn rgb(self) -> Rgb {
        let v = self.lin();
        Rgb(from_lin(v[0]), from_lin(v[1]), from_lin(v[2]))
    }
}

impl Lch {
    pub fn new(l: f32, c: f32, h: f32) -> Lch {
        Lch { l, c, h: h.rem_euclid(360.0) }
    }

    pub fn lab(self) -> Lab {
        let (s, c) = (self.h as f64).to_radians().sin_cos();
        Lab { l: self.l, a: self.c * c as f32, b: self.c * s as f32 }
    }

    /// To sRGB. Too colorful to show, it gives up chroma (keeping lightness and hue) until it fits.
    pub fn rgb(self) -> Rgb {
        let fits = |c: f32| Lch { c, ..self }.lab().lin().iter().all(|x| (-0.0005..=1.0005).contains(x));
        if fits(self.c) {
            return self.lab().rgb();
        }
        let (mut lo, mut hi) = (0.0, self.c);
        for _ in 0..18 {
            let mid = (lo + hi) / 2.0;
            if fits(mid) { lo = mid } else { hi = mid }
        }
        Lch { c: lo, ..self }.lab().rgb()
    }
}

/// the short way from hue a to hue b, in degrees (-180..180)
pub fn hue_diff(a: f32, b: f32) -> f32 {
    (b - a + 540.0).rem_euclid(360.0) - 180.0
}

/// part of the way from hue a towards hue b
pub fn hue_mix(a: f32, b: f32, t: f32) -> f32 {
    (a + hue_diff(a, b) * t).rem_euclid(360.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        for c in [Rgb(0, 0, 0), Rgb(255, 255, 255), Rgb(255, 113, 206), Rgb(1, 205, 254), Rgb(26, 27, 38)] {
            let back = c.lch();
            let back = Lch::new(back.l, back.c, back.h).rgb();
            for (x, y) in [(c.0, back.0), (c.1, back.1), (c.2, back.2)] {
                assert!(x.abs_diff(y) <= 1, "{c:?} → {back:?}");
            }
        }
        assert_eq!(Rgb::parse("#1a1b26"), Some(Rgb(26, 27, 38)));
        assert_eq!(Rgb::parse("7aa2f7ff"), Some(Rgb(122, 162, 247)));
        assert_eq!(Rgb::parse("0x7aa2f7ff"), Some(Rgb(122, 162, 247)));
        assert_eq!(Rgb::parse("transparent"), None);
        assert!((hue_diff(350.0, 10.0) - 20.0).abs() < 1e-3);
        assert!((Rgb(0, 0, 0).contrast(Rgb(255, 255, 255)) - 21.0).abs() < 0.1);
        // way out of gamut still gives a color of that hue
        let c = Lch::new(0.9, 0.4, 145.0).rgb();
        assert!(c.1 > c.0 && c.1 > c.2);
    }
}
