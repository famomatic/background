//! Writing settings into config.toml (used by the settings window in `settings_ui.rs`).
//!
//! The file is edited in place with `toml_edit`, so the user's comments and the keys the window
//! does not know about survive. The result is checked to still parse before it is written, and
//! the running wallpaper reloads the file by itself.

use hillview_core::config::Config;
use serde_json::Value;
use std::path::Path;

const TEMPLATE: &str = include_str!("../../../config.example.toml");

/// Writes the posted values into the config file, keeping its comments, after checking that the
/// result still parses.
pub fn save(path: &Path, body: &Value) -> Result<(), String> {
    let text = std::fs::read_to_string(path).unwrap_or_else(|_| TEMPLATE.to_string());
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| format!("config.toml is not valid TOML: {e}"))?;
    let set = |doc: &mut toml_edit::DocumentMut, sec: &str, key: &str, v: toml_edit::Value| {
        if !doc.contains_key(sec) {
            doc[sec] = toml_edit::table();
        }
        doc[sec][key] = toml_edit::Item::Value(v);
    };
    let obj = |name: &str| body.get(name).and_then(|v| v.as_object());
    if let Some(l) = obj("location") {
        for k in ["query", "name", "language"] {
            if let Some(v) = l.get(k).and_then(|v| v.as_str()) {
                set(&mut doc, "location", k, v.into());
            }
        }
        for k in ["latitude", "longitude"] {
            if let Some(v) = l.get(k).and_then(|v| v.as_f64()) {
                set(&mut doc, "location", k, v.into());
            }
        }
    }
    if let Some(w) = obj("weather") {
        if let Some(v) = w.get("enabled").and_then(|v| v.as_bool()) {
            set(&mut doc, "weather", "enabled", v.into());
        }
        if let Some(v) = w.get("override").and_then(|v| v.as_str()) {
            set(&mut doc, "weather", "override", v.into());
        }
    }
    if let Some(a) = obj("audio") {
        if let Some(v) = a.get("enabled").and_then(|v| v.as_bool()) {
            set(&mut doc, "audio", "enabled", v.into());
        }
        if let Some(v) = a.get("device").and_then(|v| v.as_str()) {
            set(&mut doc, "audio", "device", v.into());
        }
        for k in ["sensitivity", "day_reaction"] {
            if let Some(v) = a.get(k).and_then(|v| v.as_f64()) {
                set(&mut doc, "audio", k, v.into());
            }
        }
    }
    if let Some(d) = obj("display") {
        if let Some(v) = d.get("gpu").and_then(|v| v.as_str()) {
            set(&mut doc, "display", "gpu", v.into());
        }
        for k in ["render_scale", "bloom"] {
            if let Some(v) = d.get(k).and_then(|v| v.as_f64()) {
                set(&mut doc, "display", k, v.into());
            }
        }
        if let Some(v) = d.get("fps").and_then(|v| v.as_i64()) {
            set(&mut doc, "display", "fps", v.into());
        }
    }
    if let Some(sc) = obj("scene") {
        if let Some(v) = sc.get("wind").and_then(|v| v.as_f64()) {
            set(&mut doc, "scene", "wind", v.into());
        }
        if let Some(v) = sc.get("seed").and_then(|v| v.as_i64()) {
            set(&mut doc, "scene", "seed", v.into());
        }
    }
    let out = doc.to_string();
    Config::parse(&out).map_err(|e| format!("the new settings do not make a valid config: {e}"))?;
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(path, out).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common;
    use serde_json::json;

    #[test]
    fn saving_keeps_comments_and_other_values() {
        let dir = std::env::temp_dir().join(format!("hv-settings-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "# my notes\n[audio]\ndevice = \"X\"  # keep this comment\nsensitivity = 1.5\n").unwrap();
        let body = json!({
            "location": { "query": "", "name": "원주시, 강원도", "latitude": 37.351, "longitude": 127.945 },
            "weather": { "enabled": true, "override": "" },
            "audio": { "sensitivity": 2.0 },
            "display": { "gpu": "low-power", "bloom": 0.5, "fps": 24 },
        });
        save(&path, &body).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# my notes") && text.contains("# keep this comment"), "{text}");
        let (cfg, notes) = common::load_config(Some(&path));
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(cfg.audio.device, "X");
        assert_eq!(cfg.audio.sensitivity, 2.0);
        assert!(cfg.weather.enabled);
        assert_eq!(cfg.location.name, "원주시, 강원도");
        assert!((cfg.location.latitude - 37.351).abs() < 1e-9);
        assert_eq!((cfg.display.gpu.as_str(), cfg.display.fps), ("low-power", 24));
        // A value of the wrong kind is not written.
        let bad = json!({ "display": { "fps": "fast" } });
        save(&path, &bad).unwrap();
        assert_eq!(common::load_config(Some(&path)).0.display.fps, 24);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
