//! Virtual monitor layouts for the preview mode (PLAN §10), and the geometry
//! used to place monitors in the preview window.
//!
//! Positions and sizes are physical (cm, y grows downwards like a screen), so
//! gaps and stacking can be tested without real hardware.

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct VirtualMonitor {
    pub name: String,
    pub pos_cm: [f32; 2],
    pub size_cm: [f32; 2],
    /// Pixel resolution of this monitor.
    pub resolution: [u32; 2],
    #[serde(default = "one")]
    pub scale: f32,
    /// `#rrggbb` fill used by the P0 test pattern. Optional.
    #[serde(default)]
    pub color: Option<String>,
}

fn one() -> f32 {
    1.0
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Layout {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(rename = "monitor")]
    pub monitors: Vec<VirtualMonitor>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Test-pattern colours for monitors that do not name one.
pub const DEFAULT_COLORS: [[f32; 3]; 6] = [
    [0.84, 0.36, 0.33],
    [0.30, 0.60, 0.85],
    [0.40, 0.75, 0.45],
    [0.90, 0.72, 0.30],
    [0.65, 0.45, 0.82],
    [0.30, 0.75, 0.75],
];

impl Layout {
    pub fn parse(text: &str) -> Result<Layout, String> {
        let l: Layout = toml::from_str(text).map_err(|e| e.to_string())?;
        l.check()?;
        Ok(l)
    }

    pub fn load(path: &std::path::Path) -> Result<Layout, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Layout::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    fn check(&self) -> Result<(), String> {
        if self.monitors.is_empty() {
            return Err("layout has no monitors".into());
        }
        for m in &self.monitors {
            if !(m.size_cm[0] > 0.0 && m.size_cm[1] > 0.0) {
                return Err(format!("monitor `{}`: size_cm must be positive", m.name));
            }
            if m.resolution[0] == 0 || m.resolution[1] == 0 {
                return Err(format!("monitor `{}`: resolution must be positive", m.name));
            }
            if !(m.scale > 0.0) {
                return Err(format!("monitor `{}`: scale must be positive", m.name));
            }
            if let Some(c) = &m.color {
                parse_hex(c).ok_or_else(|| format!("monitor `{}`: bad colour `{c}`", m.name))?;
            }
        }
        Ok(())
    }

    /// Fill colour of monitor `i` (its own, or a default by index).
    pub fn color(&self, i: usize) -> [f32; 3] {
        self.monitors[i]
            .color
            .as_deref()
            .and_then(parse_hex)
            .unwrap_or(DEFAULT_COLORS[i % DEFAULT_COLORS.len()])
    }

    /// Bounding box of all monitors in cm: (min_x, min_y, width, height).
    pub fn bounds_cm(&self) -> RectF {
        let (mut x0, mut y0) = (f32::MAX, f32::MAX);
        let (mut x1, mut y1) = (f32::MIN, f32::MIN);
        for m in &self.monitors {
            x0 = x0.min(m.pos_cm[0]);
            y0 = y0.min(m.pos_cm[1]);
            x1 = x1.max(m.pos_cm[0] + m.size_cm[0]);
            y1 = y1.max(m.pos_cm[1] + m.size_cm[1]);
        }
        RectF { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }
    }

    /// Where each monitor sits inside a window of `width` x `height` pixels:
    /// the whole layout is scaled uniformly (physical gaps are kept), centred,
    /// with `margin` pixels around it. Rects are rounded to whole pixels.
    pub fn fit_to_window(&self, width: u32, height: u32, margin: f32) -> Vec<RectF> {
        let b = self.bounds_cm();
        let avail_w = (width as f32 - 2.0 * margin).max(1.0);
        let avail_h = (height as f32 - 2.0 * margin).max(1.0);
        let s = (avail_w / b.w).min(avail_h / b.h);
        let ox = (width as f32 - b.w * s) / 2.0;
        let oy = (height as f32 - b.h * s) / 2.0;
        self.monitors
            .iter()
            .map(|m| {
                let x0 = (ox + (m.pos_cm[0] - b.x) * s).round();
                let y0 = (oy + (m.pos_cm[1] - b.y) * s).round();
                let x1 = (ox + (m.pos_cm[0] + m.size_cm[0] - b.x) * s).round();
                let y1 = (oy + (m.pos_cm[1] + m.size_cm[1] - b.y) * s).round();
                RectF { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }
            })
            .collect()
    }
}

pub fn parse_hex(s: &str) -> Option<[f32; 3]> {
    let h = s.strip_prefix('#')?;
    if h.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some([((v >> 16) & 0xff) as f32 / 255.0, ((v >> 8) & 0xff) as f32 / 255.0, (v & 0xff) as f32 / 255.0])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn shipped(name: &str) -> Layout {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../layouts").join(name);
        Layout::load(&p).unwrap()
    }

    #[test]
    fn all_shipped_layouts_load() {
        for (f, n) in [("single.toml", 1), ("two-far.toml", 2), ("two-adjacent.toml", 2), ("stacked.toml", 2), ("mixed-dpi.toml", 2)] {
            assert_eq!(shipped(f).monitors.len(), n, "{f}");
        }
    }

    #[test]
    fn two_far_keeps_its_gap_and_two_monitors_do_not_overlap() {
        let l = shipped("two-far.toml");
        let r = l.fit_to_window(1600, 600, 20.0);
        assert!(r[0].x + r[0].w < r[1].x - 20.0, "gap collapsed: {r:?}");
        for m in &r {
            assert!(m.x >= 20.0 - 1.0 && m.x + m.w <= 1580.0 + 1.0 && m.y >= 0.0 && m.y + m.h <= 600.0);
        }
    }

    #[test]
    fn adjacent_monitors_touch_up_to_the_bezel() {
        let r = shipped("two-adjacent.toml").fit_to_window(1600, 600, 20.0);
        let gap = r[1].x - (r[0].x + r[0].w);
        assert!(gap >= 0.0 && gap < r[0].w * 0.05, "gap {gap} vs width {}", r[0].w);
    }

    #[test]
    fn stacked_puts_the_second_monitor_above() {
        let l = shipped("stacked.toml");
        let r = l.fit_to_window(900, 900, 10.0);
        let top = l.monitors.iter().position(|m| m.pos_cm[1] < 0.0).unwrap();
        let other = 1 - top;
        assert!(r[top].y + r[top].h <= r[other].y + 1.0);
    }

    #[test]
    fn physical_aspect_is_preserved() {
        let l = shipped("mixed-dpi.toml");
        let r = l.fit_to_window(1600, 600, 20.0);
        for (m, rect) in l.monitors.iter().zip(&r) {
            let want = m.size_cm[0] / m.size_cm[1];
            assert!((rect.w / rect.h - want).abs() < 0.02, "{} {} vs {}", m.name, rect.w / rect.h, want);
        }
    }

    #[test]
    fn bad_layouts_are_rejected() {
        assert!(Layout::parse("name=\"x\"\nmonitor=[]").is_err());
        let bad = "name=\"x\"\n[[monitor]]\nname=\"a\"\npos_cm=[0,0]\nsize_cm=[0,10]\nresolution=[100,100]";
        assert!(Layout::parse(bad).is_err());
        let bad_color = "name=\"x\"\n[[monitor]]\nname=\"a\"\npos_cm=[0,0]\nsize_cm=[10,10]\nresolution=[100,100]\ncolor=\"red\"";
        assert!(Layout::parse(bad_color).is_err());
    }

    #[test]
    fn colours_default_by_index_and_are_distinct() {
        let l = shipped("two-far.toml");
        assert_ne!(l.color(0), l.color(1));
    }
}
