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
    let pass = SkyPass::new(gpu.clone(), FORMAT, ShaderFile::embedded(SHADER)).expect("pipeline");
    let off = Offscreen::new(gpu, size);
    let frame = SkyFrame::compute(space, &cfg, utc(when), drift);
    pass.render(&off.view, size, &rects, &space.monitors, &frame, 0.0);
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
    // 0.25 cm/s over 60 s = 15 cm = a quarter of the 60 cm width: the picture shifts by w/4 pixels.
    let (b, _) = render_side_by_side(&gpu, &space, "2026-12-05T03:20:00Z", 60.0, w, h);
    let shift = (w / 4) as i32;
    let d = |p: [i32; 3], q: [i32; 3]| (0..3).map(|k| (p[k] - q[k]).abs()).sum::<i32>() as f64;
    let (mut moved, mut stayed) = (0.0, 0.0);
    for y in (20..170).step_by(5) {
        for x in (shift as u32..w).step_by(5) {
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
    let pass = SkyPass::new(gpu.clone(), FORMAT, ShaderFile::embedded(SHADER)).unwrap();
    let off = Offscreen::new(&gpu, size);
    let frame = SkyFrame::compute(&space, &cfg, utc("2026-12-05T03:20:00Z"), 0.0);
    pass.render(&off.view, size, &rects, &space.monitors, &frame, 0.0);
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
        let (a, b) = (px(&img, w, 20, h + y), px(&img, w, w - 20, h + y));
        varied = varied.max((0..3).map(|k| (a[k] - b[k]).abs()).max().unwrap());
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
