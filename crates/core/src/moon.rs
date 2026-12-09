//! Low-precision Moon position and phase (Meeus, "Astronomical Algorithms" ch. 47,
//! main terms only). Good to roughly half a degree, which is plenty for a wallpaper.
//! Parallax is ignored.

use chrono::{DateTime, Utc};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MoonPos {
    /// Degrees above the horizon.
    pub elevation: f64,
    /// Degrees clockwise from north.
    pub azimuth: f64,
    /// 0 = new, 0.25 = first quarter, 0.5 = full, 0.75 = last quarter.
    pub phase: f64,
    /// Lit fraction of the disc, 0..1.
    pub illumination: f64,
}

fn julian_centuries(t: DateTime<Utc>) -> (f64, f64) {
    let unix = t.timestamp() as f64 + t.timestamp_subsec_nanos() as f64 * 1e-9;
    let jd = unix / 86400.0 + 2440587.5;
    (jd, (jd - 2451545.0) / 36525.0)
}

/// Ecliptic longitude of the Sun in degrees (low precision).
fn sun_longitude(jc: f64) -> f64 {
    let l0 = 280.46646 + 36000.76983 * jc;
    let m = (357.52911 + 35999.05029 * jc).to_radians();
    (l0 + 1.914602 * m.sin() + 0.019993 * (2.0 * m).sin()).rem_euclid(360.0)
}

pub fn moon_position(t: DateTime<Utc>, lat: f64, lon: f64) -> MoonPos {
    let (jd, jc) = julian_centuries(t);
    let r = |deg: f64| deg.to_radians();
    let lp = 218.3164477 + 481267.88123421 * jc;
    let d = r(297.8501921 + 445267.1114034 * jc);
    let m = r(357.5291092 + 35999.0502909 * jc);
    let mp = r(134.9633964 + 477198.8675055 * jc);
    let f = r(93.2720950 + 483202.0175233 * jc);

    let ecl_lon = (lp
        + 6.288774 * mp.sin()
        + 1.274027 * (2.0 * d - mp).sin()
        + 0.658314 * (2.0 * d).sin()
        + 0.213618 * (2.0 * mp).sin()
        - 0.185116 * m.sin()
        - 0.114332 * (2.0 * f).sin()
        + 0.058793 * (2.0 * d - 2.0 * mp).sin()
        + 0.057066 * (2.0 * d - m - mp).sin()
        + 0.053322 * (2.0 * d + mp).sin()
        + 0.045758 * (2.0 * d - m).sin())
    .rem_euclid(360.0);
    let ecl_lat = 5.128122 * f.sin()
        + 0.280602 * (mp + f).sin()
        + 0.277693 * (mp - f).sin()
        + 0.173237 * (2.0 * d - f).sin();

    // Ecliptic -> equatorial.
    let eps = r(23.439291 - 0.0130042 * jc);
    let (lam, bet) = (r(ecl_lon), r(ecl_lat));
    let ra = (lam.sin() * eps.cos() - bet.tan() * eps.sin()).atan2(lam.cos());
    let dec = (bet.sin() * eps.cos() + bet.cos() * eps.sin() * lam.sin()).asin();

    // Hour angle from sidereal time.
    let gmst = (280.46061837 + 360.98564736629 * (jd - 2451545.0)).rem_euclid(360.0);
    let ha = r(gmst + lon) - ra;
    let latr = r(lat);
    let sin_alt = latr.sin() * dec.sin() + latr.cos() * dec.cos() * ha.cos();
    let elevation = sin_alt.clamp(-1.0, 1.0).asin().to_degrees();
    // Azimuth measured from the south, westwards; shift to north-based clockwise.
    let az_south = ha.sin().atan2(ha.cos() * latr.sin() - dec.tan() * latr.cos());
    let azimuth = (az_south.to_degrees() + 180.0).rem_euclid(360.0);

    let elong = r((ecl_lon - sun_longitude(jc)).rem_euclid(360.0));
    MoonPos {
        elevation,
        azimuth,
        phase: elong.to_degrees() / 360.0,
        illumination: (1.0 - elong.cos()) / 2.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(t: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(t).unwrap().with_timezone(&Utc)
    }

    const SEOUL: (f64, f64) = (37.5665, 126.978);

    #[test]
    fn new_moon_on_9_december_2026() {
        // Meeus ch. 49 gives a mean new moon at JD 2461383.78 (2026-12-09 06:48 UTC); the true
        // one is within about 14 hours of it, i.e. within 0.02 of a cycle.
        let p = moon_position(utc("2026-12-09T06:48:00Z"), SEOUL.0, SEOUL.1);
        let off = p.phase.min(1.0 - p.phase);
        assert!(off < 0.02, "{p:?}");
        assert!(p.illumination < 0.01);
    }

    #[test]
    fn full_moon_on_24_december_2026() {
        // Mean full moon: 14.765 days after the mean new moon, 2026-12-24 about 01:28 UTC.
        let p = moon_position(utc("2026-12-24T01:28:00Z"), SEOUL.0, SEOUL.1);
        assert!((p.phase - 0.5).abs() < 0.02, "{p:?}");
        assert!(p.illumination > 0.99);
    }

    #[test]
    fn phase_advances_through_the_month_and_wraps() {
        let mut prev = moon_position(utc("2026-12-01T00:00:00Z"), SEOUL.0, SEOUL.1).phase;
        let mut wraps = 0;
        for day in 1..=30 {
            let t = utc("2026-12-01T00:00:00Z") + chrono::Duration::days(day);
            let p = moon_position(t, SEOUL.0, SEOUL.1).phase;
            if p < prev {
                wraps += 1;
            } else {
                assert!(p - prev < 0.1, "day {day}: {prev} -> {p}");
            }
            prev = p;
        }
        assert_eq!(wraps, 1);
    }

    #[test]
    fn winter_full_moon_is_high_at_midnight_in_seoul() {
        // 00:30 KST on the night of the full moon, the Moon is near its yearly high.
        let p = moon_position(utc("2026-12-23T15:30:00Z"), SEOUL.0, SEOUL.1);
        assert!(p.elevation > 55.0 && p.elevation < 85.0, "{p:?}");
        assert!((p.azimuth - 180.0).abs() < 45.0, "{p:?}");
    }

    #[test]
    fn full_moon_is_opposite_the_sun() {
        // At full moon the Moon rises at sunset: just after sunset it is low in the east.
        let p = moon_position(utc("2026-12-24T08:30:00Z"), SEOUL.0, SEOUL.1); // 17:30 KST
        assert!(p.azimuth > 40.0 && p.azimuth < 100.0, "{p:?}");
        assert!(p.elevation > -3.0 && p.elevation < 15.0, "{p:?}");
    }
}
