//! Cloud sprites, drawn once at start-up on the CPU (PLAN P6 art pass).
//!
//! A real-time shader can afford a handful of discs per pixel; a painter needs hundreds. So the
//! clouds are made offline-style: each sprite is a cumulus built from a few hundred overlapping
//! spherical billows (big ones, then smaller ones on their upper outline, then smaller still),
//! rasterised with a depth test. What is stored is not colour but *shape*: the surface normal, a
//! crease/occlusion value and the coverage. The sky shader then lights it for the current sun and
//! time of day, so the same sprites serve noon, sunset and night.
//!
//! Texel layout (RGBA8): R,G = normal x,y (0.5 + 0.5 n), B = occlusion (1 open .. dark crease),
//! A = coverage.

use std::sync::OnceLock;

pub const SPRITE_W: usize = 768;
pub const SPRITE_H: usize = 512;
pub const COLS: usize = 2;
pub const ROWS: usize = 2;
pub const SPRITES: usize = COLS * ROWS;
pub const ATLAS_W: usize = SPRITE_W * COLS;
pub const ATLAS_H: usize = SPRITE_H * ROWS;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }
    fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.next()
    }
}

#[derive(Clone, Copy)]
struct Disc {
    x: f32,
    y: f32,
    r: f32,
    /// How far toward the viewer this disc's centre is (children sit in front of their parent).
    z0: f32,
    phase: f32,
}

/// The discs of one cloud, in sprite pixels (y down). `base` is the flat bottom.
fn discs(seed: u64) -> Vec<Disc> {
    let mut rng = Rng(seed.wrapping_mul(0x2545_F491_4F6C_DD1D) ^ 0xC10D);
    let (w, h) = (SPRITE_W as f32, SPRITE_H as f32);
    let base = h - 14.0;
    let tower = rng.range(0.55, 1.0);
    let n_big = 7;
    let mut all: Vec<Disc> = Vec::new();
    let mut level: Vec<Disc> = Vec::new();
    for j in 0..n_big {
        let t = j as f32 / (n_big - 1) as f32;
        let r = w * (0.19 - 0.10 * t) * rng.range(0.85, 1.15);
        let x = w * 0.5 + (rng.next() - 0.5) * w * (0.62 - 0.40 * t);
        let y = base - r * 0.78 - t * h * 0.60 * tower;
        level.push(Disc { x, y, r, z0: 0.0, phase: rng.next() * 6.28 });
    }
    all.extend(level.iter().copied());
    // Three generations of smaller billows on the upper outline of the previous one.
    for (generation, (count, scale)) in [(6usize, 0.46f32), (5, 0.45), (4, 0.5)].into_iter().enumerate() {
        let mut next = Vec::new();
        for p in &level {
            let k = count + (rng.next() * 2.0) as usize;
            for _ in 0..k {
                // Mostly the upper half; a few on the sides.
                let a = std::f32::consts::PI * rng.range(-0.12, 1.12);
                let r = p.r * scale * rng.range(0.75, 1.2);
                let d = p.r * rng.range(0.80, 0.98);
                let (x, y) = (p.x + a.cos() * d, p.y - a.sin() * d);
                if y + r * 0.2 > base + 4.0 || x < -r || x > w + r {
                    continue;
                }
                if generation == 2 && rng.next() < 0.35 {
                    continue;
                }
                next.push(Disc { x, y, r, z0: p.z0 + p.r * 0.30, phase: rng.next() * 6.28 });
            }
        }
        all.extend(next.iter().copied());
        level = next;
    }
    all
}

/// Renders one sprite into `out` (SPRITE_W x SPRITE_H, RGBA8).
fn render_sprite(seed: u64, out: &mut [u8]) {
    let ds = discs(seed);
    let (w, h) = (SPRITE_W, SPRITE_H);
    let base = h as f32 - 14.0;
    // Per pixel: best and second-best height, normal and coverage.
    let mut best_z = vec![f32::NEG_INFINITY; w * h];
    let mut second_z = vec![f32::NEG_INFINITY; w * h];
    let mut normal = vec![[0.0f32; 2]; w * h];
    let mut cover = vec![0.0f32; w * h];
    for d in &ds {
        let x0 = ((d.x - d.r * 1.12).floor().max(0.0)) as usize;
        let x1 = ((d.x + d.r * 1.12).ceil().min(w as f32 - 1.0)) as usize;
        let y0 = ((d.y - d.r * 1.12).floor().max(0.0)) as usize;
        let y1 = ((d.y + d.r * 1.12).ceil().min(h as f32 - 1.0)) as usize;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let (dx, dy) = (x as f32 + 0.5 - d.x, y as f32 + 0.5 - d.y);
                let dist = (dx * dx + dy * dy).sqrt();
                // A scalloped outline: the radius wobbles with the angle (cheap pseudo-angle).
                let ux = dx / d.r.max(1.0);
                let uy = dy / d.r.max(1.0);
                let wob = 1.0 + 0.045 * (ux * 7.0 + d.phase).sin() * (uy * 6.0 + d.phase * 1.7).cos() + 0.025 * ((ux - uy) * 15.0 + d.phase * 2.3).sin();
                let r = d.r * wob;
                let edge = (r - dist) / 1.6; // coverage ramps over ~1.6 px
                if edge <= 0.0 {
                    continue;
                }
                let i = y * w + x;
                cover[i] = cover[i].max(edge.min(1.0));
                let inside = (1.0 - (dist / r).powi(2)).max(0.0);
                let z = d.z0 + r * inside.sqrt();
                if z > best_z[i] {
                    second_z[i] = best_z[i];
                    best_z[i] = z;
                    normal[i] = [dx / r, -dy / r]; // y up
                } else if z > second_z[i] {
                    second_z[i] = z;
                }
            }
        }
    }
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            // Flat base, a pixel or two soft.
            let flat = ((base - (y as f32 + 0.5)) / 1.8).clamp(0.0, 1.0);
            let a = cover[i] * flat;
            let o = i * 4;
            if a <= 0.0 || best_z[i] == f32::NEG_INFINITY {
                out[o..o + 4].copy_from_slice(&[128, 128, 255, 0]);
                continue;
            }
            // Where a lobe overlaps another the surface folds: dark crease, fading out over ~16 px
            // of height difference.
            let gap = if second_z[i] == f32::NEG_INFINITY { 99.0 } else { best_z[i] - second_z[i] };
            let t = (gap / 18.0).clamp(0.0, 1.0);
            let ao = 0.35 + 0.65 * t * t * (3.0 - 2.0 * t);
            let n = normal[i];
            out[o] = ((n[0].clamp(-1.0, 1.0) * 0.5 + 0.5) * 255.0) as u8;
            out[o + 1] = ((n[1].clamp(-1.0, 1.0) * 0.5 + 0.5) * 255.0) as u8;
            out[o + 2] = (ao * 255.0) as u8;
            out[o + 3] = (a * 255.0) as u8;
        }
    }
}

