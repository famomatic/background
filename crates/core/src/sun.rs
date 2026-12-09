//! Sun position from the NOAA simplified equations (PLAN §5). Offline.
//! Geometric elevation (no refraction correction).

use chrono::{DateTime, Datelike, Timelike, Utc};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SunPos {
    /// Degrees above the horizon (negative below).
    pub elevation: f64,
    /// Degrees clockwise from north (0 = N, 90 = E, 180 = S).
    pub azimuth: f64,
}

/// Time-of-day bands by sun elevation (PLAN §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Night,
    Astronomical,
    Nautical,
    Civil,
    Golden,
    Day,
}

impl Phase {
    pub fn from_elevation(el: f64) -> Phase {
        match el {
            e if e < -18.0 => Phase::Night,
            e if e < -12.0 => Phase::Astronomical,
            e if e < -6.0 => Phase::Nautical,
            e if e < 0.0 => Phase::Civil,
            e if e < 6.0 => Phase::Golden,
            _ => Phase::Day,
        }
    }
}

/// `lat` north positive, `lon` east positive, both in degrees.
pub fn sun_position(t: DateTime<Utc>, lat: f64, lon: f64) -> SunPos {
    let unix = t.timestamp() as f64 + t.timestamp_subsec_nanos() as f64 * 1e-9;
    let jd = unix / 86400.0 + 2440587.5;
    let jc = (jd - 2451545.0) / 36525.0;

    let l0 = (280.46646 + jc * (36000.76983 + jc * 0.0003032)).rem_euclid(360.0);
    let m = 357.52911 + jc * (35999.05029 - 0.0001537 * jc);
    let e = 0.016708634 - jc * (0.000042037 + 0.0000001267 * jc);
    let mr = m.to_radians();
    let center = mr.sin() * (1.914602 - jc * (0.004817 + 0.000014 * jc))
        + (2.0 * mr).sin() * (0.019993 - 0.000101 * jc)
        + (3.0 * mr).sin() * 0.000289;
    let true_long = l0 + center;
    let omega = (125.04 - 1934.136 * jc).to_radians();
    let app_long = (true_long - 0.00569 - 0.00478 * omega.sin()).to_radians();
    let mean_obliq = 23.0 + (26.0 + (21.448 - jc * (46.815 + jc * (0.00059 - jc * 0.001813))) / 60.0) / 60.0;
    let obliq = (mean_obliq + 0.00256 * omega.cos()).to_radians();
    let decl = (obliq.sin() * app_long.sin()).asin();

    let y = (obliq / 2.0).tan().powi(2);
    let l0r = l0.to_radians();
    let eq_time = 4.0
        * (y * (2.0 * l0r).sin() - 2.0 * e * mr.sin() + 4.0 * e * y * mr.sin() * (2.0 * l0r).cos()
            - 0.5 * y * y * (4.0 * l0r).sin()
            - 1.25 * e * e * (2.0 * mr).sin())
        .to_degrees();

    let minutes = t.hour() as f64 * 60.0 + t.minute() as f64 + t.second() as f64 / 60.0
        + t.nanosecond() as f64 / 6.0e10;
    let _ = t.day(); // date is carried by `jd`
    let tst = (minutes + eq_time + 4.0 * lon).rem_euclid(1440.0);
    let hour_angle = tst / 4.0 - 180.0;
    let ha = hour_angle.to_radians();
    let latr = lat.to_radians();

    let cos_zen = (latr.sin() * decl.sin() + latr.cos() * decl.cos() * ha.cos()).clamp(-1.0, 1.0);
    let zen = cos_zen.acos();
    let elevation = 90.0 - zen.to_degrees();

    let denom = latr.cos() * zen.sin();
    let azimuth = if denom.abs() < 1e-9 {
        // Sun at the zenith, or the observer at a pole.
        if lat >= 0.0 { 180.0 } else { 0.0 }
    } else {
        let c = ((latr.sin() * cos_zen - decl.sin()) / denom).clamp(-1.0, 1.0);
        let a = c.acos().to_degrees();
        if hour_angle > 0.0 { (a + 180.0).rem_euclid(360.0) } else { (540.0 - a).rem_euclid(360.0) }
    };
    SunPos { elevation, azimuth }
}

