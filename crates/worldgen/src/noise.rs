//! 1-D value noise for ridge lines.

fn hash(i: i32, seed: u64) -> f32 {
    let mut z = (i as i64 as u64).wrapping_add(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15)).wrapping_add(0x1234_5678);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 40) as f32 / (1u64 << 24) as f32
}

pub fn value(x: f32, seed: u64) -> f32 {
    let i = x.floor();
    let f = x - i;
    let u = f * f * (3.0 - 2.0 * f);
    let (a, b) = (hash(i as i32, seed), hash(i as i32 + 1, seed));
    a + (b - a) * u
}

/// Fractal noise in 0..1 (centred around 0.5).
pub fn fbm(x: f32, seed: u64, octaves: u32) -> f32 {
    let (mut sum, mut amp, mut norm, mut f) = (0.0, 0.5, 0.0, 1.0);
    for k in 0..octaves {
        sum += amp * value(x * f, seed.wrapping_add(k as u64 * 977));
        norm += amp;
        amp *= 0.5;
        f *= 2.1;
    }
    sum / norm
}

pub fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_is_deterministic_smooth_and_bounded() {
        assert_eq!(fbm(3.7, 5, 4), fbm(3.7, 5, 4));
        assert_ne!(fbm(3.7, 5, 4), fbm(3.7, 6, 4));
        let mut prev = fbm(0.0, 1, 4);
        let mut x = 0.0;
        while x < 20.0 {
            x += 0.01;
            let v = fbm(x, 1, 4);
            assert!((0.0..=1.0).contains(&v));
            assert!((v - prev).abs() < 0.08, "jump at {x}");
            prev = v;
        }
    }
}
