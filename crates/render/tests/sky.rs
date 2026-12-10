//! Renders the sky offscreen and checks the properties the shared sky space promises
//! (PLAN §11 P1): continuity across monitors, a sky-only upper monitor, and a day/night
//! difference. Skipped when the machine has no GPU adapter.

use hillview_core::config::Config;
use hillview_core::layout::RectF;
use hillview_core::sky::{SkyFrame, SkyGap, SkySpace};
use hillview_render::{offscreen::{Offscreen, FORMAT}, Gpu, ShaderFile, SkyPass};
use std::sync::Arc;

const SHADER: &str = include_str!("../../../shaders/sky.wgsl");

fn gpu() -> Option<Arc<Gpu>> {
    match Gpu::new(None) {
        Ok(g) => Some(g),
        Err(e) => {
            eprintln!("skipping GPU test: {e}");
            None
        }
    }
}

fn utc(t: &str) -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::parse_from_rfc3339(t).unwrap().with_timezone(&chrono::Utc)
}

fn mon(x: f32, y: f32) -> ([f32; 2], [f32; 2]) {
    ([x, y], [60.0, 34.0])
}

/// Renders `space` with the monitors laid out edge to edge, each `w` x `h` pixels, left to right.
fn render_side_by_side(gpu: &Arc<Gpu>, space: &SkySpace, when: &str, drift: f64, w: u32, h: u32) -> (Vec<u8>, (u32, u32)) {
    let cfg = Config::default();
    let n = space.monitors.len() as u32;
    let size = (w * n, h);
    let rects: Vec<RectF> = (0..n).map(|i| RectF { x: (i * w) as f32, y: 0.0, w: w as f32, h: h as f32 }).collect();
    let mut pass = SkyPass::new(gpu.clone(), FORMAT, ShaderFile::embedded(SHADER)).expect("pipeline");
    let off = Offscreen::new(gpu, size);
    let frame = SkyFrame::compute(space, &cfg, utc(when), drift);
    pass.render(&off.view, size, &rects, &space.monitors, &frame, 0.0, &[]);
    (off.read_rgba(gpu).unwrap(), size)
}

fn px(img: &[u8], width: u32, x: u32, y: u32) -> [i32; 3] {
    let i = ((y * width + x) * 4) as usize;
    [img[i] as i32, img[i + 1] as i32, img[i + 2] as i32]
}

/// Mean colour difference between pixel columns `xa` and `xb` over rows `y0..y1`.
fn col_diff(img: &[u8], width: u32, xa: u32, xb: u32, y0: u32, y1: u32) -> f64 {
    let mut sum = 0.0;
    for y in y0..y1 {
        let (a, b) = (px(img, width, xa, y), px(img, width, xb, y));
        sum += (0..3).map(|k| (a[k] - b[k]).abs()).sum::<i32>() as f64 / 3.0;
    }
    sum / (y1 - y0) as f64
}

#[test]
fn clouds_are_continuous_across_the_seam_only_when_gaps_are_ignored() {
    let Some(gpu) = gpu() else { return };
    let cfg = Config::default();
    let far = [mon(0.0, 0.0), mon(160.0, 0.0)];
    let (w, h) = (400u32, 220u32);
    // Rows that hold clouds at noon: from the top down to just above the horizon.
    let (y0, y1) = (10, (h as f32 * 0.55) as u32);

    let ignore = SkySpace::new(&far, &cfg.scene, SkyGap::Ignore);
    let (img, size) = render_side_by_side(&gpu, &ignore, "2026-12-05T03:20:00Z", 0.0, w, h);
    let seam = col_diff(&img, size.0, w - 1, w, y0, y1);
    // Typical change between neighbouring columns inside a monitor, taken at several places.
    let inside: f64 = [60u32, 140, 230, 320].iter().map(|&x| col_diff(&img, size.0, x, x + 1, y0, y1)).sum::<f64>() / 4.0;
    assert!(seam <= inside * 2.0 + 1.0, "seam {seam:.2} vs inside {inside:.2}: the cloud field jumps at the seam");

    // With the real gap kept, the two edges show sky 100 cm apart: they do not match.
    let physical = SkySpace::new(&far, &cfg.scene, SkyGap::Physical);
    let (img_p, _) = render_side_by_side(&gpu, &physical, "2026-12-05T03:20:00Z", 0.0, w, h);
    let seam_p = col_diff(&img_p, size.0, w - 1, w, y0, y1);
    assert!(seam_p > seam * 3.0 + 2.0, "physical gap should break continuity: {seam_p:.2} vs {seam:.2}");
}

