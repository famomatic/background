//! Place search and live weather (PLAN §18). The only code that talks to the network.
//!
//! Privacy: a request carries a place name or coordinates and nothing else. Place search runs
//! only when `[location] query` is set; weather runs only when `[weather] enabled` is on, no
//! `override` is set and the clock is real time. Both cache their last answer on disk.

use hillview_core::config::Config;
use hillview_core::weather::{self, Place, WeatherState};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const GEOCODE: &str = "https://geocoding-api.open-meteo.com/v1/search";
const FORECAST: &str = "https://api.open-meteo.com/v1/forecast";
/// Weather older than this is dropped and the sky goes back to fair.
const MAX_AGE: Duration = Duration::from_secs(3 * 3600);

fn get(url: &str, query: &[(&str, &str)]) -> Result<String, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(8))).build().into();
    let mut req = agent.get(url);
    for (k, v) in query {
        req = req.query(k, v);
    }
    let mut resp = req.call().map_err(|e| e.to_string())?;
    resp.body_mut().read_to_string().map_err(|e| e.to_string())
}

/// Place search (`--search` and `[location] query`).
pub fn search_places(query: &str, language: &str) -> Result<Vec<Place>, String> {
    let body = get(GEOCODE, &[("name", query), ("count", "5"), ("language", language), ("format", "json")])?;
    weather::parse_geocoding(&body)
}

fn fetch_forecast(lat: f64, lon: f64) -> Result<String, String> {
    get(
        FORECAST,
        &[("latitude", &format!("{lat:.3}")), ("longitude", &format!("{lon:.3}")), ("current", weather::FORECAST_FIELDS), ("timezone", "auto")],
    )
}

