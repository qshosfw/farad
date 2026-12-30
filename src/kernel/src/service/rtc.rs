//! Microkernel Real-Time Clock, Gregorian Calendar & Multi-Source Time Sync Service.
//!
//! Hardware-agnostic, zero-allocation timekeeping designed to span both:
//! - **VBAT-backed targets** (e.g. Quansheng UV-K10 Pro with `32.768 kHz` LSE crystal +
//!   backup cell + `ATGM336H` GNSS), where hardware RTC persists across power-off; and
//! - **Power-cut targets** (e.g. Quansheng UV-K1 / UV-K5v3 whose rotary power switch
//!   disconnects VDD/VBAT), where time runs cleanly from monotonic `uptime_ms` and can
//!   be synced at runtime via RigWire, GNSS, or manual entry.

/// Minimum plausible Unix timestamp (`2025-01-01 00:00:00 UTC`) used to distinguish a
/// valid VBAT-retained hardware RTC from a freshly reset counter (`0`).
pub const MIN_VALID_UNIX: u32 = 1_735_689_600;

/// Default session fallback epoch (`2026-01-01 00:00:00 UTC`) when no time source has synced.
pub const DEFAULT_FALLBACK_UNIX: u32 = 1_767_225_600;

/// Authoritative source that last synchronized [`KernelClock`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum TimeSource {
    /// No external/manual sync yet; clock advances from boot uptime relative to fallback epoch.
    Unsynced = 0,
    /// Manually set by the user in the Clock app or Settings.
    Manual = 1,
    /// Seeded from VBAT-retained hardware RTC (`32.768 kHz` LSE on UV-K10 Pro).
    HardwareRtc = 2,
    /// Synchronized from a connected host via RigWire (`OP_CORE_TIME_SYNC`).
    RigWire = 3,
    /// Synchronized from GNSS NMEA/UBX (`$GPRMC`/`$GNRMC` UTC fix).
    Gnss = 4,
}

/// Compact 8-byte Gregorian civil date/time (local or UTC).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct CivilDateTime {
    pub year: u16,
    pub month: u8,   // 1..=12
    pub day: u8,     // 1..=31
    pub hour: u8,    // 0..=23
    pub min: u8,     // 0..=59
    pub sec: u8,     // 0..=59
    pub weekday: u8, // 0 = Sun .. 6 = Sat
}

impl CivilDateTime {
    /// Packs the 7-byte wire format used by `Op::SysQuery(RTC_GET)`:
    /// `[year_lo, year_hi, month, day, hour, min, sec]`.
    #[inline]
    pub const fn to_abi_bytes(&self) -> [u8; 7] {
        [
            (self.year & 0xFF) as u8,
            (self.year >> 8) as u8,
            self.month,
            self.day,
            self.hour,
            self.min,
            self.sec,
        ]
    }
}

/// Exact Gregorian leap-year rule (`year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)`).
#[inline]
pub const fn is_leap_year(year: u16) -> bool {
    (year % 4 == 0) && ((year % 100 != 0) || (year % 400 == 0))
}

static MONTH_DAYS: [u8; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];

/// Number of calendar days in `month` (`1..=12`) of `year`.
#[inline]
pub const fn days_in_month(year: u16, month: u8) -> u8 {
    if month < 1 || month > 12 {
        return 30;
    }
    let base = MONTH_DAYS[(month - 1) as usize];
    if month == 2 && is_leap_year(year) {
        base + 1
    } else {
        base
    }
}

#[inline(always)]
const fn is_unix_leap(year: u16) -> bool {
    (year & 3) == 0 && year != 2100
}

#[inline(always)]
const fn unix_dim(year: u16, month: u8) -> u8 {
    let base = MONTH_DAYS[(month - 1) as usize];
    if month == 2 && is_unix_leap(year) {
        29
    } else {
        base
    }
}

/// Converts a Gregorian `(year, month, day)` to signed days since `1970-01-01`
/// (Howard Hinnant's O(1) civil-to-days algorithm).
pub const fn days_from_civil(year: i32, month: u8, day: u8) -> i32 {
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u32;
    let m = month as u32;
    let d = day as u32;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i32) - 719_468
}

