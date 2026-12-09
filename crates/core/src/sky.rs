//! The shared sky space (PLAN §7.4) and the per-frame sky state (PLAN §4.3, §5).
//!
//! All monitors look at one sky. Sky coordinates are centimetres: `x` along the
//! (possibly gap-free) layout, `y` upwards from the horizon. Every frame the sun
//! and moon are projected into it, and the cloud field is sampled from it, so a
//! cloud that leaves one monitor appears on the next.

use crate::audio::AudioLevels;
use crate::config::{Config, Scene};
use crate::moon::moon_position;
use crate::palette::{self, Rgb};
use crate::sun::sun_position;
use crate::weather::{Precip, WeatherState};
use chrono::{DateTime, Timelike, Utc};

/// How the gaps between monitors count for the sky (`display.sky_gap`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkyGap {
    /// Horizontal gaps are removed: a cloud leaving one monitor enters the next at once.
    Ignore,
    /// Real gaps are kept: the cloud is hidden for as long as it crosses the gap.
    Physical,
}

impl SkyGap {
    pub fn parse(s: &str) -> Option<SkyGap> {
        match s.trim().to_ascii_lowercase().as_str() {
            "ignore" => Some(SkyGap::Ignore),
            "physical" => Some(SkyGap::Physical),
            _ => None,
        }
    }
}

/// Elevation (degrees) at the top edge of the monitor that holds the horizon, after the
/// compression below. The vertical scale is artistic: it puts a winter-noon sun in the
/// picture, and the zenith still lands on screen.
pub const ELEVATION_AT_TOP: f64 = 60.0;
/// Up to this elevation the vertical scale is linear; above it, it is squeezed so that
/// 90 degrees ends up at the top edge instead of far above it.
const LINEAR_UP_TO: f64 = 40.0;
const SQUEEZE: f64 = 0.4;

fn squeeze(elevation: f64) -> f64 {
    if elevation <= LINEAR_UP_TO { elevation } else { LINEAR_UP_TO + (elevation - LINEAR_UP_TO) * SQUEEZE }
}

/// One monitor inside the sky space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkyMonitor {
    /// Sky x of the monitor's left edge (cm).
    pub x0: f32,
    /// Height of the monitor's top edge above the horizon (cm).
    pub y_top: f32,
    pub w: f32,
    pub h: f32,
    /// Total sky width (cm), the same for every monitor: a panorama's picture spans all of it.
    pub space_width: f32,
    /// Where the first (primary) monitor's centre is across the sky width, 0..1: the city's anchor.
    pub anchor: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SkySpace {
    pub monitors: Vec<SkyMonitor>,
    /// Total sky width (cm). The cloud field repeats with this period.
    pub width: f32,
    /// Degrees of azimuth per cm.
    pub deg_per_cm_h: f64,
    /// Degrees of elevation per cm.
    pub deg_per_cm_v: f64,
    pub view_azimuth: f64,
}