#[test]
fn clouds_move_with_real_time_and_keep_their_shape() {
    let Some(gpu) = gpu() else { return };
    let cfg = Config::default();
    let space = SkySpace::new(&[mon(0.0, 0.0)], &cfg.scene, SkyGap::Ignore);
    let (w, h) = (600u32, 340u32);
    let (a, _) = render_side_by_side(&gpu, &space, "2026-12-05T03:20:00Z", 0.0, w, h);
    // 0.20 cm/s over 6 s = 1.2 cm of the 60 cm width: the picture shifts by 12 pixels. (A short
    // time on purpose: a cloud's light depends on where it is relative to the sun, so after a long
    // drift it would no longer look the same.)
    let (b, _) = render_side_by_side(&gpu, &space, "2026-12-05T03:20:00Z", 6.0, w, h);
    let shift = (w / 50) as i32;
    let d = |p: [i32; 3], q: [i32; 3]| (0..3).map(|k| (p[k] - q[k]).abs()).sum::<i32>() as f64;
    let (mut moved, mut stayed) = (0.0, 0.0);
    for y in (10..250).step_by(2) {
        for x in (shift as u32 + 2..w).step_by(2) {
            // The wind adds to x, so features move towards -x: what was at x is now at x - shift.
            moved += d(px(&a, w, x, y), px(&b, w, (x as i32 - shift) as u32, y));
            stayed += d(px(&a, w, x, y), px(&b, w, x, y));
        }
    }
    // Not exact (lighting depends on the sun direction in sky space, which does not drift),
    // but the shifted comparison must fit far better than no shift.
    assert!(moved < stayed * 0.8, "clouds did not drift: moved {moved:.0} vs unmoved {stayed:.0}");
}

#[test]
fn upper_monitor_of_a_stack_shows_sky_only() {
    let Some(gpu) = gpu() else { return };
    let cfg = Config::default();
    let space = SkySpace::new(&[mon(0.0, 0.0), mon(0.0, -35.6)], &cfg.scene, SkyGap::Ignore);
    assert_eq!(space.monitors.len(), 2);
    let (w, h) = (400u32, 220u32);
    let size = (w, h * 2);
    // Stack vertically: monitor 1 (upper) on top.
    let rects = [RectF { x: 0.0, y: h as f32, w: w as f32, h: h as f32 }, RectF { x: 0.0, y: 0.0, w: w as f32, h: h as f32 }];
    let mut pass = SkyPass::new(gpu.clone(), FORMAT, ShaderFile::embedded(SHADER)).unwrap();
    let off = Offscreen::new(&gpu, size);
    let frame = SkyFrame::compute(&space, &cfg, utc("2026-12-05T03:20:00Z"), 0.0);
    pass.render(&off.view, size, &rects, &space.monitors, &frame, 0.0, &[]);
    let img = off.read_rgba(&gpu).unwrap();
    // Same row, far apart in x: a plain gradient does not vary sideways (clouds would).
    let mut worst = 0;
    for y in (4..h - 4).step_by(8) {
        let (a, b) = (px(&img, w, 20, y), px(&img, w, w - 20, y));
        worst = worst.max((0..3).map(|k| (a[k] - b[k]).abs()).max().unwrap());
    }
    assert!(worst <= 6, "upper monitor is not clear sky (differs by {worst})");
    // And the horizon monitor below it does have clouds.
    let mut varied = 0;
    for y in (20..120).step_by(8) {
        // Clouds are sparse: compare along the whole row, not just the two ends.
        let row: Vec<[i32; 3]> = (10..w - 10).step_by(10).map(|x| px(&img, w, x, h + y)).collect();
        for k in 0..3 {
            let (lo, hi) = row.iter().fold((i32::MAX, i32::MIN), |(l, hh), p| (l.min(p[k]), hh.max(p[k])));
            varied = varied.max(hi - lo);
        }
    }
    assert!(varied > 20, "lower monitor shows no clouds ({varied})");
}