/// Converts days since `1970-01-01` to Gregorian `(year, month, day)`.
pub const fn civil_from_days(z: i32) -> (u16, u8, u8) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i32) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let yr = y + if m <= 2 { 1 } else { 0 };
    (yr as u16, m as u8, d as u8)
}

/// Day of week (`0 = Sun .. 6 = Sat`) for any Gregorian date.
#[inline]
pub const fn weekday_of(year: u16, month: u8, day: u8) -> u8 {
    // 1970-01-01 was a Thursday (4).
    let d = days_from_civil(year as i32, month, day);
    ((d + 4).rem_euclid(7)) as u8
}

/// Converts a 32-bit Unix UTC timestamp (`1970..2106`) plus timezone offset in minutes
/// (`-720..=840`) into a [`CivilDateTime`].
pub const fn unix_to_civil(unix_secs: u32, tz_offset_min: i16) -> CivilDateTime {
    let tz_secs = (tz_offset_min as i32) * 60;
    let local = if tz_secs >= 0 {
        unix_secs.saturating_add(tz_secs as u32)
    } else {
        unix_secs.saturating_sub((-tz_secs) as u32)
    };
    let days = local / 86_400;
    let rem = local % 86_400;
    let hour = (rem / 3600) as u8;
    let rem_m = rem % 3600;
    let min = (rem_m / 60) as u8;
    let sec = (rem_m % 60) as u8;
    let weekday = ((days + 4) % 7) as u8;

    let mut year = 1970u16;
    let mut d = days;
    loop {
        let diy = 365 + is_unix_leap(year) as u32;
        if d < diy {
            break;
        }
        d -= diy;
        year += 1;
    }
    let mut month = 1u8;
    loop {
        let dim = unix_dim(year, month) as u32;
        if d < dim {
            break;
        }
        d -= dim;
        month += 1;
    }
    CivilDateTime {
        year,
        month,
        day: (d as u8) + 1,
        hour,
        min,
        sec,
        weekday,
    }
}

/// Converts a local [`CivilDateTime`] and timezone offset in minutes into a Unix UTC timestamp.
pub const fn civil_to_unix(dt: &CivilDateTime, tz_offset_min: i16) -> Option<u32> {
    if dt.year < 1970
        || dt.year > 2105
        || dt.month < 1
        || dt.month > 12
        || dt.day < 1
        || dt.day > unix_dim(dt.year, dt.month)
        || dt.hour > 23
        || dt.min > 59
        || dt.sec > 59
    {
        return None;
    }
    let mut days = 0u32;
    let mut y = 1970u16;
    while y < dt.year {
        days += 365 + is_unix_leap(y) as u32;
        y += 1;
    }
    let mut m = 1u8;
    while m < dt.month {
        days += unix_dim(dt.year, m) as u32;
        m += 1;
    }
    days += (dt.day - 1) as u32;
    let local_secs =
        days * 86_400 + (dt.hour as u32) * 3600 + (dt.min as u32) * 60 + (dt.sec as u32);
    let tz_secs = (tz_offset_min as i32) * 60;
    if tz_secs >= 0 {
        local_secs.checked_sub(tz_secs as u32)
    } else {
        local_secs.checked_add((-tz_secs) as u32)
    }
}

/// Parses two ASCII digits (`b'0'..=b'9'`) into `0..=99`.
#[inline]
const fn parse_2d(b: &[u8], off: usize) -> Option<u8> {
    if off + 2 > b.len() {
        return None;
    }
    let a = b[off];
    let c = b[off + 1];
    if a < b'0' || a > b'9' || c < b'0' || c > b'9' {
        return None;
    }
    Some((a - b'0') * 10 + (c - b'0'))
}

