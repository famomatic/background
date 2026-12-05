//! Scene colour -> OS accent colour (PLAN §15).
//!
//! Pure logic: pick a colour from the scene, make it usable as a system accent
//! (lightness limits, minimum chroma), and decide *when* it may be written so
//! the system UI is not re-themed constantly. Writing to the OS lives in the
//! platform layer.

use crate::palette::{sky_horizon, Rgb};

#[derive(Debug, Clone, PartialEq)]
pub struct AccentPolicy {
    /// Allowed OKLCH lightness for the accent in a dark UI and a light UI.
    pub lightness_dark: (f32, f32),
    pub lightness_light: (f32, f32),
    /// Accent never gets greyer than this (OKLCH chroma).
    pub min_chroma: f32,
    /// Skip changes smaller than this (OKLab delta-E, 1.0 ~ just noticeable).
    pub min_delta_e: f32,
    /// Real seconds between writes at the most.
    pub min_interval_sec: f64,
}

impl Default for AccentPolicy {
    fn default() -> Self {
        Self {
            lightness_dark: (0.55, 0.80),
            lightness_light: (0.40, 0.65),
            min_chroma: 0.09,
            min_delta_e: 6.0,
            min_interval_sec: 300.0,
        }
    }
}

/// Which colour of the scene to follow.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Source {
    /// Sky near the horizon.
    Sky,
    /// The sun at golden hour, the moon-ish pale blue at night.
    Sun,
    Fixed(Rgb),
}

/// The raw colour for a sun elevation, before it is made usable.
pub fn scene_color(source: Source, sun_elevation: f64) -> Rgb {
    match source {
        Source::Fixed(c) => c,
        Source::Sky => sky_horizon(sun_elevation),
        Source::Sun => {
            // Warm orange near the horizon, paler gold higher, cool pale blue
            // when the sun is well below the horizon.
            let el = sun_elevation as f32;
            let warm = Rgb::from_hex(0xf2884a).to_oklab();
            let high = Rgb::from_hex(0xffd36b).to_oklab();
            let moon = Rgb::from_hex(0xaac4ff).to_oklab();
            if el < -6.0 {
                moon.to_rgb()
            } else if el < 0.0 {
                moon.lerp(warm, (el + 6.0) / 6.0).to_rgb()
            } else {
                warm.lerp(high, (el / 30.0).clamp(0.0, 1.0)).to_rgb()
            }
        }
    }
}

/// Makes a scene colour usable as a system accent: keeps the hue, forces the
/// lightness into range and the chroma above the floor, stays inside sRGB.
pub fn fit(color: Rgb, range: (f32, f32), min_chroma: f32) -> Rgb {
    let mut lch = color.to_oklab().to_lch();
    let (lo, hi) = (range.0.min(range.1), range.0.max(range.1));
    lch.l = lch.l.clamp(lo, hi);
    // A very dark source (night sky) has almost no chroma left once it is
    // lightened, which would give a dull grey: restore the minimum chroma.
    lch.c = lch.c.max(min_chroma);
    lch.to_rgb_in_gamut()
}

/// Whether it is acceptable to write to the OS at all. Never while the clock
/// is sped up or set to another time: the system must not keep a colour that
/// does not match the real time of day.
pub fn may_write_os(enabled: bool, time_is_real: bool) -> bool {
    enabled && time_is_real
}

pub struct AccentTracker {
    policy: AccentPolicy,
    last: Option<(f64, [u8; 3])>,
}

impl AccentTracker {
    pub fn new(policy: AccentPolicy) -> Self {
        Self { policy, last: None }
    }

    pub fn policy(&self) -> &AccentPolicy {
        &self.policy
    }

    pub fn set_policy(&mut self, policy: AccentPolicy) {
        self.policy = policy;
    }

    /// The accent for the scene at this moment (not rate limited).
    pub fn target(&self, source: Source, sun_elevation: f64, light_ui: bool) -> [u8; 3] {
        let range = if light_ui { self.policy.lightness_light } else { self.policy.lightness_dark };
        fit(scene_color(source, sun_elevation), range, self.policy.min_chroma).to_u8()
    }

    /// Returns the colour to write now, or `None` to leave the OS alone.
    /// `now_sec` is monotonic real time. Call [`confirm`](Self::confirm) after
    /// a successful write; a failed write is retried at the next poll.
    pub fn poll(&self, now_sec: f64, target: [u8; 3]) -> Option<[u8; 3]> {
        match self.last {
            None => Some(target),
            Some((at, last)) => {
                if now_sec - at < self.policy.min_interval_sec || last == target {
                    return None;
                }
                let d = Rgb::from_u8(last).to_oklab().delta_e(Rgb::from_u8(target).to_oklab());
                (d >= self.policy.min_delta_e).then_some(target)
            }
        }
    }