/// Sunrise and sunset (sun centre at -0.833 degrees) within the 24 hours from `day_start`.
/// `None` for a missing event (polar day or night).
pub fn sun_events(day_start: DateTime<Utc>, lat: f64, lon: f64) -> (Option<DateTime<Utc>>, Option<DateTime<Utc>>) {
    const H: f64 = -0.833;
    let el = |m: f64| sun_position(day_start + chrono::Duration::milliseconds((m * 60_000.0) as i64), lat, lon).elevation - H;
    let (mut rise, mut set) = (None, None);
    let mut prev = el(0.0);
    for k in 1..=288 {
        let (m0, m1) = ((k - 1) as f64 * 5.0, k as f64 * 5.0);
        let cur = el(m1);
        if prev <= 0.0 && cur > 0.0 || prev > 0.0 && cur <= 0.0 {
            let (mut lo, mut hi) = (m0, m1);
            for _ in 0..24 {
                let mid = (lo + hi) / 2.0;
                if (el(mid) > 0.0) == (cur > 0.0) { hi = mid } else { lo = mid }
            }
            let t = day_start + chrono::Duration::milliseconds((hi * 60_000.0) as i64);
            if cur > 0.0 { rise.get_or_insert(t); } else { set.get_or_insert(t); }
        }
        prev = cur;
    }
    (rise, set)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    fn utc(t: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(t).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn june_solstice_noon_on_the_equator() {
        let p = sun_position(utc("2026-06-21T12:00:00Z"), 0.0, 0.0);
        assert!((p.elevation - 66.56).abs() < 1.0, "{p:?}");
    }

    #[test]
    fn seoul_winter_noon_is_low_and_due_south() {
        let (lat, lon) = (37.5665, 126.978);
        let start = utc("2026-12-05T02:00:00Z");
        let best = (0..360)
            .map(|i| {
                let t = start + Duration::minutes(i);
                (t, sun_position(t, lat, lon))
            })
            .max_by(|a, b| a.1.elevation.total_cmp(&b.1.elevation))
            .unwrap();
        // 90 - 37.57 - 22.4 (declination on 5 Dec) ≈ 30°
        assert!((best.1.elevation - 30.0).abs() < 0.7, "{:?}", best.1);
        assert!((best.1.azimuth - 180.0).abs() < 1.5, "{:?}", best.1);
        // Solar noon in Seoul is about 12:23 local, i.e. about 03:23 UTC.
        let minutes = best.0.hour() * 60 + best.0.minute();
        assert!((3 * 60 + 15..=3 * 60 + 32).contains(&minutes), "{}", best.0);
    }

    #[test]
    fn sun_rises_in_the_east_and_sets_in_the_west() {
        let (lat, lon) = (37.5665, 126.978);
        let morning = sun_position(utc("2026-12-04T23:30:00Z"), lat, lon); // 08:30 KST
        let evening = sun_position(utc("2026-12-05T08:00:00Z"), lat, lon); // 17:00 KST
        assert!(morning.elevation > 0.0 && morning.azimuth > 90.0 && morning.azimuth < 150.0, "{morning:?}");
        assert!(evening.elevation > -5.0 && evening.azimuth > 210.0 && evening.azimuth < 260.0, "{evening:?}");
    }

    #[test]
    fn midnight_sun_is_below_the_horizon_in_seoul() {
        let p = sun_position(utc("2026-12-05T15:00:00Z"), 37.5665, 126.978); // 00:00 KST
        assert!(p.elevation < -18.0, "{p:?}");
        assert_eq!(Phase::from_elevation(p.elevation), Phase::Night);
    }

    #[test]
    fn phases_follow_the_table() {
        use Phase::*;
        let cases = [(-30.0, Night), (-15.0, Astronomical), (-8.0, Nautical), (-3.0, Civil), (2.0, Golden), (30.0, Day)];
        for (el, ph) in cases {
            assert_eq!(Phase::from_elevation(el), ph, "{el}");
        }
    }

    #[test]
    fn no_nan_at_the_poles() {
        for lat in [90.0, -90.0] {
            let p = sun_position(utc("2026-12-05T12:00:00Z"), lat, 0.0);
            assert!(p.elevation.is_finite() && p.azimuth.is_finite());
        }
    }

    #[test]
    fn sun_events_seoul_winter_and_summer() {
        use chrono::TimeZone;
        // Seoul 2026-12-10: sunrise about 07:36 KST, sunset about 17:15 KST. Day starts 00:00 KST = 15:00 UTC.
        let d = Utc.with_ymd_and_hms(2026, 12, 9, 15, 0, 0).unwrap();
        let (r, s) = sun_events(d, 37.5665, 126.9780);
        let (r, s) = (r.unwrap(), s.unwrap());
        let kst = |t: DateTime<Utc>| (t + chrono::Duration::hours(9)).hour() * 60 + (t + chrono::Duration::hours(9)).minute();
        assert!((kst(r) as i32 - (7 * 60 + 36)).abs() <= 6, "sunrise {r}");
        assert!((kst(s) as i32 - (17 * 60 + 15)).abs() <= 6, "sunset {s}");
        // Summer days are longer.
        let d = Utc.with_ymd_and_hms(2026, 6, 20, 15, 0, 0).unwrap();
        let (r2, s2) = sun_events(d, 37.5665, 126.9780);
        assert!(s2.unwrap() - r2.unwrap() > s - r + chrono::Duration::hours(3));
    }

    #[test]
    fn polar_night_has_no_events() {
        use chrono::TimeZone;
        let d = Utc.with_ymd_and_hms(2026, 12, 21, 0, 0, 0).unwrap();
        assert_eq!(sun_events(d, 80.0, 0.0), (None, None));
    }
}