/// Zero-allocation NMEA `$GPRMC`/`$GNRMC` UTC time (`hhmmss[.sss]`) + date (`ddmmyy`) parser.
///
/// Maps two-digit NMEA years `00..=99` to `2000..=2099` and returns Unix UTC seconds.
pub const fn parse_nmea_rmc_utc(hhmmss: &[u8], ddmmyy: &[u8]) -> Option<u32> {
    let (Some(hour), Some(min), Some(sec)) = (
        parse_2d(hhmmss, 0),
        parse_2d(hhmmss, 2),
        parse_2d(hhmmss, 4),
    ) else {
        return None;
    };
    let (Some(day), Some(month), Some(yy)) = (
        parse_2d(ddmmyy, 0),
        parse_2d(ddmmyy, 2),
        parse_2d(ddmmyy, 4),
    ) else {
        return None;
    };
    let dt = CivilDateTime {
        year: 2000 + yy as u16,
        month,
        day,
        hour,
        min,
        sec,
        weekday: 0,
    };
    civil_to_unix(&dt, 0)
}

/// Maximum accepted oscillator drift compensation (`±52_428 / 2^20` ≈ `±5.0%`).
const MAX_DRIFT_P20: i32 = 52_428;

/// Compact 16-byte microkernel wall-clock state anchored to monotonic `uptime_ms`,
/// with power-of-two (`1 / 2^20`) signed oscillator drift compensation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KernelClock {
    base_unix: u32,
    base_uptime_ms: u32,
    drift_p20: i32,
    tz_offset_min: i16,
    source: TimeSource,
    vbat_backed: bool,
}

impl KernelClock {
    /// Creates an unsynced clock anchored to [`DEFAULT_FALLBACK_UNIX`].
    pub const fn new(vbat_backed: bool) -> Self {
        Self {
            base_unix: DEFAULT_FALLBACK_UNIX,
            base_uptime_ms: 0,
            drift_p20: 0,
            tz_offset_min: 0,
            source: TimeSource::Unsynced,
            vbat_backed,
        }
    }

    /// Seeds the clock at boot from a VBAT-backed hardware RTC counter (Unix UTC seconds).
    /// Returns `true` if the counter held a plausible timestamp (`>= MIN_VALID_UNIX`).
    pub fn seed_from_vbat_rtc(&mut self, hw_unix_secs: u32, uptime_ms: u32) -> bool {
        if !self.vbat_backed || hw_unix_secs < MIN_VALID_UNIX {
            return false;
        }
        self.base_unix = hw_unix_secs;
        self.base_uptime_ms = uptime_ms;
        self.source = TimeSource::HardwareRtc;
        true
    }

    /// Re-anchors `(base_unix, base_uptime_ms)` against the VBAT hardware RTC after `PWR Stop`
    /// without downgrading a higher-authority sync source (`Gnss`, `RigWire`, `Manual`).
    pub fn reanchor_from_hw(&mut self, hw_unix_secs: u32, uptime_ms: u32) -> bool {
        if !self.vbat_backed || hw_unix_secs < MIN_VALID_UNIX {
            return false;
        }
        self.base_unix = hw_unix_secs;
        self.base_uptime_ms = uptime_ms;
        if self.source == TimeSource::Unsynced {
            self.source = TimeSource::HardwareRtc;
        }
        true
    }

    /// Synchronizes the clock from `source`.
    ///
    /// When two authoritative syncs (`RigWire` or `Gnss`) arrive at least 5 minutes apart
    /// with a plausible residual drift (`<= ±5%`), automatically learns and compensates the
    /// oscillator's `drift_p20` using pure 32-bit integer arithmetic.
    ///
    /// Returns `true` when accepted AND the board has a VBAT-backed hardware RTC that
    /// should be updated with `unix_secs`.
    pub fn sync(&mut self, unix_secs: u32, uptime_ms: u32, source: TimeSource) -> bool {
        if source == TimeSource::Unsynced {
            return false;
        }
        // Manual override is always honored; automatic sources require equal or higher authority.
        if source != TimeSource::Manual && source < self.source {
            return false;
        }
        if matches!(self.source, TimeSource::RigWire | TimeSource::Gnss)
            && matches!(source, TimeSource::RigWire | TimeSource::Gnss)
        {
            let elapsed_ms = uptime_ms.wrapping_sub(self.base_uptime_ms);
            if (300_000..=2_000_000_000).contains(&elapsed_ms) && unix_secs > self.base_unix {
                let raw_s = utils::math::div1000_u32(elapsed_ms) as i32;
                let actual_s = unix_secs.wrapping_sub(self.base_unix) as i32;
                let err_s = actual_s.saturating_sub(raw_s);
                if raw_s >= 300 && err_s.unsigned_abs() * 20 <= raw_s as u32 {
                    let measured = if err_s.unsigned_abs() <= 2_000 {
                        (err_s << 20) / raw_s
                    } else {
                        ((err_s << 14) / raw_s) << 6
                    }
                    .clamp(-MAX_DRIFT_P20, MAX_DRIFT_P20);
                    self.drift_p20 = if self.drift_p20 == 0 {
                        measured
                    } else {
                        (self.drift_p20 + measured) >> 1
                    };
                }
            }
        }
        self.base_unix = unix_secs;
        self.base_uptime_ms = uptime_ms;
        self.source = source;
        self.vbat_backed
    }

