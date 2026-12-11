//! Config schema and loading (PLAN §9). Only the sections implemented so far
//! carry behaviour; the rest are parsed so the example file stays valid.

use crate::accent::{AccentPolicy, Source};
use crate::palette::Rgb;
use crate::time::Zone;
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct Location {
    pub latitude: f64,
    pub longitude: f64,
    /// A place name to search for (PLAN §18.2). When set it wins over latitude/longitude.
    pub query: String,
    /// Display name of the place the coordinates belong to (written by the settings page).
    pub name: String,
    /// Language of the place names the search returns.
    pub language: String,
}
impl Default for Location {
    fn default() -> Self {
        Self { latitude: 37.5665, longitude: 126.9780, query: String::new(), name: String::new(), language: "ko".into() }
    }
}

/// `[api]`: a read-only frame server on 127.0.0.1 for other programs that want to see the
/// wallpaper (a window manager drawing glass over it). Nothing is rendered for it until someone asks.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct Api {
    pub enabled: bool,
    pub port: u16,
}
impl Default for Api {
    fn default() -> Self {
        Self { enabled: true, port: 47931 }
    }
}

/// `[weather]` (PLAN §18.3). Off by default: nothing leaves the machine unless enabled.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct Weather {
    pub enabled: bool,
    /// "", or clear | cloudy | fog | rain | snow | storm: use this instead of live data.
    #[serde(rename = "override")]
    pub override_: String,
    pub refresh_minutes: u32,
}
impl Default for Weather {
    fn default() -> Self {
        Self { enabled: false, override_: String::new(), refresh_minutes: 15 }
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct Scene {
    pub seed: u64,
    pub view_azimuth: f64,
    pub horizontal_fov: f64,
    pub horizon: f64,
    pub wind: f64,
}
impl Default for Scene {
    fn default() -> Self {
        Self { seed: 42, view_azimuth: 180.0, horizontal_fov: 120.0, horizon: 0.30, wind: 1.0 }
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct Display {
    pub ground_mode: String,
    pub sky_gap: String,
    pub fps: u32,
    pub battery_fps: u32,
    /// "display" = GPU that drives the monitors; "low-power" = integrated GPU.
    pub gpu: String,
    /// Desktop render resolution relative to the monitor (0.25..=1), 0 = auto (half when rendering on a GPU that does not drive the monitors); the compositor stretches it.
    pub render_scale: f32,
    /// Strength of the glow around lit windows (0 = off, 1 = default, up to 2).
    pub bloom: f32,
    /// Frame rate while the lake's ripples move (0 = still water). Costs nothing on battery: it is off there.
    pub water_fps: u32,
}
impl Default for Display {
    fn default() -> Self {
        Self { ground_mode: "duplicate".into(), sky_gap: "ignore".into(), fps: 30, battery_fps: 15, gpu: "display".into(), render_scale: 0.0, bloom: 1.0, water_fps: 20 }
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct Audio {
    pub enabled: bool,
    pub sensitivity: f64,
    pub day_reaction: f64,
    /// Output device whose sound to follow: part of its name (see `--list-audio`). Empty = the
    /// default output device.
    pub device: String,
}
impl Default for Audio {
    fn default() -> Self {
        Self { enabled: true, sensitivity: 1.0, day_reaction: 0.3, device: String::new() }
    }
}

/// `[time]` (PLAN §17).
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct TimeCfg {
    pub timezone: String,
    pub scale: f64,
    pub start: String,
}
impl Default for TimeCfg {
    fn default() -> Self {
        Self { timezone: "system".into(), scale: 1.0, start: String::new() }
    }
}

/// `[os_accent]` (PLAN §15).
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct OsAccent {
    pub enabled: bool,
    /// `sky`, `sun`, or `#rrggbb`.
    pub source: String,
    pub min_interval_sec: f64,
    pub min_delta_e: f32,
    pub lightness_range_dark: [f32; 2],
    pub lightness_range_light: [f32; 2],
    pub min_chroma: f32,
    pub restore_on_exit: bool,
}
impl Default for OsAccent {
    fn default() -> Self {
        let p = AccentPolicy::default();
        Self {
            enabled: false,
            source: "sky".into(),
            min_interval_sec: p.min_interval_sec,
            min_delta_e: p.min_delta_e,
            lightness_range_dark: [p.lightness_dark.0, p.lightness_dark.1],
            lightness_range_light: [p.lightness_light.0, p.lightness_light.1],
            min_chroma: p.min_chroma,
            restore_on_exit: true,
        }
    }
}

impl OsAccent {
    pub fn policy(&self) -> AccentPolicy {
        AccentPolicy {
            lightness_dark: (self.lightness_range_dark[0], self.lightness_range_dark[1]),
            lightness_light: (self.lightness_range_light[0], self.lightness_range_light[1]),
            min_chroma: self.min_chroma,
            min_delta_e: self.min_delta_e,
            min_interval_sec: self.min_interval_sec,
        }
    }

    pub fn source(&self) -> Result<Source, String> {
        match self.source.trim().to_ascii_lowercase().as_str() {
            "sky" => Ok(Source::Sky),
            "sun" => Ok(Source::Sun),
            s if s.starts_with('#') && s.len() == 7 => u32::from_str_radix(&s[1..], 16)
                .map(|v| Source::Fixed(Rgb::from_hex(v)))
                .map_err(|_| format!("bad accent colour `{s}`")),
            other => Err(format!("os_accent.source must be sky, sun or #rrggbb, got `{other}`")),
        }
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct MonitorCfg {
    pub id: String,
    pub pos_cm: Option<[f64; 2]>,
    pub size_cm: Option<[f64; 2]>,
    pub bezel_cm: Option<f64>,
    pub edge_left: Option<String>,
    pub edge_right: Option<String>,
    pub district: Option<String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Config {
    pub location: Location,
    pub weather: Weather,
    pub api: Api,
    pub scene: Scene,
    pub display: Display,
    pub audio: Audio,
    pub time: TimeCfg,
    pub os_accent: OsAccent,
    #[serde(rename = "monitor")]
    pub monitors: Vec<MonitorCfg>,
}

/// A config problem that does not stop the program: the setting falls back to
/// a default and the problem is shown to the user.
#[derive(Debug, Clone, PartialEq)]
pub struct Warning(pub String);

impl Config {
    pub fn parse(text: &str) -> Result<Config, String> {
        toml::from_str(text).map_err(|e| e.to_string())
    }

    /// Fixes up values that are out of range and reports each fix.
    pub fn validate(&mut self) -> Vec<Warning> {
        let mut w = Vec::new();
        let d = Config::default();
        if !(-90.0..=90.0).contains(&self.location.latitude) {
            w.push(Warning(format!("location.latitude {} is outside -90..90", self.location.latitude)));
            self.location.latitude = d.location.latitude;
        }
        if !(-180.0..=180.0).contains(&self.location.longitude) {
            w.push(Warning(format!("location.longitude {} is outside -180..180", self.location.longitude)));
            self.location.longitude = d.location.longitude;
        }
        if !self.time.scale.is_finite() {
            w.push(Warning("time.scale is not a number; using 1".into()));
            self.time.scale = 1.0;
        }
        if Zone::parse(&self.time.timezone).is_err() {
            w.push(Warning(format!("time.timezone `{}` is unknown; using the system zone", self.time.timezone)));
            self.time.timezone = "system".into();
        }
        if !self.time.start.trim().is_empty() {
            let zone = Zone::parse(&self.time.timezone).unwrap_or(Zone::System);
            if let Err(e) = zone.parse_instant(&self.time.start) {
                w.push(Warning(format!("time.start ignored: {e}")));
                self.time.start.clear();
            }
        }
        if self.os_accent.source().is_err() {
            w.push(Warning(format!("os_accent.source `{}` is invalid; using sky", self.os_accent.source)));
            self.os_accent.source = "sky".into();
        }
        if self.os_accent.min_interval_sec < 30.0 {
            w.push(Warning("os_accent.min_interval_sec raised to 30 (system UI is re-themed on every change)".into()));
            self.os_accent.min_interval_sec = 30.0;
        }
        if !self.weather.override_.trim().is_empty() && crate::weather::WeatherState::preset(&self.weather.override_).is_none() {
            w.push(Warning(format!("weather.override `{}` is unknown (clear|cloudy|fog|rain|snow|storm); ignored", self.weather.override_)));
            self.weather.override_.clear();
        }
        if self.weather.refresh_minutes < 5 {
            w.push(Warning("weather.refresh_minutes raised to 5".into()));
            self.weather.refresh_minutes = 5;
        }
        if self.display.fps == 0 {
            self.display.fps = d.display.fps;
            w.push(Warning("display.fps cannot be 0; using 30".into()));
        }
        w
    }

    pub fn zone(&self) -> Zone {
        Zone::parse(&self.time.timezone).unwrap_or(Zone::System)
    }

    pub fn start_instant(&self) -> Option<chrono::DateTime<chrono::Utc>> {
        let s = self.time.start.trim();
        if s.is_empty() {
            None
        } else {
            self.zone().parse_instant(s).ok()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_config_is_all_defaults() {
        let c = Config::parse("").unwrap();
        assert_eq!(c, Config::default());
        assert_eq!(c.time.scale, 1.0);
        assert!(!c.os_accent.enabled, "OS accent must be opt-in");
    }

    #[test]
    fn example_file_parses_and_validates_clean() {
        let text = include_str!("../../../config.example.toml");
        let mut c = Config::parse(text).expect("example config parses");
        assert!(c.validate().is_empty());
        assert_eq!(c.monitors.len(), 2);
        assert_eq!(c.time.timezone, "system");
    }

    #[test]
    fn bad_values_fall_back_with_a_warning() {
        let mut c = Config::parse(
            r#"
            [location]
            latitude = 123
            [time]
            timezone = "Nowhere/City"
            start = "not a time"
            [os_accent]
            source = "purple"
            min_interval_sec = 1
            "#,
        )
        .unwrap();
        let w = c.validate();
        assert_eq!(w.len(), 5, "{w:?}");
        assert_eq!(c.location.latitude, 37.5665);
        assert_eq!(c.zone(), Zone::System);
        assert!(c.start_instant().is_none());
        assert_eq!(c.os_accent.min_interval_sec, 30.0);
    }

    #[test]
    fn start_is_read_in_the_configured_zone() {
        let mut c = Config::parse("[time]\ntimezone = \"Asia/Seoul\"\nstart = \"2026-12-05T17:20:00\"\nscale = 600").unwrap();
        assert!(c.validate().is_empty());
        let t = c.start_instant().unwrap();
        assert_eq!(t.to_rfc3339(), "2026-12-05T08:20:00+00:00");
        assert_eq!(c.time.scale, 600.0);
    }

    #[test]
    fn accent_source_forms() {
        let mut a = OsAccent::default();
        assert_eq!(a.source().unwrap(), Source::Sky);
        a.source = "#ff8800".into();
        assert!(matches!(a.source().unwrap(), Source::Fixed(_)));
        a.source = "#zzzzzz".into();
        assert!(a.source().is_err());
    }

    #[test]
    fn unknown_keys_do_not_break_loading() {
        assert!(Config::parse("[future_section]\nx = 1\n[time]\nfoo = 2").is_ok());
    }
}
