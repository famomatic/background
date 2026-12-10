//! Colour maths (sRGB <-> OKLab) and the sky palette keyed by sun elevation.
//!
//! The keyframes here are provisional constants (PLAN §12: palettes are
//! constants, easy to tune). The sky shader LUT in P1 must be built from the
//! same table so the wallpaper and the OS accent colour agree.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgb {
    pub r: f32,
    pub g: f32,
    pub b: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Oklab {
    pub l: f32,
    pub a: f32,
    pub b: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Oklch {
    pub l: f32,
    pub c: f32,
    /// Radians.
    pub h: f32,
}

impl Rgb {
    pub const fn new(r: f32, g: f32, b: f32) -> Rgb {
        Rgb { r, g, b }
    }

    pub fn from_hex(hex: u32) -> Rgb {
        let c = |shift: u32| ((hex >> shift) & 0xff) as f32 / 255.0;
        Rgb::new(c(16), c(8), c(0))
    }

    pub fn to_u8(self) -> [u8; 3] {
        let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        [q(self.r), q(self.g), q(self.b)]
    }

    pub fn from_u8(c: [u8; 3]) -> Rgb {
        Rgb::new(c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0)
    }

    pub fn in_gamut(self) -> bool {
        let ok = |v: f32| (-1e-4..=1.0 + 1e-4).contains(&v);
        ok(self.r) && ok(self.g) && ok(self.b)
    }

    pub fn to_oklab(self) -> Oklab {
        let (r, g, b) = (to_linear(self.r), to_linear(self.g), to_linear(self.b));
        let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
        let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
        let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
        Oklab {
            l: 0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
            a: 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
            b: 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
        }
    }

    /// WCAG relative luminance.
    pub fn lerp(self, o: Rgb, t: f32) -> Rgb {
        Rgb::new(self.r + (o.r - self.r) * t, self.g + (o.g - self.g) * t, self.b + (o.b - self.b) * t)
    }

    pub fn scale(self, k: f32) -> Rgb {
        Rgb::new(self.r * k, self.g * k, self.b * k)
    }

    pub fn luminance(self) -> f32 {
        0.2126 * to_linear(self.r) + 0.7152 * to_linear(self.g) + 0.0722 * to_linear(self.b)
    }
}

impl Oklab {
    /// Not clamped: check [`Rgb::in_gamut`].
    pub fn to_rgb(self) -> Rgb {
        let l = (self.l + 0.3963377774 * self.a + 0.2158037573 * self.b).powi(3);
        let m = (self.l - 0.1055613458 * self.a - 0.0638541728 * self.b).powi(3);
        let s = (self.l - 0.0894841775 * self.a - 1.2914855480 * self.b).powi(3);
        Rgb {
            r: from_linear(4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s),
            g: from_linear(-1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s),
            b: from_linear(-0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s),
        }
    }

    pub fn to_lch(self) -> Oklch {
        Oklch { l: self.l, c: self.a.hypot(self.b), h: self.b.atan2(self.a) }
    }

    /// Perceptual distance, scaled so that 1.0 is about a just-noticeable step.
    pub fn delta_e(self, o: Oklab) -> f32 {
        let (dl, da, db) = (self.l - o.l, self.a - o.a, self.b - o.b);
        (dl * dl + da * da + db * db).sqrt() * 100.0
    }

    pub fn lerp(self, o: Oklab, t: f32) -> Oklab {
        Oklab { l: self.l + (o.l - self.l) * t, a: self.a + (o.a - self.a) * t, b: self.b + (o.b - self.b) * t }
    }
}

impl Oklch {
    pub fn to_lab(self) -> Oklab {
        Oklab { l: self.l, a: self.c * self.h.cos(), b: self.c * self.h.sin() }
    }

    /// Converts to sRGB, lowering chroma (keeping lightness and hue) until the
    /// colour fits the gamut.
    pub fn to_rgb_in_gamut(self) -> Rgb {
        let direct = self.to_lab().to_rgb();
        if direct.in_gamut() {
            return direct;
        }
        let (mut lo, mut hi) = (0.0f32, self.c);
        for _ in 0..24 {
            let mid = (lo + hi) / 2.0;
            if (Oklch { c: mid, ..self }).to_lab().to_rgb().in_gamut() {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        (Oklch { c: lo, ..self }).to_lab().to_rgb()
    }
}

fn to_linear(v: f32) -> f32 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn from_linear(v: f32) -> f32 {
    if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// (sun elevation in degrees, sky colour near the horizon).
pub const SKY_HORIZON: &[(f32, u32)] = &[
    (-18.0, 0x121a4a), // night: deep indigo
    (-12.0, 0x232a7a),
    (-6.0, 0x6a4fb0),  // blue hour: violet
    (-1.0, 0xe2508c),  // civil twilight: magenta-rose
    (1.0, 0xff7a3a),   // sunset/sunrise: orange
    (6.0, 0xffb25a),   // golden hour: warm gold
    (15.0, 0x8fd2f4),
    (40.0, 0x74bcf4),  // day: clear blue
];

/// Sky colour straight overhead.
pub const SKY_ZENITH: &[(f32, u32)] = &[
    (-18.0, 0x040b2c),
    (-12.0, 0x0a1856),
    (-6.0, 0x23308a),
    (-1.0, 0x4a3f9a),
    (1.0, 0x3f56b0),
    (6.0, 0x2f66c4),
    (15.0, 0x1f66cc),
    (40.0, 0x1c5fc4),
];

/// Halo around the sun (and the warm band along the horizon at dusk).
pub const SKY_GLOW: &[(f32, u32)] = &[
    (-14.0, 0x2a2f7a),
    (-8.0, 0x7a52b8),
    (-3.0, 0xf0609a),
    (0.0, 0xff7a38),
    (4.0, 0xffb05c),
    (12.0, 0xffe0a0),
    (40.0, 0xfff6dc),
];

/// Lit side of the clouds (faces the sun).
pub const CLOUD_LIT: &[(f32, u32)] = &[
    (-18.0, 0x4a58a8),
    (-10.0, 0x7a70c8),
    (-4.0, 0xff8fb4),
    (0.0, 0xffa872),
    (5.0, 0xffd8a8),
    (15.0, 0xfff0dc),
    (40.0, 0xffffff),
];

/// Shaded side of the clouds: cool blue-grey.
pub const CLOUD_SHADE: &[(f32, u32)] = &[
    (-18.0, 0x101a5c),
    (-10.0, 0x1c2674),
    (-4.0, 0x4a3f9a),
    (0.0, 0x5a4aa0),
    (5.0, 0x6a7cc4),
    (15.0, 0x7c9cd8),
    (40.0, 0x86a6dc),
];

/// 0 = no light, 1 = full daylight, by sun elevation.
pub const DAYLIGHT: &[(f32, f32)] = &[(-12.0, 0.0), (-4.0, 0.25), (0.0, 0.55), (6.0, 0.9), (20.0, 1.0)];

/// Strength of the glow around the sun by elevation.
pub const GLOW_STRENGTH: &[(f32, f32)] =
    &[(-14.0, 0.0), (-8.0, 0.25), (-3.0, 0.7), (0.0, 1.0), (6.0, 0.8), (20.0, 0.45), (40.0, 0.35)];

/// Interpolates a colour table in OKLab; clamped at both ends.
pub fn ramp(table: &[(f32, u32)], elevation: f64) -> Rgb {
    let el = elevation as f32;
    let first = table[0];
    let last = table[table.len() - 1];
    if el <= first.0 {
        return Rgb::from_hex(first.1);
    }
    if el >= last.0 {
        return Rgb::from_hex(last.1);
    }
    for w in table.windows(2) {
        let (a, b) = (w[0], w[1]);
        if el <= b.0 {
            let t = (el - a.0) / (b.0 - a.0);
            return Rgb::from_hex(a.1).to_oklab().lerp(Rgb::from_hex(b.1).to_oklab(), t).to_rgb();
        }
    }
    Rgb::from_hex(last.1)
}

/// Interpolates a scalar table linearly; clamped at both ends.
pub fn ramp_scalar(table: &[(f32, f32)], elevation: f64) -> f32 {
    let el = elevation as f32;
    if el <= table[0].0 {
        return table[0].1;
    }
    for w in table.windows(2) {
        if el <= w[1].0 {
            let t = (el - w[0].0) / (w[1].0 - w[0].0);
            return w[0].1 + (w[1].1 - w[0].1) * t;
        }
    }
    table[table.len() - 1].1
}

/// Sky colour near the horizon for a sun elevation, blended in OKLab.
pub fn sky_horizon(elevation: f64) -> Rgb {
    ramp(SKY_HORIZON, elevation)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oklab_round_trips() {
        for hex in [0x000000, 0xffffff, 0xff0000, 0x12ab9c, 0xf2884a] {
            let back = Rgb::from_hex(hex).to_oklab().to_rgb().to_u8();
            let want = Rgb::from_hex(hex).to_u8();
            for i in 0..3 {
                assert!((back[i] as i32 - want[i] as i32).abs() <= 1, "{hex:06x}");
            }
        }
    }

    #[test]
    fn white_is_lightness_one() {
        assert!((Rgb::new(1.0, 1.0, 1.0).to_oklab().l - 1.0).abs() < 1e-3);
    }

    #[test]
    fn gamut_mapping_keeps_hue_and_lightness() {
        let wild = Oklch { l: 0.5, c: 0.5, h: 1.0 };
        let rgb = wild.to_rgb_in_gamut();
        assert!(rgb.in_gamut());
        let back = rgb.to_oklab().to_lch();
        assert!((back.l - 0.5).abs() < 0.02 && (back.h - 1.0).abs() < 0.05, "{back:?}");
    }

    #[test]
    fn every_sky_table_is_sorted_and_continuous() {
        for (name, table) in [("zenith", SKY_ZENITH), ("glow", SKY_GLOW), ("lit", CLOUD_LIT), ("shade", CLOUD_SHADE)] {
            assert!(table.windows(2).all(|w| w[0].0 < w[1].0), "{name} not sorted");
            let mut prev = ramp(table, -25.0).to_oklab();
            let mut el = -25.0;
            while el < 50.0 {
                el += 0.1;
                let cur = ramp(table, el).to_oklab();
                assert!(prev.delta_e(cur) < 3.0, "{name} jumps at {el}");
                prev = cur;
            }
        }
        assert_eq!(ramp_scalar(DAYLIGHT, -50.0), 0.0);
        assert_eq!(ramp_scalar(DAYLIGHT, 50.0), 1.0);
    }

    #[test]
    fn sky_is_continuous_and_clamped() {
        assert_eq!(sky_horizon(-90.0).to_u8(), Rgb::from_hex(0x121a4a).to_u8());
        assert_eq!(sky_horizon(90.0).to_u8(), Rgb::from_hex(0x74bcf4).to_u8());
        let mut prev = sky_horizon(-20.0).to_oklab();
        let mut el = -20.0;
        while el < 45.0 {
            el += 0.1;
            let cur = sky_horizon(el).to_oklab();
            assert!(prev.delta_e(cur) < 2.0, "jump at {el}");
            prev = cur;
        }
    }
}