impl SkySpace {
    /// `monitors` are `(pos_cm, size_cm)`; y grows downwards like a screen.
    pub fn new(monitors: &[([f32; 2], [f32; 2])], scene: &Scene, gap: SkyGap) -> SkySpace {
        assert!(!monitors.is_empty());
        let min_x = monitors.iter().map(|m| m.0[0]).fold(f32::MAX, f32::min);
        let max_x = monitors.iter().map(|m| m.0[0] + m.1[0]).fold(f32::MIN, f32::max);

        // Merge the x ranges; the gaps between merged ranges are what `Ignore` removes.
        let mut spans: Vec<(f32, f32)> = monitors.iter().map(|m| (m.0[0], m.0[0] + m.1[0])).collect();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut merged: Vec<(f32, f32)> = Vec::new();
        for s in spans {
            match merged.last_mut() {
                Some(last) if s.0 <= last.1 => last.1 = last.1.max(s.1),
                _ => merged.push(s),
            }
        }
        let removed_before = |x: f32| -> f32 {
            if gap == SkyGap::Physical {
                return 0.0;
            }
            let mut removed = 0.0;
            for w in merged.windows(2) {
                if w[1].0 <= x {
                    removed += w[1].0 - w[0].1;
                }
            }
            removed
        };
        let total_removed = if gap == SkyGap::Physical { 0.0 } else { merged.windows(2).map(|w| w[1].0 - w[0].1).sum() };
        let width = (max_x - min_x - total_removed).max(1.0);

        // The horizon sits in the lowest monitor, `scene.horizon` of its height up from the bottom.
        let low = monitors.iter().max_by(|a, b| (a.0[1] + a.1[1]).total_cmp(&(b.0[1] + b.1[1]))).unwrap();
        let horizon_y = low.0[1] + low.1[1] - scene.horizon.clamp(0.0, 0.9) as f32 * low.1[1];
        let sky_h_low = (horizon_y - low.0[1]).max(1.0) as f64; // horizon to the top of the lowest monitor

        let fov = scene.horizontal_fov.clamp(10.0, 360.0);
        let first = &monitors[0];
        let anchor = ((first.0[0] - min_x - removed_before(first.0[0]) + first.1[0] / 2.0) / width).clamp(0.0, 1.0);
        SkySpace {
            monitors: monitors
                .iter()
                .map(|m| SkyMonitor {
                    x0: m.0[0] - min_x - removed_before(m.0[0]),
                    y_top: horizon_y - m.0[1],
                    w: m.1[0],
                    h: m.1[1],
                    space_width: width,
                    anchor,
                })
                .collect(),
            width,
            deg_per_cm_h: fov / width as f64,
            deg_per_cm_v: ELEVATION_AT_TOP / sky_h_low,
            view_azimuth: scene.view_azimuth,
        }
    }