    /// Sets signed oscillator drift compensation in parts-per-million (`±50_000` ppm).
    #[inline]
    pub fn set_drift_ppm(&mut self, ppm: i32) {
        let clamped = ppm.clamp(-50_000, 50_000);
        // Convert ppm (1e-6) to parts-per-2^20 (`1_048_576 / 1_000_000 ≈ 1074 / 1024`).
        self.drift_p20 = ((clamped * 1_074) >> 10).clamp(-MAX_DRIFT_P20, MAX_DRIFT_P20);
    }

    /// Active signed oscillator drift compensation in parts-per-$2^{20}$ (`1 unit ≈ 0.954 ppm`).
    #[inline]
    pub const fn drift_p20(&self) -> i32 {
        self.drift_p20
    }

    /// Sets local timezone offset in minutes (clamped to UTC-12:00 .. UTC+14:00).
    #[inline]
    pub fn set_tz_offset_min(&mut self, offset_min: i16) {
        self.tz_offset_min = offset_min.clamp(-720, 840);
    }

    #[inline]
    pub const fn tz_offset_min(&self) -> i16 {
        self.tz_offset_min
    }

    #[inline]
    pub const fn source(&self) -> TimeSource {
        self.source
    }

    #[inline]
    pub const fn is_vbat_backed(&self) -> bool {
        self.vbat_backed
    }

    /// Current elapsed milliseconds since `base_uptime_ms` adjusted by `drift_p20`.
    /// Uses pure 32-bit split multiplication (`|drift_p20| <= 52_428` guarantees zero overflow).
    #[inline]
    const fn adjusted_elapsed_ms(&self, uptime_ms: u32) -> u32 {
        let elapsed_ms = uptime_ms.wrapping_sub(self.base_uptime_ms);
        if self.drift_p20 == 0 {
            return elapsed_ms;
        }
        let d = self.drift_p20.unsigned_abs();
        let p_hi = (elapsed_ms >> 16) * d;
        let p_lo = (elapsed_ms & 0xFFFF) * d;
        let mag = (p_hi >> 4) + ((((p_hi & 0xF) << 16) + p_lo) >> 20);
        if self.drift_p20 >= 0 {
            elapsed_ms.saturating_add(mag)
        } else {
            elapsed_ms.saturating_sub(mag)
        }
    }

    /// Current Unix UTC seconds derived from drift-compensated monotonic `uptime_ms`.
    #[inline]
    pub const fn now_unix(&self, uptime_ms: u32) -> u32 {
        self.base_unix.wrapping_add(utils::math::div1000_u32(
            self.adjusted_elapsed_ms(uptime_ms),
        ))
    }

    /// Current sub-second milliseconds (`0..=999`).
    #[inline]
    pub const fn subsec_ms(&self, uptime_ms: u32) -> u16 {
        let ms = self.adjusted_elapsed_ms(uptime_ms);
        (ms - utils::math::div1000_u32(ms) * 1000) as u16
    }

