//! The single source of time (PLAN §17).
//!
//! Everything that depends on "now" (sun, sky, windows, accent colour) reads a
//! [`TimeSource`]. It supports a time scale (speed-up, pause, reverse), a start
//! time, and a configurable time zone. Changing the scale or setting the time
//! re-anchors at the current virtual time, so the clock never jumps.

use chrono::{DateTime, FixedOffset, Local, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;
use std::time::{Duration, Instant};

/// A wall clock plus a monotonic clock. Injectable so tests are deterministic.
pub trait Clock {
    fn now_utc(&self) -> DateTime<Utc>;
    /// Monotonic time since an arbitrary fixed origin.
    fn mono(&self) -> Duration;
}

pub struct SystemClock {
    origin: Instant,
}

impl SystemClock {
    pub fn new() -> Self {
        Self { origin: Instant::now() }
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SystemClock {
    fn now_utc(&self) -> DateTime<Utc> {
        Utc::now()
    }
    fn mono(&self) -> Duration {
        self.origin.elapsed()
    }
}

/// The time zone used for display and for interpreting a start time.
/// It never changes where the sun is (that depends on the UTC instant and the
/// location only).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Zone {
    System,
    Named(Tz),
    Fixed(FixedOffset),
}

impl Zone {
    /// `"system"`, an IANA name (`"Asia/Seoul"`) or a fixed offset (`"+09:00"`).
    pub fn parse(text: &str) -> Result<Zone, String> {
        let t = text.trim();
        if t.is_empty() || t.eq_ignore_ascii_case("system") {
            return Ok(Zone::System);
        }
        if t.starts_with('+') || t.starts_with('-') {
            return parse_offset(t).map(Zone::Fixed);
        }
        t.parse::<Tz>()
            .map(Zone::Named)
            .map_err(|_| format!("unknown time zone `{t}`"))
    }

    pub fn to_local(&self, utc: DateTime<Utc>) -> DateTime<FixedOffset> {
        match self {
            Zone::System => utc.with_timezone(&Local).fixed_offset(),
            Zone::Named(tz) => utc.with_timezone(tz).fixed_offset(),
            Zone::Fixed(off) => utc.with_timezone(off),
        }
    }

    /// Reads `2026-12-05T17:20:00` in this zone, or an RFC 3339 time with its
    /// own offset (which wins over the zone).
    pub fn parse_instant(&self, text: &str) -> Result<DateTime<Utc>, String> {
        let t = text.trim();
        if let Ok(dt) = DateTime::parse_from_rfc3339(t) {
            return Ok(dt.with_timezone(&Utc));
        }
        let naive = NaiveDateTime::parse_from_str(t, "%Y-%m-%dT%H:%M:%S")
            .or_else(|_| NaiveDateTime::parse_from_str(t, "%Y-%m-%d %H:%M:%S"))
            .or_else(|_| NaiveDateTime::parse_from_str(t, "%Y-%m-%dT%H:%M"))
            .map_err(|_| format!("cannot read time `{t}`"))?;
        let local = match self {
            Zone::System => Local.from_local_datetime(&naive).earliest().map(|d| d.with_timezone(&Utc)),
            Zone::Named(tz) => tz.from_local_datetime(&naive).earliest().map(|d| d.with_timezone(&Utc)),
            Zone::Fixed(off) => off.from_local_datetime(&naive).earliest().map(|d| d.with_timezone(&Utc)),
        };
        local.ok_or_else(|| format!("`{t}` does not exist in this time zone"))
    }
}

fn parse_offset(t: &str) -> Result<FixedOffset, String> {
    let sign = if t.starts_with('-') { -1 } else { 1 };
    let body = &t[1..];
    let (h, m) = match body.split_once(':') {
        Some((h, m)) => (h, m),
        None if body.len() == 4 => (&body[..2], &body[2..]),
        None => (body, "0"),
    };
    let h: i32 = h.parse().map_err(|_| format!("bad offset `{t}`"))?;
    let m: i32 = m.parse().map_err(|_| format!("bad offset `{t}`"))?;
    if !(0..24).contains(&h) || !(0..60).contains(&m) {
        return Err(format!("bad offset `{t}`"));
    }
    FixedOffset::east_opt(sign * (h * 3600 + m * 60)).ok_or_else(|| format!("bad offset `{t}`"))
}

pub struct TimeSource<C: Clock = SystemClock> {
    clock: C,
    zone: Zone,
    scale: f64,
    /// `true` while the time simply follows the system clock (scale 1, no
    /// start time). Follows sleep/resume and clock corrections.
    live: bool,
    anchor_mono: Duration,
    anchor_virtual: DateTime<Utc>,
}

impl<C: Clock> TimeSource<C> {
    pub fn new(clock: C, zone: Zone, scale: f64, start: Option<DateTime<Utc>>) -> Self {
        let scale = sanitize(scale);
        let live = start.is_none() && scale == 1.0;
        let anchor_virtual = start.unwrap_or_else(|| clock.now_utc());
        let anchor_mono = clock.mono();
        Self { clock, zone, scale, live, anchor_mono, anchor_virtual }
    }

    /// The current virtual instant.
    pub fn now(&self) -> DateTime<Utc> {
        if self.live {
            return self.clock.now_utc();
        }
        let real = self.clock.mono().saturating_sub(self.anchor_mono).as_secs_f64();
        let micros = (real * self.scale * 1e6).round();
        // Keep within chrono's range rather than panic on absurd values.
        let micros = micros.clamp(-1.0e17, 1.0e17) as i64;
        self.anchor_virtual
            .checked_add_signed(chrono::Duration::microseconds(micros))
            .unwrap_or(self.anchor_virtual)
    }

    pub fn now_local(&self) -> DateTime<FixedOffset> {
        self.zone.to_local(self.now())
    }

    pub fn scale(&self) -> f64 {
        self.scale
    }

    pub fn zone(&self) -> Zone {
        self.zone
    }

    pub fn set_zone(&mut self, zone: Zone) {
        self.zone = zone;
    }

    /// Changes the speed. The current virtual time is kept (no jump).
    pub fn set_scale(&mut self, scale: f64) {
        let now = self.now();
        self.scale = sanitize(scale);
        self.reanchor(now);
        // A live clock stays live only if the speed is still 1.
        self.live = self.live && self.scale == 1.0;
    }

    /// Jumps to an instant and keeps running at the current scale.
    pub fn set_time(&mut self, t: DateTime<Utc>) {
        self.live = false;
        self.reanchor(t);
    }

    /// Back to the real time at normal speed.
    pub fn follow_system(&mut self) {
        self.scale = 1.0;
        self.live = true;
        let now = self.clock.now_utc();
        self.reanchor(now);
    }

    /// `true` when the virtual time is the real time. The OS accent colour is
    /// only written in this case (PLAN §15.2).
    pub fn is_real_time(&self) -> bool {
        self.live
    }

    fn reanchor(&mut self, at: DateTime<Utc>) {
        self.anchor_mono = self.clock.mono();
        self.anchor_virtual = at;
    }
}

fn sanitize(scale: f64) -> f64 {
    if scale.is_finite() {
        scale.clamp(-1.0e6, 1.0e6)
    } else {
        1.0
    }
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::cell::Cell;

    pub struct FakeClock {
        pub wall: Cell<DateTime<Utc>>,
        pub mono: Cell<Duration>,
    }

    impl FakeClock {
        pub fn at(t: &str) -> Self {
            Self {
                wall: Cell::new(DateTime::parse_from_rfc3339(t).unwrap().with_timezone(&Utc)),
                mono: Cell::new(Duration::ZERO),
            }
        }
        /// Real time passes: both clocks move.
        pub fn advance(&self, secs: u64) {
            self.mono.set(self.mono.get() + Duration::from_secs(secs));
            self.wall.set(self.wall.get() + chrono::Duration::seconds(secs as i64));
        }
    }

    impl Clock for &FakeClock {
        fn now_utc(&self) -> DateTime<Utc> {
            self.wall.get()
        }
        fn mono(&self) -> Duration {
            self.mono.get()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::FakeClock;
    use super::*;

    fn utc(t: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(t).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn live_follows_the_system_clock() {
        let c = FakeClock::at("2026-12-05T00:00:00Z");
        let t = TimeSource::new(&c, Zone::System, 1.0, None);
        assert!(t.is_real_time());
        c.advance(60);
        assert_eq!(t.now(), utc("2026-12-05T00:01:00Z"));
    }

    #[test]
    fn scale_speeds_up_from_the_start_time() {
        let c = FakeClock::at("2026-12-05T00:00:00Z");
        let t = TimeSource::new(&c, Zone::System, 600.0, Some(utc("2026-12-05T17:00:00Z")));
        assert!(!t.is_real_time());
        c.advance(6); // 6 s * 600 = 1 h
        assert_eq!(t.now(), utc("2026-12-05T18:00:00Z"));
    }

    #[test]
    fn same_start_and_scale_give_the_same_sequence() {
        let seq = || {
            let c = FakeClock::at("2030-01-01T00:00:00Z");
            let t = TimeSource::new(&c, Zone::System, 120.0, Some(utc("2026-06-01T00:00:00Z")));
            (0..5).map(|_| { c.advance(10); t.now() }).collect::<Vec<_>>()
        };
        assert_eq!(seq(), seq());
    }

    #[test]
    fn changing_scale_does_not_jump() {
        let c = FakeClock::at("2026-12-05T00:00:00Z");
        let mut t = TimeSource::new(&c, Zone::System, 60.0, Some(utc("2026-12-05T06:00:00Z")));
        c.advance(60); // +1 h
        let before = t.now();
        assert_eq!(before, utc("2026-12-05T07:00:00Z"));
        t.set_scale(3600.0);
        assert_eq!(t.now(), before);
        c.advance(1);
        assert_eq!(t.now(), utc("2026-12-05T08:00:00Z"));
    }

    #[test]
    fn live_clock_leaves_live_when_scaled_and_returns_on_request() {
        let c = FakeClock::at("2026-12-05T00:00:00Z");
        let mut t = TimeSource::new(&c, Zone::System, 1.0, None);
        t.set_scale(10.0);
        assert!(!t.is_real_time());
        c.advance(10);
        assert_eq!(t.now(), utc("2026-12-05T00:01:40Z"));
        t.follow_system();
        assert!(t.is_real_time());
        assert_eq!(t.now(), c.wall.get());
    }

    #[test]
    fn zero_pauses_and_negative_reverses() {
        let c = FakeClock::at("2026-12-05T00:00:00Z");
        let mut t = TimeSource::new(&c, Zone::System, 0.0, Some(utc("2026-12-05T12:00:00Z")));
        c.advance(100);
        assert_eq!(t.now(), utc("2026-12-05T12:00:00Z"));
        t.set_scale(-60.0);
        c.advance(60);
        assert_eq!(t.now(), utc("2026-12-05T11:00:00Z"));
    }

    #[test]
    fn nonsense_scale_is_replaced() {
        let c = FakeClock::at("2026-12-05T00:00:00Z");
        let t = TimeSource::new(&c, Zone::System, f64::NAN, None);
        assert_eq!(t.scale(), 1.0);
    }

    #[test]
    fn zones_parse_and_convert() {
        assert_eq!(Zone::parse("system").unwrap(), Zone::System);
        assert_eq!(Zone::parse("").unwrap(), Zone::System);
        let seoul = Zone::parse("Asia/Seoul").unwrap();
        assert_eq!(seoul.to_local(utc("2026-12-05T00:00:00Z")).to_rfc3339(), "2026-12-05T09:00:00+09:00");
        let fixed = Zone::parse("-03:30").unwrap();
        assert_eq!(fixed.to_local(utc("2026-12-05T00:00:00Z")).to_rfc3339(), "2026-12-04T20:30:00-03:30");
        assert!(Zone::parse("Mars/Olympus").is_err());
        assert!(Zone::parse("+25:00").is_err());
    }

    #[test]
    fn start_time_is_read_in_the_configured_zone() {
        let seoul = Zone::parse("Asia/Seoul").unwrap();
        assert_eq!(seoul.parse_instant("2026-12-05T17:20:00").unwrap(), utc("2026-12-05T08:20:00Z"));
        // An explicit offset wins over the zone.
        assert_eq!(seoul.parse_instant("2026-12-05T17:20:00+00:00").unwrap(), utc("2026-12-05T17:20:00Z"));
        assert!(seoul.parse_instant("yesterday").is_err());
    }

    #[test]
    fn a_time_that_does_not_exist_is_an_error() {
        let ny = Zone::parse("America/New_York").unwrap();
        // 2026-03-08 02:30 is skipped by the spring-forward change.
        assert!(ny.parse_instant("2026-03-08T02:30:00").is_err());
    }
}
