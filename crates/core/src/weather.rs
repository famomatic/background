//! Weather state and its sources (PLAN §18): WMO codes, Open-Meteo JSON, presets.
//! Pure data and parsing; fetching is done by the app so this stays offline and testable.

use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Precip {
    None,
    Rain,
    Snow,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeatherState {
    /// Sky covered by cloud, 0..1.
    pub cloud_cover: f32,
    /// Fog density, 0 clear .. 1 thick.
    pub fog: f32,
    pub precip: Precip,
    /// 0..1.
    pub intensity: f32,
    pub thunder: bool,
    pub wind_kmh: f32,
    /// Degrees the wind blows from.
    pub wind_dir: f32,
    /// Wet surfaces 0..1 and snow on the ground 0..1. They follow the precipitation but also
    /// outlast it (see `WeatherSource`), so they are their own values.
    pub wet: f32,
    pub snow_cover: f32,
}

impl WeatherState {
    /// The weather the wallpaper was designed around.
    pub const CLEAR: WeatherState =
        WeatherState { cloud_cover: 0.30, fog: 0.0, precip: Precip::None, intensity: 0.0, thunder: false, wind_kmh: 10.0, wind_dir: 270.0, wet: 0.0, snow_cover: 0.0 };

    /// Surface wetness and snow cover that this precipitation would settle at.
    pub fn settled(mut self) -> WeatherState {
        self.wet = if self.precip == Precip::Rain { 0.35 + 0.65 * self.intensity } else { 0.0 };
        self.snow_cover = if self.precip == Precip::Snow { 0.45 + 0.55 * self.intensity } else { 0.0 };
        self
    }

    /// How grey and heavy the sky is: 0 fair .. 1 dark overcast.
    pub fn overcast(&self) -> f32 {
        let c = ((self.cloud_cover - 0.5) / 0.5).clamp(0.0, 1.0);
        (c * c * (3.0 - 2.0 * c) + if self.precip == Precip::None { 0.0 } else { 0.25 + 0.25 * self.intensity }).min(1.0)
    }

    /// `[weather] override` presets.
    pub fn preset(name: &str) -> Option<WeatherState> {
        let c = WeatherState::CLEAR;
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "clear" => c,
            "cloudy" => WeatherState { cloud_cover: 0.95, ..c },
            "fog" => WeatherState { cloud_cover: 0.7, fog: 0.85, wind_kmh: 3.0, ..c },
            "rain" => WeatherState { cloud_cover: 1.0, precip: Precip::Rain, intensity: 0.6, ..c },
            "snow" => WeatherState { cloud_cover: 0.95, precip: Precip::Snow, intensity: 0.6, wind_kmh: 5.0, ..c },
            "storm" => WeatherState { cloud_cover: 1.0, precip: Precip::Rain, intensity: 1.0, thunder: true, wind_kmh: 35.0, ..c },
            _ => return None,
        }
        .settled())
    }

    /// WMO weather interpretation code, plus the measured values when the service gave them.
    pub fn from_wmo(code: i64, cloud_pct: Option<f64>, visibility_m: Option<f64>, wind_kmh: f64, wind_dir: f64) -> WeatherState {
        let (cover, fog, precip, intensity, thunder): (f32, f32, Precip, f32, bool) = match code {
            0 => (0.05, 0.0, Precip::None, 0.0, false),
            1 => (0.2, 0.0, Precip::None, 0.0, false),
            2 => (0.5, 0.0, Precip::None, 0.0, false),
            3 => (0.92, 0.0, Precip::None, 0.0, false),
            45 | 48 => (0.75, 0.85, Precip::None, 0.0, false),
            51 => (0.85, 0.1, Precip::Rain, 0.2, false),
            53 => (0.9, 0.1, Precip::Rain, 0.3, false),
            55 => (0.95, 0.15, Precip::Rain, 0.4, false),
            56 | 57 | 66 | 67 => (0.95, 0.1, Precip::Rain, 0.5, false),
            61 | 80 => (0.9, 0.0, Precip::Rain, 0.4, false),
            63 | 81 => (0.95, 0.05, Precip::Rain, 0.65, false),
            65 | 82 => (1.0, 0.1, Precip::Rain, 0.95, false),
            71 | 77 | 85 => (0.9, 0.05, Precip::Snow, 0.3, false),
            73 => (0.95, 0.1, Precip::Snow, 0.6, false),
            75 | 86 => (1.0, 0.2, Precip::Snow, 0.95, false),
            95 => (1.0, 0.0, Precip::Rain, 0.7, true),
            96 | 99 => (1.0, 0.05, Precip::Rain, 1.0, true),
            _ => (0.3, 0.0, Precip::None, 0.0, false),
        };
        // The measured cloud cover wins for plain skies; the code decides where it implies more.
        let cloud_cover = match (code, cloud_pct) {
            (0..=3, Some(p)) => (p / 100.0) as f32,
            (_, Some(p)) => cover.max((p / 100.0) as f32),
            _ => cover,
        }
        .clamp(0.0, 1.0);
        let vis_fog = visibility_m.map_or(0.0, |v| ((8000.0 - v) / 7000.0).clamp(0.0, 1.0) as f32);
        WeatherState {
            cloud_cover,
            fog: fog.max(vis_fog),
            precip,
            intensity,
            thunder,
            wind_kmh: wind_kmh as f32,
            wind_dir: wind_dir as f32,
            wet: 0.0,
            snow_cover: 0.0,
        }
        .settled()
    }
}