fn data_dir() -> Option<PathBuf> {
    crate::common::default_config_path().and_then(|p| p.parent().map(|d| d.to_path_buf()))
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Resolves `[location] query` into coordinates (from the cache when the query is unchanged) and
/// stores them in `cfg`. Returns what to tell the user.
pub fn resolve_location(cfg: &mut Config) -> Vec<String> {
    let query = cfg.location.query.trim().to_string();
    if query.is_empty() {
        return Vec::new();
    }
    let lang = cfg.location.language.clone();
    let path = data_dir().map(|d| d.join("location-cache.json"));
    let cached = path.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    if let Some(c) = &cached {
        if c["query"] == query.as_str() && c["language"] == lang.as_str() {
            if let (Some(la), Some(lo), Some(name)) = (c["latitude"].as_f64(), c["longitude"].as_f64(), c["label"].as_str()) {
                cfg.location.latitude = la;
                cfg.location.longitude = lo;
                return vec![format!("location: {name} ({la:.3}, {lo:.3}) [cached]")];
            }
        }
    }
    match search_places(&query, &lang) {
        Ok(places) => match places.first() {
            Some(p) => {
                cfg.location.latitude = p.latitude;
                cfg.location.longitude = p.longitude;
                if let Some(path) = path {
                    let v = serde_json::json!({
                        "query": query, "language": lang, "label": p.label(),
                        "latitude": p.latitude, "longitude": p.longitude, "timezone": p.timezone,
                    });
                    let _ = std::fs::create_dir_all(path.parent().unwrap_or(std::path::Path::new(".")));
                    let _ = std::fs::write(path, v.to_string());
                }
                vec![format!("location: {} ({:.3}, {:.3}) [{}]", p.label(), p.latitude, p.longitude, p.timezone)]
            }
            None => vec![format!("location: nothing found for `{query}`; using latitude/longitude from the config")],
        },
        Err(e) => vec![format!("location: search failed ({e}); using latitude/longitude from the config")],
    }
}

/// Applies `--weather`, resolves the place name and starts the weather feed (when allowed).
/// `network` false = screenshots: place search is still done (it is cached), weather is not.
pub fn setup(cfg: &mut Config, weather_arg: Option<&str>, network: bool) -> (WeatherSource, Vec<String>) {
    let mut notes = Vec::new();
    if let Some(w) = weather_arg {
        if WeatherState::preset(w).is_some() {
            cfg.weather.override_ = w.to_string();
        } else {
            notes.push(format!("--weather `{w}` is unknown (clear|cloudy|fog|rain|snow|storm); ignored"));
        }
    }
    notes.extend(resolve_location(cfg));
    let src = if network { WeatherSource::new(cfg) } else { WeatherSource::fixed(cfg) };
    (src, notes)
}

/// Where the weather of this frame comes from: a preset, live data, or fair weather.
pub struct WeatherSource {
    preset: Option<WeatherState>,
    rx: Option<Receiver<WeatherState>>,
    live: Option<(WeatherState, Instant)>,
    /// Wetness and snow cover outlast the precipitation: they build up and dry/melt slowly.
    surface: Option<(f32, f32, Instant)>,
}

impl WeatherSource {
    /// No network: the override preset if any, otherwise fair weather (screenshots, tests).
    pub fn fixed(cfg: &Config) -> WeatherSource {
        WeatherSource { preset: WeatherState::preset(&cfg.weather.override_), rx: None, live: None, surface: None }
    }

    pub fn new(cfg: &Config) -> WeatherSource {
        let mut s = Self::fixed(cfg);
        if cfg.weather.enabled && s.preset.is_none() {
            let (tx, rx) = mpsc::channel();
            let (lat, lon) = (cfg.location.latitude, cfg.location.longitude);
            let every = Duration::from_secs(60 * cfg.weather.refresh_minutes.max(5) as u64);
            let cache = data_dir().map(|d| d.join("weather-cache.json"));
            std::thread::spawn(move || loop {
                // Start from the cache while the network answers (or does not).
                let reply = fetch_forecast(lat, lon).ok().inspect(|body| {
                    if let Some(p) = &cache {
                        let v = serde_json::json!({ "at": now_secs(), "lat": lat, "lon": lon, "reply": body });
                        let _ = std::fs::create_dir_all(p.parent().unwrap_or(std::path::Path::new(".")));
                        let _ = std::fs::write(p, v.to_string());
                    }
                });
                if let Some(w) = reply.and_then(|b| weather::parse_forecast(&b).ok()) {
                    if tx.send(w).is_err() {
                        return;
                    }
                }
                std::thread::sleep(every);
            });
            // The cache covers the first seconds and offline starts.
            if let Some(w) = Self::from_cache(lat, lon) {
                s.live = Some(w);
            }
            s.rx = Some(rx);
        }
        s
    }

    fn from_cache(lat: f64, lon: f64) -> Option<(WeatherState, Instant)> {
        let text = std::fs::read_to_string(data_dir()?.join("weather-cache.json")).ok()?;
        let v: serde_json::Value = serde_json::from_str(&text).ok()?;
        let age = Duration::from_secs(now_secs().saturating_sub(v["at"].as_u64()?));
        let same_place = (v["lat"].as_f64()? - lat).abs() < 0.01 && (v["lon"].as_f64()? - lon).abs() < 0.01;
        if !same_place || age > MAX_AGE {
            return None;
        }
        let w = weather::parse_forecast(v["reply"].as_str()?).ok()?;
        Some((w, Instant::now().checked_sub(age)?))
    }

    /// `real_time` false (time scaled or started at a fixed time): live weather would not match
    /// the virtual clock, so the sky stays fair (PLAN §18.3).
    pub fn current(&mut self, real_time: bool) -> WeatherState {
        if let Some(p) = self.preset {
            return p;
        }
        if let Some(rx) = &self.rx {
            while let Ok(w) = rx.try_recv() {
                eprintln!("weather: {w:?}");
                self.live = Some((w, Instant::now()));
            }
        }
        let mut w = match self.live {
            Some((w, at)) if real_time && at.elapsed() < MAX_AGE => w,
            _ => WeatherState::CLEAR,
        };
        // Surfaces: wet within ~1.5 min of rain, dry again in ~20 min; snow settles in ~3 min and
        // melts in ~1 h.
        let now = Instant::now();
        let (mut wet, mut snow, last) = self.surface.unwrap_or((w.wet, w.snow_cover, now));
        let dt = now.duration_since(last).as_secs_f32();
        let step = |cur: f32, target: f32, up: f32, down: f32| {
            if target > cur { (cur + dt / up).min(target) } else { (cur - dt / down).max(target) }
        };
        wet = step(wet, w.wet, 90.0, 1200.0);
        snow = step(snow, w.snow_cover, 180.0, 3600.0);
        self.surface = Some((wet, snow, now));
        w.wet = wet;
        w.snow_cover = snow;
        w
    }
}
