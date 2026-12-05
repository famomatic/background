//! Loading shared by the window and the screenshot path.

use hillview_core::config::Config;
use hillview_core::layout::Layout;
use hillview_core::time::{SystemClock, TimeSource};
use hillview_render::ShaderFile;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub const SHADER_SRC: &str = include_str!("../../../shaders/monitors.wgsl");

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

pub fn shader_file(dir: Option<&Path>) -> ShaderFile {
    let dir = dir.map(Path::to_path_buf).or_else(|| Path::new("shaders").is_dir().then(|| PathBuf::from("shaders")));
    match dir {
        Some(d) => ShaderFile::with_override(SHADER_SRC, d.join("monitors.wgsl")),
        None => ShaderFile::embedded(SHADER_SRC),
    }
}

pub fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}