pub struct Atlas {
    pub rgba: Vec<u8>,
}

/// The sprite atlas. Made once per process (about a second of CPU on a few threads).
pub fn atlas() -> &'static Atlas {
    static ATLAS: OnceLock<Atlas> = OnceLock::new();
    ATLAS.get_or_init(|| {
        let handles: Vec<_> = (0..SPRITES)
            .map(|k| {
                std::thread::spawn(move || {
                    let mut s = vec![0u8; SPRITE_W * SPRITE_H * 4];
                    render_sprite(1000 + k as u64 * 77, &mut s);
                    s
                })
            })
            .collect();
        let mut rgba = vec![0u8; ATLAS_W * ATLAS_H * 4];
        for (k, hnd) in handles.into_iter().enumerate() {
            let s = hnd.join().expect("cloud sprite thread");
            let (cx, cy) = ((k % COLS) * SPRITE_W, (k / COLS) * SPRITE_H);
            for y in 0..SPRITE_H {
                let dst = ((cy + y) * ATLAS_W + cx) * 4;
                rgba[dst..dst + SPRITE_W * 4].copy_from_slice(&s[y * SPRITE_W * 4..(y + 1) * SPRITE_W * 4]);
            }
        }
        Atlas { rgba }
    })
}

/// UV rectangle (u0, v0, u1, v1) of sprite `k` in the atlas.
pub fn uv_rect(k: usize) -> [f32; 4] {
    let (cx, cy) = (k % COLS, (k / COLS) % ROWS);
    [
        cx as f32 / COLS as f32,
        cy as f32 / ROWS as f32,
        (cx + 1) as f32 / COLS as f32,
        (cy + 1) as f32 / ROWS as f32,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sprite_is_a_flat_based_billowing_cloud() {
        let mut s = vec![0u8; SPRITE_W * SPRITE_H * 4];
        render_sprite(1000, &mut s);
        let alpha = |x: usize, y: usize| s[(y * SPRITE_W + x) * 4 + 3];
        let covered = s.chunks(4).filter(|p| p[3] > 128).count();
        assert!(covered > SPRITE_W * SPRITE_H / 8 && covered < SPRITE_W * SPRITE_H * 3 / 4, "{covered} covered texels");
        // Nothing below the flat base, and the bottom row of the cloud is covered somewhere.
        assert!((0..SPRITE_W).all(|x| alpha(x, SPRITE_H - 6) == 0));
        assert!((0..SPRITE_W).any(|x| alpha(x, SPRITE_H - 40) > 200));
        // The top is rounder and narrower than the base.
        let width_at = |y: usize| (0..SPRITE_W).filter(|x| alpha(*x, y) > 128).count();
        assert!(width_at(SPRITE_H - 60) > width_at(SPRITE_H / 5), "{} vs {}", width_at(SPRITE_H - 60), width_at(SPRITE_H / 5));
        // Creases exist: some covered texels are clearly darker (occlusion) than open ones.
        let dark = s.chunks(4).filter(|p| p[3] > 200 && p[2] < 120).count();
        let open = s.chunks(4).filter(|p| p[3] > 200 && p[2] > 240).count();
        assert!(dark > 200 && open > 5000, "dark {dark} open {open}");
        // Normals vary: left edges lean left, right edges lean right.
        let nx = |x: usize, y: usize| s[(y * SPRITE_W + x) * 4] as i32 - 128;
        let y = SPRITE_H - 100;
        let xs: Vec<usize> = (0..SPRITE_W).filter(|x| alpha(*x, y) > 200).collect();
        let (l, r) = (xs[2], xs[xs.len() - 3]);
        assert!(nx(l, y) < -20 && nx(r, y) > 20, "edge normals {} {}", nx(l, y), nx(r, y));
    }

    /// `HV_DUMP_ATLAS=path cargo test -p hillview-render dump_atlas -- --ignored` writes the raw atlas.
    #[test]
    #[ignore]
    fn dump_atlas() {
        if let Some(p) = std::env::var_os("HV_DUMP_ATLAS") {
            std::fs::write(p, &atlas().rgba).unwrap();
        }
    }
}
