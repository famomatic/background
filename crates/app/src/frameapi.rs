//! A read-only frame server on 127.0.0.1 for programs that want to see the wallpaper (WinHyprland
//! draws glass over it and needs the picture behind). Protocol:
//!
//! * `GET /info`: JSON with the monitors (pixel rectangle, scale, preview size, frame number).
//! * `GET /frame/{n}.jpg`: the latest frame of monitor `n`, 480 px wide, JPEG quality 80, with an
//!   `ETag` (`If-None-Match` gets 304) and `Cache-Control: no-store`.
//!
//! Nothing is rendered for it until someone asks: a request marks the monitor as wanted for a few
//! seconds, the app renders small frames only then, and stops when the requests stop. Loopback
//! only, and the `Host` header must be our own address (no DNS rebinding from a web page).

use serde_json::json;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use winit::event_loop::EventLoopProxy;

/// How long a request keeps a monitor "wanted" (frames keep being made).
pub const KEEP_ALIVE: Duration = Duration::from_secs(5);
/// Preview width in pixels.
pub const PREVIEW_WIDTH: u32 = 480;
/// A frame older than this is not good enough to answer with: wait for a fresh one.
const STALE: Duration = Duration::from_millis(1500);

#[derive(Clone, Debug)]
pub struct MonInfo {
    pub index: usize,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    pub primary: bool,
}

impl MonInfo {
    pub fn preview_size(&self) -> (u32, u32) {
        (PREVIEW_WIDTH, ((PREVIEW_WIDTH as f32 * self.height as f32 / self.width.max(1) as f32).round() as u32).max(1))
    }
}

#[derive(Clone)]
struct Frame {
    jpeg: Arc<Vec<u8>>,
    number: u64,
    made: Instant,
}

#[derive(Default)]
struct State {
    monitors: Vec<MonInfo>,
    frames: Vec<Option<Frame>>,
    wanted_until: Vec<Option<Instant>>,
    counter: Vec<u64>,
}

struct Shared {
    state: Mutex<State>,
    published: Condvar,
}

/// Handle of the running server, held by the app.
#[derive(Clone)]
pub struct Api {
    shared: Arc<Shared>,
}

#[derive(Debug, PartialEq)]
enum Route {
    Info,
    Frame(usize),
    NotFound,
}

fn route(path: &str) -> Route {
    if path == "/info" {
        return Route::Info;
    }
    if let Some(n) = path.strip_prefix("/frame/").and_then(|r| r.strip_suffix(".jpg")) {
        if let Ok(n) = n.parse::<usize>() {
            return Route::Frame(n);
        }
    }
    Route::NotFound
}

fn etag(monitor: usize, number: u64) -> String {
    format!("\"{monitor}-{number}\"")
}

fn text(req: tiny_http::Request, code: u16, body: &str) {
    let mut r = tiny_http::Response::from_string(body.to_string()).with_status_code(code);
    add(&mut r, "Content-Type", "text/plain; charset=utf-8");
    add(&mut r, "Cache-Control", "no-store");
    let _ = req.respond(r);
}

fn add<R: std::io::Read>(r: &mut tiny_http::Response<R>, k: &str, v: &str) {
    if let Ok(h) = tiny_http::Header::from_bytes(k.as_bytes(), v.as_bytes()) {
        r.add_header(h);
    }
}

