//! `--screenshot`: one offscreen frame to a PNG, no window or display needed.

use crate::{cli::Args, common};
use hillview_core::sky::SkyFrame;
use hillview_render::offscreen::{Offscreen, FORMAT};
use hillview_render::{Gpu, SkyPass};
use std::path::Path;

pub fn run(args: &Args, out: &Path) -> Result<(), String> {
    let size = args.size.unwrap_or((1600, 600));
    let layout = common::load_layout(args.layout.as_deref())?;
    let cfg_path = args.config.clone().or_else(common::default_config_path);
    let (mut cfg, notes) = common::load_config(cfg_path.as_deref());
    for n in notes {
        eprintln!("config: {n}");
    }
    let time = common::time_source_at(&mut cfg, args.at.as_deref())?;
    let gpu = Gpu::new(None)?;
    eprintln!("GPU: {}", gpu.describe());
    let pass = SkyPass::new(gpu.clone(), FORMAT, common::shader_file(args.shader_dir.as_deref()))?;
    let rects = layout.fit_to_window(size.0, size.1, 20.0);
    let space = common::sky_space(&cfg, &common::layout_monitors(&layout));
    let drift = args.seconds.unwrap_or(0) as f64;
    let frame = SkyFrame::compute(&space, &cfg, time.now(), drift);
    eprintln!("time {}  sun elevation {:.1} deg  sun {:?}  moon {:?} phase {:.2}", time.now_local(), frame.sun_elevation, frame.sun, frame.moon, frame.moon_phase);
    let off = Offscreen::new(&gpu, size);
    pass.render(&off.view, size, &rects, &space.monitors, &frame, drift as f32);
    let rgba = off.read_rgba(&gpu)?;
    write_png(out, size, &rgba)
}

fn write_png(path: &Path, size: (u32, u32), rgba: &[u8]) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), size.0, size.1);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .and_then(|mut w| w.write_image_data(rgba))
        .map_err(|e| e.to_string())
}