    /// Current local Gregorian civil date/time.
    #[inline]
    pub const fn now_civil(&self, uptime_ms: u32) -> CivilDateTime {
        unix_to_civil(self.now_unix(uptime_ms), self.tz_offset_min)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leap_year_and_month_lengths() {
        assert!(is_leap_year(2000));
        assert!(is_leap_year(2024));
        assert!(!is_leap_year(2026));
        assert!(!is_leap_year(2100));
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(days_in_month(2026, 12), 31);
    }

    #[test]
    fn unix_civil_roundtrip_and_weekday() {
        // 2026-12-07 01:30:45 UTC = Monday (1)
        let dt = CivilDateTime {
            year: 2026,
            month: 12,
            day: 7,
            hour: 1,
            min: 30,
            sec: 45,
            weekday: 1,
        };
        let ts = civil_to_unix(&dt, 0).unwrap();
        let back = unix_to_civil(ts, 0);
        assert_eq!(back, dt);
        assert_eq!(weekday_of(2026, 12, 7), 1);

        // Leap day 2024-02-29 23:59:59 UTC = Thursday (4)
        let leap = CivilDateTime {
            year: 2024,
            month: 2,
            day: 29,
            hour: 23,
            min: 59,
            sec: 59,
            weekday: 4,
        };
        let lts = civil_to_unix(&leap, 0).unwrap();
        assert_eq!(unix_to_civil(lts, 0), leap);
        let next = unix_to_civil(lts + 1, 0);
        assert_eq!(
            (next.year, next.month, next.day, next.weekday),
            (2024, 3, 1, 5)
        );
    }

    #[test]
    fn timezone_offsets_shift_date_cleanly() {
        // 2026-12-07 23:30:00 UTC -> UTC+1 is 2026-12-08 00:30:00 (Tuesday)
        let utc = CivilDateTime {
            year: 2026,
            month: 12,
            day: 7,
            hour: 23,
            min: 30,
            sec: 0,
            weekday: 1,
        };
        let ts = civil_to_unix(&utc, 0).unwrap();
        let cet = unix_to_civil(ts, 60);
        assert_eq!(
            (cet.year, cet.month, cet.day, cet.hour, cet.min, cet.weekday),
            (2026, 12, 8, 0, 30, 2)
        );
        // Round-trip back from CET
        assert_eq!(civil_to_unix(&cet, 60), Some(ts));
    }

    #[test]
    fn nmea_rmc_parser_decodes_gnss_utc() {
        let ts = parse_nmea_rmc_utc(b"123519.00", b"071226").unwrap();
        let dt = unix_to_civil(ts, 0);
        assert_eq!(
            (dt.year, dt.month, dt.day, dt.hour, dt.min, dt.sec),
            (2026, 12, 7, 12, 35, 19)
        );
        assert!(parse_nmea_rmc_utc(b"999999", b"071226").is_none());
    }

    #[test]
    fn vbat_vs_non_vbat_clock_lifecycle() {
        // Non-VBAT (UV-K1 / K5v3): ignores stale/empty hardware seed, syncs via RigWire/Manual
        let mut k1 = KernelClock::new(false);
        assert!(!k1.seed_from_vbat_rtc(1_796_601_600, 100));
        assert_eq!(k1.source(), TimeSource::Unsynced);
        assert!(!k1.sync(1_796_601_600, 5_000, TimeSource::RigWire));
        assert_eq!(k1.source(), TimeSource::RigWire);
        assert_eq!(k1.now_unix(10_500), 1_796_601_605);
        assert_eq!(k1.subsec_ms(10_500), 500);

        // VBAT-backed (UV-K10 Pro): rejects 0 counter, accepts retained epoch, requests HW write on GNSS sync
        let mut k10 = KernelClock::new(true);
        assert!(!k10.seed_from_vbat_rtc(0, 0));
        assert!(k10.seed_from_vbat_rtc(1_796_601_600, 100));
        assert_eq!(k10.source(), TimeSource::HardwareRtc);
        // GNSS outranks HardwareRtc and signals caller to persist to VBAT RTC
        assert!(k10.sync(1_796_601_700, 2_000, TimeSource::Gnss));
        assert_eq!(k10.source(), TimeSource::Gnss);
        // RigWire cannot downgrade GNSS automatically
        assert!(!k10.sync(1_796_601_650, 3_000, TimeSource::RigWire));
        assert_eq!(k10.source(), TimeSource::Gnss);
        // Manual user override is always honored
        assert!(k10.sync(1_796_601_800, 4_000, TimeSource::Manual));
        assert_eq!(k10.source(), TimeSource::Manual);
    }

    #[test]
    fn reanchor_from_hw_preserves_sync_source_across_stop_wake() {
        let mut k10 = KernelClock::new(true);
        assert!(k10.sync(1_796_601_600, 1_000, TimeSource::Gnss));
        assert_eq!(k10.source(), TimeSource::Gnss);
        // Waking from PWR Stop 3600s later while uptime_ms froze at 1_000:
        assert!(k10.reanchor_from_hw(1_796_605_200, 1_000));
        assert_eq!(k10.source(), TimeSource::Gnss);
        assert_eq!(k10.now_unix(1_000), 1_796_605_200);
        assert_eq!(k10.now_unix(6_000), 1_796_605_205);
    }

    #[test]
    fn auto_drift_learning_eliminates_18s_per_hour_oscillator_error() {
        let mut clk = KernelClock::new(false);
        let t0 = 1_796_601_600u32;
        // Initial RigWire sync at uptime = 10_000 ms
        clk.sync(t0, 10_000, TimeSource::RigWire);
        assert_eq!(clk.drift_p20(), 0);

        // Simulate an HSI oscillator running 0.5% slow (18s/hour behind):
        // after 3600 real seconds, uptime_ms only advanced 3_582_000 ms.
        clk.sync(t0 + 3_600, 10_000 + 3_582_000, TimeSource::RigWire);
        assert!(clk.drift_p20() > 4_800 && clk.drift_p20() < 5_600);

        // Over the next hour (3_582_000 slow uptime_ms), clock must read within <= 1s of 3600s
        let after_1h = clk.now_unix(10_000 + 3_582_000 + 3_582_000);
        assert!((after_1h as i64 - (t0 + 7_200) as i64).abs() <= 1);

        // Over 24 hours (85_968_000 slow uptime_ms), clock must stay within <= 2s of 86_400s
        let after_24h = clk.now_unix(10_000 + 3_582_000 + 85_968_000);
        assert!((after_24h as i64 - (t0 + 3_600 + 86_400) as i64).abs() <= 2);

        // Large jump (e.g. +1 day in 10 minutes) must NOT corrupt learned drift_p20
        let prev_drift = clk.drift_p20();
        clk.sync(
            t0 + 90_000,
            10_000 + 3_582_000 + 600_000,
            TimeSource::RigWire,
        );
        assert_eq!(clk.drift_p20(), prev_drift);
    }

    #[test]
    fn monkey_test_rtc_drift_wraparound_and_calendar_bounds() {
        let mut clk = KernelClock::new(false);
        let mut up_ms: u32 = u32::MAX - 25_000;
        let mut unix: u32 = 1_709_164_790; // 2024-02-28 23:59:50 UTC (leap year!)
        clk.sync(unix, up_ms, TimeSource::RigWire);

        let mut rng: u32 = 0xC10C_4001;
        let mut next_u32 = || -> u32 {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            rng
        };

        for _step in 0..2500usize {
            let r = next_u32();
            let dt_ms = ((r & 0x3FFF) + 1) as u32;
            up_ms = up_ms.wrapping_add(dt_ms);
            let tz_min = ((((r >> 16) % 1560) as i32) - 720) as i16; // -12h .. +14h
            clk.set_tz_offset_min(tz_min);
            let now = clk.now_unix(up_ms);
            let dt = clk.now_civil(up_ms);
            assert!((1..=12).contains(&dt.month), "bad month {}", dt.month);
            assert!((1..=31).contains(&dt.day), "bad day {}", dt.day);
            assert!(dt.hour < 24 && dt.min < 60 && dt.sec < 60);
            assert!(dt.weekday < 7);

            if (r & 0x7F) == 0 {
                unix = now.saturating_add(((r >> 24) % 5) as u32);
                clk.sync(unix, up_ms, TimeSource::RigWire);
            }
        }
    }
}
