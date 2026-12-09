//! Loading shared by the window and the screenshot path.

use hillview_core::config::Config;
use hillview_core::layout::Layout;
use hillview_core::sky::{SkyGap, SkySpace};
use hillview_core::time::{SystemClock, TimeSource};
use hillview_core::sky::{SkyFrame, SkyMonitor};
use hillview_render::{Gpu, GroundDesc, GroundPass, ShaderFile, SkyPass};
use hillview_core::layout::RectF;
use hillview_worldgen::{District, Edge, GroundScene, SceneParams};
use std::sync::Arc;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub const SKY_SRC: &str = include_str!("../../../shaders/sky.wgsl");
pub const GROUND_BAKE_SRC: &str = include_str!("../../../shaders/ground_bake.wgsl");
pub const GROUND_LIGHT_SRC: &str = include_str!("../../../shaders/ground_light.wgsl");

pub fn default_config_path() -> Option<PathBuf> {
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
    base.map(|b| b.join("hillview").join("config.toml"))
}

/// Loads the config. A missing file is fine (defaults); a broken one is
/// reported and defaults are used so the wallpaper still runs.
pub fn load_config(path: Option<&Path>) -> (Config, Vec<String>) {
    let mut notes = Vec::new();
    let Some(p) = path else { return (Config::default(), notes) };
    let text = match std::fs::read_to_string(p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Config::default(), notes),
        Err(e) => {
            notes.push(format!("{}: {e}", p.display()));
            return (Config::default(), notes);
        }
    };
    match Config::parse(&text) {
        Ok(mut c) => {
            notes.extend(c.validate().into_iter().map(|w| w.0));
            (c, notes)
        }
        Err(e) => {
            notes.push(format!("{}: {e}", p.display()));
            (Config::default(), notes)
        }
    }
}

pub fn time_source(cfg: &Config) -> TimeSource {
    TimeSource::new(SystemClock::new(), cfg.zone(), cfg.time.scale, cfg.start_instant())
}

pub fn load_layout(path: Option<&Path>) -> Result<Layout, String> {
    match path {
        Some(p) => Layout::load(p),
        None => Layout::load(Path::new("layouts/single.toml"))
            .or_else(|_| Layout::parse(include_str!("../../../layouts/single.toml"))),
    }
}

/// A shader that can be overridden from `dir` (or `./shaders`) and reloaded while running.
pub fn shader_file(dir: Option<&Path>, name: &str, src: &'static str) -> ShaderFile {
    let dir = dir.map(Path::to_path_buf).or_else(|| Path::new("shaders").is_dir().then(|| PathBuf::from("shaders")));
    match dir {
        Some(d) => ShaderFile::with_override(src, d.join(name)),
        None => ShaderFile::embedded(src),
    }
}

pub fn sky_gap(cfg: &Config) -> SkyGap {
    SkyGap::parse(&cfg.display.sky_gap).unwrap_or(SkyGap::Ignore)
}

/// The sky space for a set of `(pos_cm, size_cm)` monitors.
pub fn sky_space(cfg: &Config, monitors: &[([f32; 2], [f32; 2])]) -> SkySpace {
    SkySpace::new(monitors, &cfg.scene, sky_gap(cfg))
}

pub fn layout_monitors(layout: &Layout) -> Vec<([f32; 2], [f32; 2])> {
    layout.monitors.iter().map(|m| (m.pos_cm, m.size_cm)).collect()
}

pub fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// Applies `--at` on top of the config and returns the time source.
pub fn time_source_at(cfg: &mut Config, at: Option<&str>) -> Result<TimeSource, String> {
    if let Some(at) = at {
        cfg.zone().parse_instant(at).map_err(|e| format!("--at: {e}"))?;
        cfg.time.start = at.to_string();
    }
    Ok(time_source(cfg))
}

struct Slot {
    params: SceneParams,
    size: (u32, u32),
    scene: Arc<GroundScene>,
    rev: u64,
}

/// Keeps the generated ground scenes: they are rebuilt only when their inputs change.
#[derive(Default)]
pub struct GroundCache {
    slots: Vec<Option<Slot>>,
    next_rev: u64,
}

fn default_edges(index: usize) -> (Edge, Edge) {
    // Neighbouring monitors mirror each other so a harbour sits next to a harbour.
    if index % 2 == 0 { (Edge::Ridge, Edge::Harbor) } else { (Edge::Harbor, Edge::Ridge) }
}