    /// Sky position (cm) of a direction. Not clamped: it may lie outside the layout.
    pub fn project(&self, azimuth: f64, elevation: f64) -> (f32, f32) {
        let dx = (azimuth - self.view_azimuth + 540.0).rem_euclid(360.0) - 180.0;
        let x = self.width as f64 / 2.0 + dx / self.deg_per_cm_h;
        (x as f32, (squeeze(elevation) / self.deg_per_cm_v) as f32)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Body {
    /// Sky position (cm); outside `0..width` means outside the view.
    pub x: f32,
    pub y: f32,
    /// 0 hidden .. 1 fully visible.
    pub visible: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SkyFrame {
    pub sun: Body,
    pub sun_elevation: f64,
    pub moon: Body,
    /// 0 new .. 0.5 full .. 1 new.
    pub moon_phase: f32,
    pub zenith: Rgb,
    pub horizon: Rgb,
    pub glow: Rgb,
    pub glow_strength: f32,
    pub sun_color: Rgb,
    pub cloud_lit: Rgb,
    pub cloud_shade: Rgb,
    pub star_alpha: f32,
    /// 0 = bright daylight, 1 = night.
    pub night: f32,
    /// Fraction of the sky the cloud field covers, 0..1.
    pub cloud_cover: f32,
    /// Cloud drift so far (cm), already wrapped into `0..width`.
    pub wind_offset: f32,
    /// Degrees of elevation per cm, for the sky gradient.
    pub deg_per_cm_v: f32,
    pub width: f32,
    /// Crepuscular rays from the sun, 0..1 (strongest with a low sun).
    pub sun_rays: f32,
    /// Window glow strength (`display.bloom`).
    pub bloom: f32,
    /// Falling stuff in front of the picture.
    pub fx: Fx,
    /// Audio reaction: low, mid, high level (sensitivity applied) and the reaction strength for the
    /// time of day (day_reaction by day, 1 at night). All zero when nothing plays.
    pub audio: [f32; 4],
    pub light: GroundLight,
}

/// Precipitation and lightning for the front-most layer (PLAN P3.5).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Fx {
    /// 0 none, 1 rain, 2 snow.
    pub kind: u8,
    pub intensity: f32,
    /// Horizontal lean of the fall per unit of height (wind), negative = leans left.
    pub slant: f32,
    /// Lightning flash 0..1 right now.
    pub flash: f32,
}

/// Lightning at real time `t` seconds: a deterministic storm, a strike every few seconds on
/// average, each a double flicker. 0 = dark, 1 = flash.
pub fn lightning(t: f64) -> f32 {
    const SLOT: f64 = 7.0;
    let hash = |n: i64, k: u64| {
        let mut x = (n as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ k.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x ^= x >> 31;
        x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
        x ^= x >> 29;
        (x >> 11) as f64 / (1u64 << 53) as f64
    };
    let mut f = 0.0f32;
    // A strike late in the previous slot can still be fading.
    for slot in [(t / SLOT).floor() as i64 - 1, (t / SLOT).floor() as i64] {
        if hash(slot, 1) > 0.65 {
            continue; // quiet slot
        }
        let start = slot as f64 * SLOT + hash(slot, 2) * (SLOT - 1.0);
        let dt = t - start;
        if !(0.0..1.2).contains(&dt) {
            continue;
        }
        let pulse = |d: f64, w: f64| if d < 0.0 { 0.0 } else { (-d / w).exp() as f32 };
        f = f.max(pulse(dt, 0.12)).max(0.7 * pulse(dt - 0.22, 0.16)).max(hash(slot, 3) as f32 * 0.0);
    }
    f
}

/// What the ground lighting pass needs (PLAN §4.2).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroundLight {
    /// Unit vector to the sun in the viewer's frame: x right, y up, z toward the viewer.
    pub sun_dir: [f32; 3],
    /// 0 = daylight, 1 = night.
    pub night: f32,
    /// Colour of sunlit surfaces.
    pub key: Rgb,
    /// Colour of shaded surfaces.
    pub ambient: Rgb,
    /// Horizon haze (far things fade into it).
    pub haze: Rgb,
    /// Sky colour reflected by glass and water.
    pub sky: Rgb,
    /// Fog density 0..1: pulls the haze in so even near things fade.
    pub fog: f32,
    /// Fraction of the windows that are lit, 0..1 (PLAN P3): each window has a fixed random rank
    /// and is on when its rank is below this.
    pub windows: f32,
    /// Wet surfaces 0..1 (rain) and snow cover 0..1.
    pub wet: f32,
    pub snow: f32,
}

/// Cloud drift in cm per second at `wind = 1`.
pub const WIND_CM_PER_SEC: f64 = 0.20;

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl SkyFrame {
    /// `real_seconds` drives the cloud drift: it is real time, not the (possibly
    /// accelerated) virtual time (PLAN §17.3).
    pub fn compute(space: &SkySpace, cfg: &Config, now: DateTime<Utc>, real_seconds: f64) -> SkyFrame {
        let (lat, lon) = (cfg.location.latitude, cfg.location.longitude);
        let sun = sun_position(now, lat, lon);
        let moon = moon_position(now, lat, lon);
        let el = sun.elevation;

        let (sx, sy) = space.project(sun.azimuth, sun.elevation);
        let (mx, my) = space.project(moon.azimuth, moon.elevation);
        let daylight = palette::ramp_scalar(palette::DAYLIGHT, el);
        let night = 1.0 - daylight;

        // The moon is faint against a bright sky and hidden below the horizon.
        let moon_vis = smoothstep(-3.0, 2.0, moon.elevation as f32) * (1.0 - 0.85 * daylight);
        let sun_vis = smoothstep(-6.0, -0.5, el as f32);

        // Windows light up through the blue hour, and thin out late at night (local solar time).
        let solar = (now.hour() as f64 + now.minute() as f64 / 60.0 + lon / 15.0).rem_euclid(24.0);
        let since_evening = (solar - 20.0).rem_euclid(24.0) as f32;
        let late = smoothstep(2.0, 5.0, since_evening) * (1.0 - smoothstep(9.0, 10.0, since_evening));
        let windows = smoothstep(4.0, -6.0, el as f32) * (1.0 - 0.6 * late);
        let sun_rays = smoothstep(28.0, 8.0, el as f32) * smoothstep(-5.0, 1.0, el as f32);

        let wind = cfg.scene.wind * WIND_CM_PER_SEC * real_seconds;
        // Sun direction in the viewer's frame. Facing the sun puts it behind the scene (z < 0).
        let d_az = ((sun.azimuth - space.view_azimuth + 540.0).rem_euclid(360.0) - 180.0).to_radians();
        let e = el.to_radians();
        let sun_dir = [(d_az.sin() * e.cos()) as f32, e.sin() as f32, (-d_az.cos() * e.cos()) as f32];
        let horizon = palette::sky_horizon(el);
        let zenith = palette::ramp(palette::SKY_ZENITH, el);
        let light = GroundLight {
            sun_dir,
            night: night,
            key: palette::ramp(palette::CLOUD_LIT, el),
            ambient: palette::ramp(palette::CLOUD_SHADE, el),
            haze: horizon,
            sky: Rgb::new((zenith.r + horizon.r) / 2.0, (zenith.g + horizon.g) / 2.0, (zenith.b + horizon.b) / 2.0),
            fog: 0.0,
            windows,
            wet: 0.0,
            snow: 0.0,
        };
        SkyFrame {
            sun: Body { x: sx, y: sy, visible: sun_vis },
            sun_elevation: el,
            moon: Body { x: mx, y: my, visible: moon_vis },
            moon_phase: moon.phase as f32,
            zenith: palette::ramp(palette::SKY_ZENITH, el),
            horizon: palette::sky_horizon(el),
            glow: palette::ramp(palette::SKY_GLOW, el),
            glow_strength: palette::ramp_scalar(palette::GLOW_STRENGTH, el),
            sun_color: palette::ramp(palette::SKY_GLOW, el.max(2.0) + 6.0),
            cloud_lit: palette::ramp(palette::CLOUD_LIT, el),
            cloud_shade: palette::ramp(palette::CLOUD_SHADE, el),
            star_alpha: smoothstep(-3.0, -12.0, el as f32),
            night,
            cloud_cover: WeatherState::CLEAR.cloud_cover,
            wind_offset: wind.rem_euclid(space.width as f64) as f32,
            deg_per_cm_v: space.deg_per_cm_v as f32,
            width: space.width,
            sun_rays,
            bloom: cfg.display.bloom.clamp(0.0, 2.0),
            fx: Fx::default(),
            audio: [0.0; 4],
            light,
        }
    }
}

impl SkyFrame {
    /// Sets the audio reaction (PLAN §6.2). Quiet or disabled = no reaction at all.
    pub fn apply_audio(&mut self, l: &AudioLevels, a: &crate::config::Audio) {
        if !a.enabled || !l.active {
            self.audio = [0.0; 4];
            return;
        }
        let s = a.sensitivity.max(0.0) as f32;
        let day = a.day_reaction.clamp(0.0, 1.0) as f32;
        let react = day + (1.0 - day) * smoothstep(0.2, 0.9, self.light.night);
        self.audio = [(l.low * s).min(1.5), (l.mid * s).min(1.5), (l.high * s).min(1.5), react];
    }

    /// Bends the clear-sky frame to the weather (PLAN §18.4). Clear weather is the identity.
    pub fn apply_weather(&mut self, w: &WeatherState, real_seconds: f64, view_azimuth: f64) {
        // `CLEAR` is the baseline: its cover (0.30) must leave the frame unchanged.
        let o = w.overcast();
        let fog = w.fog.clamp(0.0, 1.0);
        self.cloud_cover = w.cloud_cover;
        let grey = |c: Rgb, k: f32| {
            let l = c.luminance();
            c.lerp(Rgb::new(l, l, l), k)
        };
        let mute = (0.55 * o + 0.45 * fog).min(0.85);
        // Overcast: clouds lose their lit side and darken, rain makes them heavier.
        let heavy = if w.precip == Precip::None { 0.0 } else { 0.2 * w.intensity };
        self.cloud_lit = grey(self.cloud_lit, 0.5 * o).lerp(self.cloud_shade, 0.45 * o).scale(1.0 - 0.15 * heavy - 0.1 * fog);
        self.cloud_shade = grey(self.cloud_shade, 0.4 * o).scale(1.0 - 0.3 * heavy);
        // Sky: duller, and fog pulls the zenith down to the haze.
        self.horizon = grey(self.horizon, mute).scale(1.0 - 0.1 * o);
        self.zenith = grey(self.zenith, mute).lerp(self.horizon, 0.7 * fog).scale(1.0 - 0.18 * o);
        self.glow_strength *= 1.0 - 0.75 * o.max(fog);
        self.sun.visible *= 1.0 - 0.9 * o.max(fog);
        self.moon.visible *= 1.0 - 0.85 * o.max(fog);
        let veil = ((w.cloud_cover - WeatherState::CLEAR.cloud_cover) / 0.7).clamp(0.0, 1.0);
        self.star_alpha *= 1.0 - 0.95 * (veil * veil).max(fog);
        let l = &mut self.light;
        l.key = grey(l.key, 0.5 * o).scale(1.0 - 0.65 * o.max(0.5 * fog));
        l.ambient = grey(l.ambient, 0.4 * o).scale(1.0 + 0.15 * o);
        l.haze = self.horizon;
        l.sky = Rgb::new((self.zenith.r + self.horizon.r) / 2.0, (self.zenith.g + self.horizon.g) / 2.0, (self.zenith.b + self.horizon.b) / 2.0);
        l.fog = fog;
        l.wet = w.wet;
        l.snow = w.snow_cover;
        let rel = (w.wind_dir as f64 - view_azimuth).to_radians();
        self.fx = Fx {
            kind: match w.precip {
                Precip::None => 0,
                Precip::Rain => 1,
                Precip::Snow => 2,
            },
            intensity: w.intensity,
            // Wind from the viewer's left pushes the fall to the right.
            slant: if w.precip == Precip::None { 0.0 } else { 1.0 } * (-rel.sin() as f32) * (w.wind_kmh / 50.0).clamp(0.0, 0.6) * if w.precip == Precip::Snow { 1.5 } else { 1.0 },
            flash: if w.thunder { lightning(real_seconds) } else { 0.0 },
        };
        l.windows = l.windows.max(0.3 * o);
        self.sun_rays *= (1.0 - 0.7 * o) * (1.0 - fog);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene() -> Scene {
        Scene { horizon: 0.30, horizontal_fov: 120.0, view_azimuth: 180.0, ..Scene::default() }
    }

    fn mon(x: f32, y: f32) -> ([f32; 2], [f32; 2]) {
        ([x, y], [60.0, 34.0])
    }

    fn utc(t: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(t).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn single_monitor_horizon_and_width() {
        let s = SkySpace::new(&[mon(0.0, 0.0)], &scene(), SkyGap::Ignore);
        assert_eq!(s.monitors.len(), 1);
        assert!((s.width - 60.0).abs() < 1e-4);
        // horizon 30% up from the bottom: the top edge is 70% of 34 cm above it
        assert!((s.monitors[0].y_top - 23.8).abs() < 1e-3, "{:?}", s.monitors[0]);
    }

    #[test]
    fn ignore_removes_the_gap_and_physical_keeps_it() {
        let two = [mon(0.0, 0.0), mon(160.0, 0.0)];
        let i = SkySpace::new(&two, &scene(), SkyGap::Ignore);
        assert!((i.width - 120.0).abs() < 1e-3);
        assert!((i.monitors[1].x0 - 60.0).abs() < 1e-3, "right monitor starts where the left one ends");
        let p = SkySpace::new(&two, &scene(), SkyGap::Physical);
        assert!((p.width - 220.0).abs() < 1e-3);
        assert!((p.monitors[1].x0 - 160.0).abs() < 1e-3);
    }

    #[test]
    fn stacked_monitors_share_one_column_of_sky() {
        let s = SkySpace::new(&[mon(0.0, 0.0), mon(0.0, -35.6)], &scene(), SkyGap::Ignore);
        assert!((s.width - 60.0).abs() < 1e-3, "no horizontal gap to remove");
        // the upper monitor sits directly above the lower one: its bottom meets the lower top (plus bezel)
        let (bottom, top) = (s.monitors[0], s.monitors[1]);
        assert!((top.y_top - (bottom.y_top + 35.6)).abs() < 1e-3);
        assert_eq!(top.x0, bottom.x0);
    }

    #[test]
    fn projection_centres_the_view_azimuth_and_moves_east_to_west_left_to_right() {
        let s = SkySpace::new(&[mon(0.0, 0.0), mon(160.0, 0.0)], &scene(), SkyGap::Ignore);
        let (x, y) = s.project(180.0, 0.0);
        assert!((x - 60.0).abs() < 1e-3 && y.abs() < 1e-6);
        let (east, _) = s.project(120.0, 10.0);
        let (west, _) = s.project(240.0, 10.0);
        assert!(east < x && x < west, "facing south, the sun rises on the left");
        // the whole fov spans the whole width
        let (edge, _) = s.project(240.0, 0.0);
        assert!((edge - 120.0).abs() < 1e-3);
        // elevation grows upwards; the zenith is at the top edge of the horizon monitor
        let (_, top) = s.project(180.0, 90.0);
        assert!((top - s.monitors[0].y_top).abs() < 1e-3);
        let (_, mid) = s.project(180.0, 30.0);
        assert!(mid > 0.0 && mid < top);
    }

    #[test]
    fn azimuth_wraps_around_north() {
        let mut sc = scene();
        sc.view_azimuth = 350.0;
        let s = SkySpace::new(&[mon(0.0, 0.0)], &sc, SkyGap::Ignore);
        let (a, _) = s.project(5.0, 0.0);
        let (b, _) = s.project(340.0, 0.0);
        assert!(a > b, "5 degrees is east of 350, which is east of 340");
    }

    #[test]
    fn frame_follows_the_sun() {
        let cfg = Config::default();
        let space = SkySpace::new(&[mon(0.0, 0.0)], &cfg.scene, SkyGap::Ignore);
        let noon = SkyFrame::compute(&space, &cfg, utc("2026-12-05T03:23:00Z"), 0.0);
        let midnight = SkyFrame::compute(&space, &cfg, utc("2026-12-05T15:00:00Z"), 0.0);
        assert!(noon.sun_elevation > 25.0 && noon.night < 0.05 && noon.star_alpha == 0.0);
        assert!(noon.sun.visible > 0.99);
        assert!(midnight.night > 0.95 && midnight.star_alpha == 1.0 && midnight.sun.visible == 0.0);
        // winter noon sun is due south: it lands mid-sky and inside the picture
        assert!((noon.sun.x - space.width / 2.0).abs() < 4.0, "{noon:?}");
        assert!(noon.sun.y > 0.0 && noon.sun.y < space.monitors[0].y_top, "{noon:?}");
    }

    #[test]
    fn ground_light_direction_follows_the_sun() {
        let cfg = Config::default(); // looking south from Seoul
        let space = SkySpace::new(&[mon(0.0, 0.0)], &cfg.scene, SkyGap::Ignore);
        let at = |t: &str| SkyFrame::compute(&space, &cfg, utc(t), 0.0).light;
        let noon = at("2026-12-05T03:23:00Z");
        // Due south and 30 degrees up while we look south: in front, so behind the scene.
        assert!(noon.sun_dir[0].abs() < 0.1 && noon.sun_dir[1] > 0.4 && noon.sun_dir[2] < -0.6, "{noon:?}");
        let morning = at("2026-12-04T23:30:00Z"); // 08:30 KST, sun in the south-east = left
        let evening = at("2026-12-05T08:00:00Z"); // 17:00 KST, south-west = right
        assert!(morning.sun_dir[0] < -0.2, "{morning:?}");
        assert!(evening.sun_dir[0] > 0.2, "{evening:?}");
        let len = |d: [f32; 3]| (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        for l in [noon, morning, evening] {
            assert!((len(l.sun_dir) - 1.0).abs() < 1e-4);
        }
        // Facing north, the same sun is behind the viewer.
        let mut north = cfg.clone();
        north.scene.view_azimuth = 0.0;
        let nspace = SkySpace::new(&[mon(0.0, 0.0)], &north.scene, SkyGap::Ignore);
        let behind = SkyFrame::compute(&nspace, &north, utc("2026-12-05T03:23:00Z"), 0.0).light;
        assert!(behind.sun_dir[2] > 0.6, "{behind:?}");
    }

    #[test]
    fn clouds_drift_in_real_time_and_wrap() {
        let cfg = Config::default();
        let space = SkySpace::new(&[mon(0.0, 0.0)], &cfg.scene, SkyGap::Ignore);
        let t = utc("2026-12-05T03:00:00Z");
        let a = SkyFrame::compute(&space, &cfg, t, 0.0).wind_offset;
        let b = SkyFrame::compute(&space, &cfg, t, 10.0).wind_offset;
        assert!((b - a - 2.0).abs() < 1e-3, "0.20 cm/s");
        let c = SkyFrame::compute(&space, &cfg, t, 1.0e6).wind_offset;
        assert!((0.0..space.width).contains(&c));
        // virtual time does not move the clouds
        let later = SkyFrame::compute(&space, &cfg, utc("2026-12-05T09:00:00Z"), 0.0).wind_offset;
        assert_eq!(a, later);
    }

    #[test]
    fn sky_gap_parses() {
        assert_eq!(SkyGap::parse("ignore"), Some(SkyGap::Ignore));
        assert_eq!(SkyGap::parse(" Physical "), Some(SkyGap::Physical));
        assert_eq!(SkyGap::parse("x"), None);
    }

    #[test]
    fn clear_weather_changes_nothing_and_bad_weather_darkens() {
        let cfg = Config::default();
        let space = SkySpace::new(&[mon(0.0, 0.0)], &scene(), SkyGap::Ignore);
        let t = utc("2026-12-05T03:00:00Z");
        let base = SkyFrame::compute(&space, &cfg, t, 0.0);
        let mut f = base.clone();
        f.apply_weather(&WeatherState::CLEAR, 0.0, 180.0);
        assert_eq!(f, base);
        let mut storm = base.clone();
        storm.apply_weather(&WeatherState::preset("storm").unwrap(), 0.0, 180.0);
        assert!(storm.light.key.luminance() < base.light.key.luminance() * 0.6, "light dims");
        assert!(storm.sun.visible < base.sun.visible * 0.3, "sun hidden by cloud");
        assert!(storm.cloud_cover > 0.95);
        let mut fog = base.clone();
        fog.apply_weather(&WeatherState::preset("fog").unwrap(), 0.0, 180.0);
        assert!(fog.light.fog > 0.8 && base.light.fog == 0.0);
    }

    #[test]
    fn windows_light_at_dusk_and_thin_out_late() {
        let cfg = Config::default(); // Seoul
        let space = SkySpace::new(&[mon(0.0, 0.0)], &scene(), SkyGap::Ignore);
        let at = |t: &str| SkyFrame::compute(&space, &cfg, utc(t), 0.0);
        // Times are UTC; Seoul is UTC+9 (solar time about +8.5).
        let noon = at("2026-12-10T03:00:00Z").light.windows;
        let dusk = at("2026-12-10T10:30:00Z").light.windows; // 19:30 local
        let late = at("2026-12-10T17:30:00Z").light.windows; // 02:30 local
        assert_eq!(noon, 0.0);
        assert!(dusk > 0.9, "{dusk}");
        assert!(late < dusk * 0.6 && late > 0.2, "{late}");
        // Rays only with a low sun.
        assert!(at("2026-12-10T08:00:00Z").sun_rays > 0.5, "17:00 local, sun just above the horizon");
        assert_eq!(at("2026-12-10T03:00:00Z").sun_rays, 0.0);
    }

    #[test]
    fn precipitation_and_lightning() {
        let cfg = Config::default();
        let space = SkySpace::new(&[mon(0.0, 0.0)], &scene(), SkyGap::Ignore);
        let base = SkyFrame::compute(&space, &cfg, utc("2026-12-05T03:00:00Z"), 0.0);
        let mut rain = base.clone();
        rain.apply_weather(&WeatherState::preset("rain").unwrap(), 0.0, 180.0);
        assert_eq!(rain.fx.kind, 1);
        assert!(rain.light.wet > 0.5 && rain.light.snow == 0.0);
        let mut snow = base.clone();
        snow.apply_weather(&WeatherState::preset("snow").unwrap(), 0.0, 180.0);
        assert_eq!(snow.fx.kind, 2);
        assert!(snow.light.snow > 0.5 && snow.light.wet == 0.0);
        assert_eq!(base.fx.kind, 0);
        // Wind from the left (east, 90 deg, viewer facing south) leans the fall to the right.
        let mut w = WeatherState::preset("rain").unwrap();
        (w.wind_dir, w.wind_kmh) = (90.0, 30.0);
        let mut r = base.clone();
        r.apply_weather(&w, 0.0, 180.0);
        assert!(r.fx.slant > 0.2, "{}", r.fx.slant);
        // Lightning: only storms, brief, repeatable, and it does happen.
        let flashes: Vec<f32> = (0..4000).map(|i| lightning(i as f64 * 0.05)).collect();
        assert!(flashes.iter().all(|f| (0.0..=1.0).contains(f)));
        let on = flashes.iter().filter(|f| **f > 0.3).count();
        assert!((20..1200).contains(&on), "{on} bright samples in 200 s");
        assert_eq!(lightning(123.4), lightning(123.4));
        let mut calm = base.clone();
        calm.apply_weather(&WeatherState::preset("rain").unwrap(), 5.0, 180.0);
        assert_eq!(calm.fx.flash, 0.0, "plain rain has no lightning");
    }

    #[test]
    fn audio_reaction_is_stronger_at_night_and_off_when_quiet() {
        let cfg = Config::default();
        let space = SkySpace::new(&[mon(0.0, 0.0)], &scene(), SkyGap::Ignore);
        let day = SkyFrame::compute(&space, &cfg, utc("2026-12-10T03:00:00Z"), 0.0);
        let night = SkyFrame::compute(&space, &cfg, utc("2026-12-10T14:00:00Z"), 0.0);
        let loud = AudioLevels { low: 0.9, mid: 0.5, high: 0.2, active: true };
        let (mut d, mut n) = (day.clone(), night.clone());
        d.apply_audio(&loud, &cfg.audio);
        n.apply_audio(&loud, &cfg.audio);
        assert!((d.audio[3] - cfg.audio.day_reaction as f32).abs() < 1e-5, "{:?}", d.audio);
        assert!(n.audio[3] > 0.99 && n.audio[0] == 0.9);
        n.apply_audio(&AudioLevels { active: false, ..loud }, &cfg.audio);
        assert_eq!(n.audio, [0.0; 4]);
        let off = hillview_off();
        n.apply_audio(&loud, &off);
        assert_eq!(n.audio, [0.0; 4]);
    }

    fn hillview_off() -> crate::config::Audio {
        crate::config::Audio { enabled: false, ..Default::default() }
    }
}
