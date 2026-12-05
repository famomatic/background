//! Renders the two-far layout offscreen (software Vulkan on CI) and checks
//! that each virtual monitor really shows its own colour.

use hillview_core::layout::Layout;
use hillview_render::{offscreen::{Offscreen, FORMAT}, Gpu, MonitorsPass, ShaderFile};
use std::path::Path;

const SHADER: &str = include_str!("../../../shaders/monitors.wgsl");

fn gpu() -> Option<std::sync::Arc<Gpu>> {
    match Gpu::new(None) {
        Ok(g) => {
            eprintln!("GPU: {}", g.describe());
            Some(g)
        }
        Err(e) => {
            // No adapter at all (e.g. a machine without a Vulkan driver): skip.
            eprintln!("skipping GPU test: {e}");
            None
        }
    }
}

fn px(img: &[u8], w: u32, x: f32, y: f32) -> [u8; 3] {
    let i = ((y as u32 * w + x as u32) * 4) as usize;
    [img[i], img[i + 1], img[i + 2]]
}

fn near(a: [u8; 3], want: [f32; 3]) -> bool {
    (0..3).all(|i| (a[i] as f32 - want[i] * 255.0).abs() <= 1.5)
}

#[test]
fn two_monitors_show_two_different_colours() {
    let Some(gpu) = gpu() else { return };
    let layout = Layout::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../layouts/two-far.toml")).unwrap();
    let size = (1600u32, 600u32);
    let rects = layout.fit_to_window(size.0, size.1, 20.0);
    let colors: Vec<[f32; 3]> = (0..layout.monitors.len()).map(|i| layout.color(i)).collect();

    let pass = MonitorsPass::new(gpu.clone(), FORMAT, ShaderFile::embedded(SHADER)).expect("pipeline");
    let off = Offscreen::new(&gpu, size);
    pass.render(&off.view, size, &rects, &colors, 0.0);
    let img = off.read_rgba(&gpu).unwrap();
    assert_eq!(img.len(), (size.0 * size.1 * 4) as usize);

    let centre = |r: &hillview_core::layout::RectF| (r.x + r.w / 2.0, r.y + r.h / 2.0);
    let (x0, y0) = centre(&rects[0]);
    let (x1, y1) = centre(&rects[1]);
    let a = px(&img, size.0, x0, y0);
    let b = px(&img, size.0, x1, y1);
    assert!(near(a, colors[0]), "left monitor {a:?} vs {:?}", colors[0]);
    assert!(near(b, colors[1]), "right monitor {b:?} vs {:?}", colors[1]);
    assert_ne!(a, b);

    // Between the monitors (the physical gap) it is the background.
    let gap_x = (rects[0].x + rects[0].w + rects[1].x) / 2.0;
    let gap = px(&img, size.0, gap_x, y0);
    assert!(gap.iter().all(|&v| v < 30), "gap should be dark: {gap:?}");
    // The 3 px frame is darker than the fill.
    let edge = px(&img, size.0, rects[0].x + 1.0, y0);
    assert!(edge[0] < a[0], "frame {edge:?} fill {a:?}");
}

#[test]
fn hot_reload_swaps_the_pipeline_and_survives_a_broken_shader() {
    let Some(gpu) = gpu() else { return };
    let dir = std::env::temp_dir().join(format!("hv-reload-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("monitors.wgsl");
    std::fs::write(&f, SHADER).unwrap();

    let mut pass = MonitorsPass::new(gpu.clone(), FORMAT, ShaderFile::with_override(SHADER, &f)).unwrap();
    let size = (200u32, 100u32);
    let rects = [hillview_core::layout::RectF { x: 0.0, y: 0.0, w: 200.0, h: 100.0 }];
    let colors = [[0.2f32, 0.4, 0.6]];
    let off = Offscreen::new(&gpu, size);
    let draw = |pass: &MonitorsPass| {
        pass.render(&off.view, size, &rects, &colors, 0.0);
        px(&off.read_rgba(&gpu).unwrap(), size.0, 100.0, 50.0)
    };
    assert!(near(draw(&pass), colors[0]));

    // 1) a valid edit takes effect: the fragment colour is inverted.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    std::fs::write(&f, SHADER.replace("return vec4<f32>(i.color * frame, 1.0);", "return vec4<f32>((vec3<f32>(1.0) - i.color) * frame, 1.0);")).unwrap();
    assert!(pass.reload_if_changed());
    assert!(near(draw(&pass), [0.8, 0.6, 0.4]));

    // 2) a broken edit is rejected; the previous pipeline keeps drawing.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    std::fs::write(&f, "this is not wgsl").unwrap();
    assert!(!pass.reload_if_changed());
    assert!(pass.last_error.is_some());
    assert!(near(draw(&pass), [0.8, 0.6, 0.4]));

    // 3) fixing it clears the error.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    std::fs::write(&f, SHADER).unwrap();
    assert!(pass.reload_if_changed());
    assert!(pass.last_error.is_none());
    assert!(near(draw(&pass), colors[0]));
    let _ = std::fs::remove_dir_all(dir);
}