/// The scene of one monitor and the slice of it that monitor shows (x fractions).
fn scene_params(cfg: &Config, index: usize, m: &SkyMonitor) -> Option<(SceneParams, [f32; 2])> {
    // The horizon is on this monitor only if its bottom edge is at or below it.
    if m.h <= 0.0 || m.y_top >= m.h {
        return None;
    }
    let mc = cfg.monitors.get(index);
    let (dl, dr) = default_edges(index);
    let edge = |s: Option<&String>, d: Edge| s.and_then(|s| Edge::parse(s)).unwrap_or(d);
    let district = if cfg.display.ground_mode.eq_ignore_ascii_case("split") {
        mc.and_then(|m| m.district.as_deref()).and_then(District::parse).unwrap_or([District::Downtown, District::Harbor, District::Residential][index % 3])
    } else {
        District::Downtown
    };
    let panorama = cfg.display.ground_mode.eq_ignore_ascii_case("panorama");
    if panorama {
        // One wide scene across all monitors (the sky width, which already leaves out the gaps or
        // keeps them as hidden bezels), the city anchored over the primary monitor; this monitor
        // shows its own slice of it.
        let w = m.space_width.max(1.0);
        let params = SceneParams {
            seed: cfg.scene.seed,
            aspect: w / m.h,
            horizon: (m.y_top / m.h).clamp(0.12, 0.95),
            edge_left: edge(cfg.monitors.first().and_then(|m| m.edge_left.as_ref()), Edge::Ridge),
            edge_right: edge(cfg.monitors.last().and_then(|m| m.edge_right.as_ref()), Edge::Harbor),
            district: District::Downtown,
            anchor: m.anchor,
        };
        return Some((params, [m.x0 / w, (m.x0 + m.w) / w]));
    }
    Some((SceneParams {
        seed: cfg.scene.seed,
        aspect: m.w / m.h,
        horizon: (m.y_top / m.h).clamp(0.12, 0.95),
        edge_left: edge(mc.and_then(|m| m.edge_left.as_ref()), dl),
        edge_right: edge(mc.and_then(|m| m.edge_right.as_ref()), dr),
        district,
        anchor: 0.5,
    }, [0.0, 1.0]))
}

impl GroundCache {
    /// `first_index` is the index of `mons[0]` among all monitors (edges and districts depend on it).
    pub fn descs(&mut self, cfg: &Config, mons: &[SkyMonitor], sizes: &[(u32, u32)], first_index: usize) -> Vec<GroundDesc> {
        self.slots.resize_with(mons.len(), || None);
        let mut out = Vec::with_capacity(mons.len());
        for (i, m) in mons.iter().enumerate() {
            let size = sizes.get(i).copied().unwrap_or((1, 1));
            let Some((params, slice)) = scene_params(cfg, first_index + i, m) else {
                self.slots[i] = None;
                out.push(GroundDesc { size, rev: 0, scene: None, slice: [0.0, 1.0] });
                continue;
            };
            let fresh = self.slots[i].as_ref().is_some_and(|s| s.params == params);
            if !fresh {
                self.next_rev += 1;
                self.slots[i] = Some(Slot { params, size, scene: Arc::new(hillview_worldgen::generate(&params)), rev: self.next_rev });
            }
            let s = self.slots[i].as_mut().unwrap();
            s.size = size;
            out.push(GroundDesc { size, rev: s.rev, scene: Some(s.scene.clone()), slice });
        }
        out
    }
}

/// Sky + ground for a set of monitors.
pub struct Renderer {
    pub sky: SkyPass,
    pub ground: GroundPass,
    cache: GroundCache,
}

impl Renderer {
    pub fn new(gpu: Arc<Gpu>, format: wgpu::TextureFormat, shader_dir: Option<&Path>) -> Result<Renderer, String> {
        let sky = SkyPass::new(gpu.clone(), format, shader_file(shader_dir, "sky.wgsl", SKY_SRC))?;
        let ground = GroundPass::new(
            gpu,
            shader_file(shader_dir, "ground_bake.wgsl", GROUND_BAKE_SRC),
            shader_file(shader_dir, "ground_light.wgsl", GROUND_LIGHT_SRC),
        )?;
        Ok(Renderer { sky, ground, cache: GroundCache::default() })
    }

    pub fn device(&self) -> &wgpu::Device {
        self.sky.device()
    }

    pub fn queue(&self) -> &wgpu::Queue {
        self.sky.queue()
    }

    /// Picks up shader edits. Returns what was reloaded and any error text (the old shader stays).
    pub fn reload_if_changed(&mut self) -> (bool, Vec<String>) {
        let mut changed = self.sky.reload_if_changed();
        changed |= self.ground.reload_if_changed();
        let errors = [self.sky.last_error.take(), self.ground.last_error.take()].into_iter().flatten().collect();
        (changed, errors)
    }

    /// Draws all monitors. `rects` are in `view` pixels; `mons` are their sky-space entries and
    /// `first_index` the index of `mons[0]` among all monitors.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        view: &wgpu::TextureView,
        size: (u32, u32),
        rects: &[RectF],
        mons: &[SkyMonitor],
        first_index: usize,
        cfg: &Config,
        frame: &SkyFrame,
        time: f32,
    ) {
        let sizes: Vec<(u32, u32)> = rects.iter().map(|r| (r.w.round().max(1.0) as u32, r.h.round().max(1.0) as u32)).collect();
        let descs = self.cache.descs(cfg, mons, &sizes, first_index);
        self.ground.sync(&descs);
        for i in 0..descs.len() {
            self.ground.light(i, &frame.light);
        }
        let lits: Vec<Option<&wgpu::TextureView>> = (0..descs.len()).map(|i| self.ground.lit_view(i)).collect();
        self.sky.render(view, size, rects, mons, frame, time, &lits);
    }
}