#[test]
fn night_is_much_darker_than_noon_and_has_stars() {
    let Some(gpu) = gpu() else { return };
    let cfg = Config::default();
    let space = SkySpace::new(&[mon(0.0, 0.0)], &cfg.scene, SkyGap::Ignore);
    let lum = |img: &[u8]| img.chunks(4).map(|p| p[0] as f64 + p[1] as f64 + p[2] as f64).sum::<f64>() / (img.len() / 4) as f64;
    let (noon, _) = render_side_by_side(&gpu, &space, "2026-12-05T03:20:00Z", 0.0, 300, 170);
    let (night, _) = render_side_by_side(&gpu, &space, "2026-12-05T15:00:00Z", 0.0, 300, 170);
    assert!(lum(&noon) > lum(&night) * 4.0, "noon {} night {}", lum(&noon), lum(&night));
    // Some pixel in the night sky is a bright star on a dark background.
    let bright = night.chunks(4).filter(|p| p[0] as i32 + p[1] as i32 + p[2] as i32 > 300).count();
    assert!(bright > 5, "no stars at night");
}

#[test]
fn sky_hot_reload_survives_a_broken_shader() {
    let Some(gpu) = gpu() else { return };
    let dir = std::env::temp_dir().join(format!("hv-sky-reload-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("sky.wgsl");
    std::fs::write(&f, SHADER).unwrap();
    let mut pass = SkyPass::new(gpu.clone(), FORMAT, ShaderFile::with_override(SHADER, &f)).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    std::fs::write(&f, "this is not wgsl").unwrap();
    assert!(!pass.reload_if_changed());
    assert!(pass.last_error.is_some());
    std::thread::sleep(std::time::Duration::from_millis(1100));
    std::fs::write(&f, SHADER).unwrap();
    assert!(pass.reload_if_changed());
    assert!(pass.last_error.is_none());
    let _ = std::fs::remove_dir_all(dir);
}

// ---- ground (P2) -------------------------------------------------------------------------

use hillview_core::sky::GroundLight;
use hillview_render::{GroundDesc, GroundPass};
use hillview_worldgen::SceneParams;

const BAKE: &str = include_str!("../../../shaders/ground_bake.wgsl");
const LIGHT: &str = include_str!("../../../shaders/ground_light.wgsl");

struct Rig {
    gpu: Arc<Gpu>,
    sky: SkyPass,
    ground: GroundPass,
}

fn rig(gpu: &Arc<Gpu>) -> Rig {
    Rig {
        gpu: gpu.clone(),
        sky: SkyPass::new(gpu.clone(), FORMAT, ShaderFile::embedded(SHADER)).unwrap(),
        ground: GroundPass::new(gpu.clone(), ShaderFile::embedded(BAKE), ShaderFile::embedded(LIGHT)).unwrap(),
    }
}

/// One monitor with ground, drawn at `size`; `sun_dir` overrides the light direction.
fn render_ground(r: &mut Rig, params: SceneParams, sun_dir: [f32; 3], size: (u32, u32)) -> Vec<u8> {
    let cfg = Config::default();
    let space = SkySpace::new(&[mon(0.0, 0.0)], &cfg.scene, SkyGap::Ignore);
    let mut frame = SkyFrame::compute(&space, &cfg, utc("2026-12-05T03:20:00Z"), 0.0);
    frame.light = GroundLight { sun_dir, ..frame.light };
    let scene = Arc::new(hillview_worldgen::generate(&params));
    // A new revision each time: the ground is only re-baked when `rev` changes.
    static REV: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let rev = REV.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    r.ground.sync(&[GroundDesc { size, rev, scene: Some(scene), slice: [0.0, 1.0] }]);
    r.ground.light(0, &frame.light);
    let off = Offscreen::new(&r.gpu, size);
    let rects = [RectF { x: 0.0, y: 0.0, w: size.0 as f32, h: size.1 as f32 }];
    r.sky.render(&off.view, size, &rects, &space.monitors, &frame, 0.0, &[r.ground.lit_view(0)]);
    off.read_rgba(&r.gpu).unwrap()
}

fn params_for(size: (u32, u32)) -> SceneParams {
    SceneParams { aspect: size.0 as f32 / size.1 as f32, ..SceneParams::default() }
}

#[test]
fn the_same_seed_renders_the_same_city_and_another_seed_a_different_one() {
    let Some(gpu) = gpu() else { return };
    let mut r = rig(&gpu);
    let size = (480u32, 270u32);
    let sun = [0.5, 0.4, 0.77];
    let a = render_ground(&mut r, params_for(size), sun, size);
    let b = render_ground(&mut r, params_for(size), sun, size);
    assert_eq!(a, b, "same seed must give the same picture");
    let c = render_ground(&mut r, SceneParams { seed: 7, ..params_for(size) }, sun, size);
    let differing = a.chunks(4).zip(c.chunks(4)).filter(|(p, q)| p != q).count();
    assert!(differing > 2000, "another seed should change the city ({differing} pixels differ)");
}

#[test]
fn the_ground_covers_the_bottom_of_the_picture_and_leaves_the_sky_above() {
    let Some(gpu) = gpu() else { return };
    let mut r = rig(&gpu);
    let size = (480u32, 270u32);
    let img = render_ground(&mut r, params_for(size), [0.0, 0.5, 0.86], size);
    // The bottom row is foreground hill: dark green, not sky blue.
    let bottom = px(&img, size.0, 240, size.1 - 3);
    assert!(bottom[2] < 100 && bottom[1] > bottom[0] - 10, "bottom pixel {bottom:?} should be dark foreground");
    // The top row is sky.
    let top = px(&img, size.0, 240, 2);
    assert!(top[2] > 120, "top pixel {top:?} should be sky");
}

/// Mean luminance of a pixel rectangle.
fn mean_lum(img: &[u8], w: u32, x0: u32, x1: u32, y0: u32, y1: u32) -> f64 {
    let mut sum = 0.0;
    let mut n = 0.0;
    for y in y0..y1 {
        for x in x0..x1 {
            let p = px(img, w, x, y);
            sum += 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64;
            n += 1.0;
        }
    }
    sum / n
}

#[test]
fn the_lit_side_of_buildings_follows_the_sun() {
    let Some(gpu) = gpu() else { return };
    let mut r = rig(&gpu);
    let size = (640u32, 360u32);
    // The sun to the left and to the right, same height, shining from the side.
    let left = render_ground(&mut r, params_for(size), [-0.85, 0.35, 0.40], size);
    let right = render_ground(&mut r, params_for(size), [0.85, 0.35, 0.40], size);
    // Buildings left of the middle show their right-hand faces, those right of the middle their
    // left-hand faces. Look at the city band, between the horizon and the foreground hill.
    let (y0, y1) = ((size.1 as f32 * 0.62) as u32, (size.1 as f32 * 0.72) as u32);
    let (lx0, lx1) = ((size.0 as f32 * 0.22) as u32, (size.0 as f32 * 0.46) as u32);
    let (rx0, rx1) = ((size.0 as f32 * 0.54) as u32, (size.0 as f32 * 0.78) as u32);
    let left_half_gain = mean_lum(&right, size.0, lx0, lx1, y0, y1) - mean_lum(&left, size.0, lx0, lx1, y0, y1);
    let right_half_gain = mean_lum(&left, size.0, rx0, rx1, y0, y1) - mean_lum(&right, size.0, rx0, rx1, y0, y1);
    assert!(left_half_gain > 1.5, "left-half buildings should be brighter with the sun on the right ({left_half_gain:.2})");
    assert!(right_half_gain > 1.5, "right-half buildings should be brighter with the sun on the left ({right_half_gain:.2})");
}

#[test]
fn a_monitor_without_ground_shows_no_ground() {
    let Some(gpu) = gpu() else { return };
    let mut r = rig(&gpu);
    let cfg = Config::default();
    let space = SkySpace::new(&[mon(0.0, 0.0), mon(0.0, -35.6)], &cfg.scene, SkyGap::Ignore);
    let size = (200u32, 220u32);
    let frame = SkyFrame::compute(&space, &cfg, utc("2026-12-05T03:20:00Z"), 0.0);
    let off = Offscreen::new(&gpu, size);
    let rects = [RectF { x: 0.0, y: 110.0, w: 200.0, h: 110.0 }, RectF { x: 0.0, y: 0.0, w: 200.0, h: 110.0 }];
    r.sky.render(&off.view, size, &rects, &space.monitors, &frame, 0.0, &[None, None]);
    let img = off.read_rgba(&gpu).unwrap();
    let upper = px(&img, size.0, 100, 100);
    assert!(upper[2] > 100, "the upper monitor must be sky all the way down: {upper:?}");
}
