//! `--screenshot`: one offscreen frame to a PNG, no window or display needed.

use crate::{cli::Args, common};
use hillview_render::offscreen::{Offscreen, FORMAT};
use hillview_render::{Gpu, MonitorsPass};
use std::path::Path;

pub fn run(args: &Args, out: &Path) -> Result<(), String> {
    let size = args.size.unwrap_or((1600, 600));
    let layout = common::load_layout(args.layout.as_deref())?;
    let gpu = Gpu::new(None)?;
    eprintln!("GPU: {}", gpu.describe());
    let pass = MonitorsPass::new(gpu.clone(), FORMAT, common::shader_file(args.shader_dir.as_deref()))?;
    let rects = layout.fit_to_window(size.0, size.1, 20.0);
    let colors: Vec<_> = (0..layout.monitors.len()).map(|i| layout.color(i)).collect();
    let off = Offscreen::new(&gpu, size);
    pass.render(&off.view, size, &rects, &colors, 0.0);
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