/// A place found by the geocoder.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub name: String,
    pub admin: String,
    pub country: String,
    pub latitude: f64,
    pub longitude: f64,
    pub timezone: String,
}

impl Place {
    pub fn label(&self) -> String {
        [self.name.as_str(), self.admin.as_str(), self.country.as_str()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[derive(Deserialize)]
struct GeoResponse {
    #[serde(default)]
    results: Vec<GeoPlace>,
}
#[derive(Deserialize)]
struct GeoPlace {
    name: String,
    latitude: f64,
    longitude: f64,
    #[serde(default)]
    timezone: String,
    #[serde(default)]
    country: String,
    #[serde(default)]
    admin1: String,
}

/// Open-Meteo geocoding response → candidates, best first.
pub fn parse_geocoding(json: &str) -> Result<Vec<Place>, String> {
    let r: GeoResponse = serde_json::from_str(json).map_err(|e| format!("geocoding reply: {e}"))?;
    Ok(r.results
        .into_iter()
        .map(|p| Place { name: p.name, admin: p.admin1, country: p.country, latitude: p.latitude, longitude: p.longitude, timezone: p.timezone })
        .collect())
}

#[derive(Deserialize)]
struct Forecast {
    current: Current,
}
#[derive(Deserialize)]
struct Current {
    #[serde(default)]
    weather_code: i64,
    cloud_cover: Option<f64>,
    visibility: Option<f64>,
    #[serde(default)]
    wind_speed_10m: f64,
    #[serde(default)]
    wind_direction_10m: f64,
}

/// Open-Meteo forecast response (`current=...`) → state.
pub fn parse_forecast(json: &str) -> Result<WeatherState, String> {
    let f: Forecast = serde_json::from_str(json).map_err(|e| format!("weather reply: {e}"))?;
    let c = f.current;
    Ok(WeatherState::from_wmo(c.weather_code, c.cloud_cover, c.visibility, c.wind_speed_10m, c.wind_direction_10m))
}

pub const FORECAST_FIELDS: &str = "weather_code,cloud_cover,visibility,wind_speed_10m,wind_direction_10m";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wmo_table_is_pinned() {
        let w = |c| WeatherState::from_wmo(c, None, None, 10.0, 0.0);
        assert!(w(0).cloud_cover < 0.1 && w(0).precip == Precip::None);
        assert!(w(3).cloud_cover > 0.85 && w(3).overcast() > 0.8);
        assert!(w(45).fog > 0.8 && w(48).fog > 0.8);
        assert_eq!((w(61).precip, w(65).precip), (Precip::Rain, Precip::Rain));
        assert!(w(65).intensity > w(61).intensity);
        assert_eq!(w(73).precip, Precip::Snow);
        assert!(w(95).thunder && w(99).thunder && !w(65).thunder);
        assert_eq!(w(1234).precip, Precip::None, "unknown codes are fair weather");
    }

    #[test]
    fn measured_values_refine_the_code() {
        let w = WeatherState::from_wmo(1, Some(35.0), Some(2000.0), 5.0, 90.0);
        assert!((w.cloud_cover - 0.35).abs() < 1e-6, "clear-sky codes trust the measured cloud cover");
        assert!(w.fog > 0.8, "low visibility is fog");
        let r = WeatherState::from_wmo(63, Some(10.0), Some(20000.0), 5.0, 90.0);
        assert!(r.cloud_cover >= 0.9, "rain implies a cloudy sky even if the cloud value is low");
    }

    #[test]
    fn presets_and_overcast() {
        for n in ["clear", "cloudy", "fog", "rain", "snow", "storm", "RAIN"] {
            assert!(WeatherState::preset(n).is_some(), "{n}");
        }
        assert!(WeatherState::preset("hail").is_none());
        assert!(WeatherState::CLEAR.overcast() < 0.05);
        assert!(WeatherState::preset("storm").unwrap().overcast() > 0.95);
    }

    #[test]
    fn parses_open_meteo_replies() {
        let g = r#"{"results":[{"id":1,"name":"원주시","latitude":37.34,"longitude":127.95,"country":"대한민국","admin1":"강원특별자치도","timezone":"Asia/Seoul"},{"name":"Other","latitude":1.0,"longitude":2.0}],"generationtime_ms":0.5}"#;
        let p = parse_geocoding(g).unwrap();
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].timezone, "Asia/Seoul");
        assert_eq!(p[0].label(), "원주시, 강원특별자치도, 대한민국");
        assert!(parse_geocoding(r#"{"generationtime_ms":0.2}"#).unwrap().is_empty(), "no match = empty, not an error");
        assert!(parse_geocoding("nope").is_err());
        let f = r#"{"current":{"time":"2026-12-10T10:00","weather_code":61,"cloud_cover":88,"visibility":9000.0,"wind_speed_10m":12.5,"wind_direction_10m":300}}"#;
        let w = parse_forecast(f).unwrap();
        assert_eq!(w.precip, Precip::Rain);
        assert!((w.wind_kmh - 12.5).abs() < 1e-6);
        assert!(parse_forecast("{}").is_err());
    }
}