impl Api {
    /// Starts the server. `wake` is poked when a request arrives so the render loop reacts at once.
    pub fn start(port: u16, wake: EventLoopProxy<()>) -> Result<Api, String> {
        let server = tiny_http::Server::http(("127.0.0.1", port)).map_err(|e| format!("127.0.0.1:{port}: {e}"))?;
        let shared = Arc::new(Shared { state: Mutex::new(State::default()), published: Condvar::new() });
        let api = Api { shared: shared.clone() };
        std::thread::Builder::new()
            .name("frame-api".into())
            .spawn(move || {
                for req in server.incoming_requests() {
                    handle(req, port, &shared, &wake);
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(api)
    }

    /// Tells the server which monitors exist (call again after they change).
    pub fn set_monitors(&self, mons: Vec<MonInfo>) {
        if let Ok(mut s) = self.shared.state.lock() {
            let n = mons.len();
            s.monitors = mons;
            s.frames = vec![None; n];
            s.wanted_until = vec![None; n];
            s.counter.resize(n, 0);
        }
    }

    /// Monitors someone asked for within the last few seconds.
    pub fn wanted(&self) -> Vec<usize> {
        let now = Instant::now();
        self.shared
            .state
            .lock()
            .map(|s| s.wanted_until.iter().enumerate().filter(|(_, w)| w.is_some_and(|t| t > now)).map(|(i, _)| i).collect())
            .unwrap_or_default()
    }

    /// Stores a new frame for monitor `n` and wakes the requests waiting for one.
    pub fn publish(&self, n: usize, jpeg: Vec<u8>) {
        if let Ok(mut s) = self.shared.state.lock() {
            if n >= s.frames.len() {
                return;
            }
            s.counter[n] += 1;
            let number = s.counter[n];
            s.frames[n] = Some(Frame { jpeg: Arc::new(jpeg), number, made: Instant::now() });
            self.shared.published.notify_all();
        }
    }
}

fn handle(req: tiny_http::Request, port: u16, shared: &Arc<Shared>, wake: &EventLoopProxy<()>) {
    if req.method() != &tiny_http::Method::Get {
        return text(req, 405, "GET only");
    }
    let host_ok = req.headers().iter().any(|h| {
        h.field.equiv("Host") && (h.value.as_str() == format!("127.0.0.1:{port}") || h.value.as_str() == format!("localhost:{port}"))
    });
    if !host_ok {
        return text(req, 403, "forbidden");
    }
    let path = req.url().split('?').next().unwrap_or("").to_string();
    match route(&path) {
        Route::NotFound => text(req, 404, "not found"),
        Route::Info => {
            let body = {
                let s = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                let now = Instant::now();
                json!({
                    "version": 1,
                    "preview_width": PREVIEW_WIDTH,
                    "keep_alive_seconds": KEEP_ALIVE.as_secs(),
                    "monitors": s.monitors.iter().map(|m| {
                        let (pw, ph) = m.preview_size();
                        json!({
                            "index": m.index, "x": m.x, "y": m.y, "width": m.width, "height": m.height,
                            "scale": m.scale, "primary": m.primary,
                            "preview": { "width": pw, "height": ph },
                            "frame": s.frames.get(m.index).and_then(|f| f.as_ref()).map_or(0, |f| f.number),
                            "rendering": s.wanted_until.get(m.index).copied().flatten().is_some_and(|t| t > now),
                        })
                    }).collect::<Vec<_>>(),
                })
                .to_string()
            };
            let mut r = tiny_http::Response::from_string(body);
            add(&mut r, "Content-Type", "application/json");
            add(&mut r, "Cache-Control", "no-store");
            let _ = req.respond(r);
        }
        Route::Frame(n) => {
            let asked = Instant::now();
            // Mark the monitor wanted and wake the render loop; then take the newest frame, waiting a
            // moment for a first or fresh one.
            let frame = {
                let mut s = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                if n >= s.monitors.len() {
                    drop(s);
                    return text(req, 404, "no such monitor");
                }
                s.wanted_until[n] = Some(asked + KEEP_ALIVE);
                let fresh = |f: &Option<Frame>| f.as_ref().is_some_and(|f| asked.duration_since(f.made.min(asked)) < STALE);
                if !fresh(&s.frames[n]) {
                    let _ = wake.send_event(());
                    let deadline = asked + Duration::from_millis(2000);
                    loop {
                        let left = deadline.saturating_duration_since(Instant::now());
                        if left.is_zero() {
                            break;
                        }
                        let (g, _) = shared.published.wait_timeout(s, left).unwrap_or_else(|e| e.into_inner());
                        s = g;
                        // A frame made after the request is what we were waiting for.
                        if s.frames[n].as_ref().is_some_and(|f| f.made >= asked) {
                            break;
                        }
                    }
                }
                s.frames[n].clone()
            };
            let Some(f) = frame else {
                let mut r = tiny_http::Response::from_string("no frame yet").with_status_code(503);
                add(&mut r, "Retry-After", "1");
                add(&mut r, "Cache-Control", "no-store");
                let _ = req.respond(r);
                return;
            };
            let tag = etag(n, f.number);
            let unchanged = req.headers().iter().any(|h| h.field.equiv("If-None-Match") && h.value.as_str() == tag);
            if unchanged {
                let mut r = tiny_http::Response::empty(304);
                add(&mut r, "ETag", &tag);
                add(&mut r, "Cache-Control", "no-store");
                let _ = req.respond(r);
                return;
            }
            let mut r = tiny_http::Response::from_data((*f.jpeg).clone());
            add(&mut r, "Content-Type", "image/jpeg");
            add(&mut r, "ETag", &tag);
            add(&mut r, "Cache-Control", "no-store");
            add(&mut r, "X-Frame-Number", &f.number.to_string());
            let _ = req.respond(r);
        }
    }
}

/// RGBA pixels → JPEG (quality 80).
pub fn encode_jpeg(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let rgb: Vec<u8> = rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, 80)
        .encode(&rgb, width as u16, height as u16, jpeg_encoder::ColorType::Rgb)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes() {
        assert_eq!(route("/info"), Route::Info);
        assert_eq!(route("/frame/0.jpg"), Route::Frame(0));
        assert_eq!(route("/frame/12.jpg"), Route::Frame(12));
        for bad in ["/frame/x.jpg", "/frame/1.png", "/frame/-1.jpg", "/frame/.jpg", "/", "/frame/1.jpg/x", "/info/"] {
            assert_eq!(route(bad), Route::NotFound, "{bad}");
        }
    }

    #[test]
    fn preview_keeps_the_aspect_ratio() {
        let m = MonInfo { index: 0, x: 0, y: 0, width: 2560, height: 1440, scale: 1.0, primary: true };
        assert_eq!(m.preview_size(), (480, 270));
        let uhd = MonInfo { width: 3840, height: 2160, ..m.clone() };
        assert_eq!(uhd.preview_size(), (480, 270));
        let tall = MonInfo { width: 1080, height: 1920, ..m };
        assert_eq!(tall.preview_size(), (480, 853));
    }

    #[test]
    fn encodes_a_decodable_jpeg() {
        let (w, h) = (48u32, 27u32);
        let rgba: Vec<u8> = (0..w * h).flat_map(|i| [(i % 255) as u8, 80, 200, 255]).collect();
        let j = encode_jpeg(&rgba, w, h).unwrap();
        assert_eq!(&j[..2], &[0xFF, 0xD8], "JPEG magic");
        assert_eq!(&j[j.len() - 2..], &[0xFF, 0xD9]);
    }

    #[test]
    fn etags_differ_per_monitor_and_frame() {
        assert_ne!(etag(0, 5), etag(1, 5));
        assert_ne!(etag(0, 5), etag(0, 6));
        assert_eq!(etag(2, 7), "\"2-7\"");
    }
}