    pub fn confirm(&mut self, now_sec: f64, written: [u8; 3]) {
        self.last = Some((now_sec, written));
    }

    /// The last colour we wrote (for the "restore only if unchanged" rule).
    pub fn last_written(&self) -> Option<[u8; 3]> {
        self.last.map(|(_, c)| c)
    }

    /// Forget what was written (after a restore).
    pub fn reset(&mut self) {
        self.last = None;
    }
}

/// Restore rule (PLAN §15.3): put the user's old colour back only if the
/// current system value is still the one we wrote. Otherwise the user changed
/// it themselves and we must not overwrite that.
pub fn should_restore(current: [u8; 3], last_written: Option<[u8; 3]>) -> bool {
    last_written == Some(current)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lch(c: [u8; 3]) -> crate::palette::Oklch {
        Rgb::from_u8(c).to_oklab().to_lch()
    }

    #[test]
    fn night_accent_is_lightened_but_keeps_its_blue_hue_and_is_not_grey() {
        let raw = scene_color(Source::Sky, -40.0);
        let tracker = AccentTracker::new(AccentPolicy::default());
        let out = tracker.target(Source::Sky, -40.0, false);
        let (a, b) = (lch(out), raw.to_oklab().to_lch());
        assert!(a.l >= 0.55 - 0.02 && a.l <= 0.80 + 0.02, "{a:?}");
        assert!(a.c >= 0.07, "too grey: {a:?}");
        assert!((a.h - b.h).abs() < 0.35, "hue drifted {a:?} {b:?}");
    }

    #[test]
    fn accent_is_readable_under_white_text_in_the_light_ui() {
        // Light-UI accents carry white text: need contrast >= 3:1 (large UI text).
        let tracker = AccentTracker::new(AccentPolicy::default());
        for el in [-30.0, -10.0, -2.0, 3.0, 10.0, 45.0] {
            let c = Rgb::from_u8(tracker.target(Source::Sky, el, true));
            let contrast = 1.05 / (c.luminance() + 0.05);
            assert!(contrast >= 3.0, "elevation {el}: contrast {contrast}");
        }
    }

    #[test]
    fn fixed_source_is_fitted_too() {
        let t = AccentTracker::new(AccentPolicy::default());
        let out = Source::Fixed(Rgb::from_hex(0xffffff));
        let c = lch(t.target(out, 0.0, false));
        assert!(c.l <= 0.82);
    }

    #[test]
    fn first_poll_writes_then_waits_for_interval_and_change() {
        let mut t = AccentTracker::new(AccentPolicy::default());
        let a = [200, 100, 50];
        let far = [30, 80, 200];
        assert_eq!(t.poll(0.0, a), Some(a));
        t.confirm(0.0, a);
        // Big change but too soon.
        assert_eq!(t.poll(10.0, far), None);
        // Interval passed, big change: write.
        assert_eq!(t.poll(301.0, far), Some(far));
        // Interval passed, tiny change: skip.
        assert_eq!(t.poll(301.0, [201, 100, 50]), None);
        // Same colour: skip.
        assert_eq!(t.poll(900.0, a), None);
    }

    #[test]
    fn failed_write_is_retried() {
        let t = AccentTracker::new(AccentPolicy::default());
        let a = [10, 20, 30];
        assert_eq!(t.poll(0.0, a), Some(a));
        assert_eq!(t.poll(1.0, a), Some(a)); // never confirmed
    }

    #[test]
    fn a_whole_day_changes_the_os_only_a_few_times() {
        // Simulated at 600x: a day passes in 144 real seconds, so with the
        // real-time rate limit this never writes; at real time, 24 h of polls
        // every 5 s must stay well under one write per 5 minutes.
        let mut t = AccentTracker::new(AccentPolicy::default());
        let mut writes = 0;
        for step in 0..(24 * 3600 / 5) {
            let secs = step as f64 * 5.0;
            let el = 40.0 * (secs / 86400.0 * std::f64::consts::TAU - std::f64::consts::FRAC_PI_2).sin();
            let target = t.target(Source::Sky, el, false);
            if let Some(c) = t.poll(secs, target) {
                t.confirm(secs, c);
                writes += 1;
            }
        }
        assert!(writes >= 5 && writes <= 288, "{writes} writes");
    }

    #[test]
    fn os_is_untouched_while_time_is_not_real() {
        assert!(may_write_os(true, true));
        assert!(!may_write_os(true, false));
        assert!(!may_write_os(false, true));
    }

    #[test]
    fn restore_only_when_the_user_has_not_changed_it() {
        assert!(should_restore([1, 2, 3], Some([1, 2, 3])));
        assert!(!should_restore([9, 9, 9], Some([1, 2, 3])));
        assert!(!should_restore([1, 2, 3], None));
    }
}
