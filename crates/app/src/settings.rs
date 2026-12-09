//! Settings page (PLAN P5): a tiny web server on 127.0.0.1 and a page it serves, opened from the
//! tray. Search a place, pick it, change weather/audio/display options, save: the values are
//! written into config.toml (comments kept) and the running wallpaper reloads them by itself.
//!
//! Safety: only loopback, only requests whose `Host` is our own address (no DNS rebinding), and
//! every request needs a random token that is only in the URL handed to the browser (no
//! cross-site writes). Place search goes out to Open-Meteo only when the Search button is used.

use crate::{common, live};
use hillview_core::config::Config;
use serde_json::{json, Value};
use std::hash::{BuildHasher, Hasher};
use std::path::PathBuf;

const PAGE: &str = include_str!("settings.html");
const TEMPLATE: &str = include_str!("../../../config.example.toml");

pub struct Server {
    pub url: String,
}

fn token() -> String {
    let rs = std::collections::hash_map::RandomState::new();
    let mut out = String::new();
    for i in 0..2u64 {
        let mut h = rs.build_hasher();
        h.write_u64(i ^ std::process::id() as u64);
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    out.push(v);
                    i += 2;
                } else {
                    out.push(b'%');
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn query_param(query: &str, key: &str) -> Option<String> {
    query.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == key).then(|| percent_decode(v))
    })
}

fn config_json(path: &PathBuf) -> Value {
    let (cfg, _) = common::load_config(Some(path));
    let devices: Vec<String> = crate::audio::list_devices().into_iter().map(|(n, _, _)| n).collect();
    json!({
        "path": path.to_string_lossy(),
        "location": { "query": cfg.location.query, "name": cfg.location.name, "latitude": cfg.location.latitude, "longitude": cfg.location.longitude, "language": cfg.location.language },
        "weather": { "enabled": cfg.weather.enabled, "override": cfg.weather.override_ },
        "audio": { "enabled": cfg.audio.enabled, "device": cfg.audio.device, "sensitivity": cfg.audio.sensitivity, "day_reaction": cfg.audio.day_reaction },
        "display": { "gpu": cfg.display.gpu, "render_scale": cfg.display.render_scale, "bloom": cfg.display.bloom, "fps": cfg.display.fps },
        "scene": { "wind": cfg.scene.wind, "seed": cfg.scene.seed },
        "devices": devices,
    })
}

/// Writes the posted values into the config file, keeping its comments, after checking that the
/// result still parses.
fn save(path: &PathBuf, body: &Value) -> Result<(), String> {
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

fn respond(req: tiny_http::Request, code: u16, content_type: &str, body: String) {
    let mut r = tiny_http::Response::from_string(body).with_status_code(code);
    if let Ok(h) = tiny_http::Header::from_bytes(&b"Content-Type"[..], content_type.as_bytes()) {
        r.add_header(h);
    }
    // Never cached, never framed.
    if let Ok(h) = tiny_http::Header::from_bytes(&b"Cache-Control"[..], &b"no-store"[..]) {
        r.add_header(h);
    }
    if let Ok(h) = tiny_http::Header::from_bytes(&b"X-Frame-Options"[..], &b"DENY"[..]) {
        r.add_header(h);
    }
    let _ = req.respond(r);
}

fn handle(mut req: tiny_http::Request, port: u16, token: &str, path: &PathBuf) {
    let url = req.url().to_string();
    let (route, query) = url.split_once('?').unwrap_or((url.as_str(), ""));
    let host_ok = req.headers().iter().any(|h| h.field.equiv("Host") && h.value.as_str() == format!("127.0.0.1:{port}"));
    let token_ok = query_param(query, "t").as_deref() == Some(token);
    if !host_ok || !token_ok {
        return respond(req, 403, "text/plain", "forbidden".into());
    }
    match (req.method().as_str(), route) {
        ("GET", "/") => respond(req, 200, "text/html; charset=utf-8", PAGE.into()),
        ("GET", "/api/state") => respond(req, 200, "application/json", config_json(path).to_string()),
        ("GET", "/api/search") => {
            let q = query_param(query, "q").unwrap_or_default();
            let lang = query_param(query, "lang").unwrap_or_else(|| "ko".into());
            if q.trim().is_empty() {
                return respond(req, 200, "application/json", "[]".into());
            }
            match live::search_places(q.trim(), &lang) {
                Ok(places) => {
                    let v: Vec<Value> = places
                        .iter()
                        .map(|p| json!({ "label": p.label(), "name": p.name, "latitude": p.latitude, "longitude": p.longitude, "timezone": p.timezone }))
                        .collect();
                    respond(req, 200, "application/json", Value::Array(v).to_string())
                }
                Err(e) => respond(req, 502, "application/json", json!({ "error": e }).to_string()),
            }
        }
        ("POST", "/api/save") => {
            let mut body = String::new();
            let _ = std::io::Read::read_to_string(&mut std::io::Read::take(req.as_reader(), 65536), &mut body);
            match serde_json::from_str::<Value>(&body).map_err(|e| e.to_string()).and_then(|v| save(path, &v)) {
                Ok(()) => respond(req, 200, "application/json", json!({ "ok": true }).to_string()),
                Err(e) => respond(req, 400, "application/json", json!({ "error": e }).to_string()),
            }
        }
        _ => respond(req, 404, "text/plain", "not found".into()),
    }
}

/// Starts the server on a free local port. The returned URL carries the token.
pub fn start(config_path: PathBuf) -> Option<Server> {
    let server = tiny_http::Server::http("127.0.0.1:0").ok()?;
    let port = server.server_addr().to_ip()?.port();
    let tok = token();
    let url = format!("http://127.0.0.1:{port}/?t={tok}");
    std::thread::Builder::new()
        .name("settings".into())
        .spawn(move || {
            for req in server.incoming_requests() {
                handle(req, port, &tok, &config_path);
            }
        })
        .ok()?;
    Some(Server { url })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_strings_decode() {
        assert_eq!(query_param("t=abc&q=%EC%9B%90%EC%A3%BC%EC%8B%9C+x", "q").as_deref(), Some("원주시 x"));
        assert_eq!(query_param("t=abc", "q"), None);
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("a%2"), "a%2");
    }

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
