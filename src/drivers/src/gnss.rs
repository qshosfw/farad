//! Fixed-Point NMEA 0183 GNSS Parser & `ATGM336H-5N31` / `AT6558` Configuration Commands.
//!
//! Zero-float `#![no_std]` driver consuming raw serial bytes from any transport
//! (muxed `USART1` via `BL1551B` on UV-K10 Pro, external serial jack, or future companion bridges).
//!
//! Shares the canonical 32-byte [`GnssFix`] and [`GnssConstellation`] types from
//! `kern_platform_traits::coproc` so kernel, drivers, and `.mod` daemons stay 100% aligned
//! with zero duplicate structs and zero Flash overhead on boards without `feature = "gnss"`.

pub use kern_platform_traits::coproc::{GnssConstellation, GnssFix};

/// Verified CASIC `$PCAS` commands for the `ATGM336H-5N31` (`AT6558` / `AT6668`, `9600` default baud).
///
/// # Flash-Safety Invariant (`$PCAS00` Never Emitted Automatically)
/// Hardware testing (`uvk10-gps-fix`) confirmed that `ATGM336H` retains its active constellation
/// mode across short power cycles via `V_BACK`. Never send `$PCAS00` (save to module flash)
/// during normal operation or diagnostics, and always restore [`casic::MODE_GPS_BDS`] on
/// diagnostic exit so the receiver is never stranded in a single-constellation test mode.
pub mod casic {
    /// Switch baud rate to 115200 bps (`$PCAS01,5*19\r\n`).
    pub const BAUD_115200: &[u8] = b"$PCAS01,5*19\r\n";
    /// Set 1 Hz fix rate (`$PCAS02,1000*2E\r\n`).
    pub const RATE_1HZ: &[u8] = b"$PCAS02,1000*2E\r\n";
    /// Set 5 Hz fix rate (`$PCAS02,200*1D\r\n`).
    pub const RATE_5HZ: &[u8] = b"$PCAS02,200*1D\r\n";
    /// Set 10 Hz max fix rate (`$PCAS02,100*1E\r\n`).
    pub const RATE_10HZ: &[u8] = b"$PCAS02,100*1E\r\n";
    /// Minimal GGA+RMC-only output to keep UART bandwidth low (`$PCAS03,1,0,0,0,1,0,0,0*02\r\n`).
    pub const SENTENCES_GGA_RMC: &[u8] = b"$PCAS03,1,0,0,0,1,0,0,0*02\r\n";
    /// OEM K10 Pro sentence mask observed at `0x08019174` (`$PCAS03,1,1,1,0,1,1,1,1*03\r\n`).
    pub const SENTENCES_OEM_K10PRO: &[u8] = b"$PCAS03,1,1,1,0,1,1,1,1*03\r\n";
    /// GPS + BeiDou default constellation mode (`$PCAS04,3*1A\r\n`).
    pub const MODE_GPS_BDS: &[u8] = b"$PCAS04,3*1A\r\n";
    /// GPS + BeiDou + GLONASS mode (`$PCAS04,7*1E\r\n`; hardware-proven on `AT6558-5N-31`).
    pub const MODE_GPS_BDS_GLO: &[u8] = b"$PCAS04,7*1E\r\n";
    /// GLONASS-only diagnostic mode (`$PCAS04,4*1D\r\n`; restore [`MODE_GPS_BDS`] on exit!).
    pub const MODE_GLO_ONLY: &[u8] = b"$PCAS04,4*1D\r\n";
    /// GPS + BeiDou + GLONASS + Galileo (`$PCAS04,F*6F\r\n`; `ATGM336H-6N` / `AT6668` only).
    pub const MODE_GPS_BDS_GLO_GAL: &[u8] = b"$PCAS04,F*6F\r\n";
    /// Enable SBAS corrections for PRNs 120–135 (`$PCAS15,4,FFFF*31\r\n`, requires FW >= V5.2).
    pub const SBAS_120_135: &[u8] = b"$PCAS15,4,FFFF*31\r\n";
    /// Enable SBAS corrections for PRNs 120–138 including EGNOS 136 (`$PCAS15,4,7FFFF*06\r\n`).
    pub const SBAS_120_138: &[u8] = b"$PCAS15,4,7FFFF*06\r\n";
    /// Enable QZSS reception (`$PCAS15,5,1F*47\r\n`, Asia-Oceania).
    pub const QZSS_ENABLE: &[u8] = b"$PCAS15,5,1F*47\r\n";
    /// Query firmware version (`$PCAS06,0*1B\r\n` -> `$GPTXT,...,SW=...`).
    pub const QUERY_FW: &[u8] = b"$PCAS06,0*1B\r\n";
    /// Query chip identity (`$PCAS06,1*1A\r\n` -> `$GPTXT,...,IC=AT6558-...`).
    pub const QUERY_CHIP: &[u8] = b"$PCAS06,1*1A\r\n";
    /// Query active constellation mode (`$PCAS06,2*19\r\n` -> `$GPTXT,...,MO=GBR`).
    pub const QUERY_MODE: &[u8] = b"$PCAS06,2*19\r\n";
    /// Volatile cold start (`$PCAS10,2*1E\r\n`).
    pub const COLD_START: &[u8] = b"$PCAS10,2*1E\r\n";
}

/// Incremental `#![no_std]` fixed-point NMEA 0183 parser (`$G*RMC`, `$G*GGA`, and `$G*GSV` C/N0).
pub struct NmeaParser {
    line: [u8; 96],
    len: usize,
    in_sentence: bool,
    pub fix: GnssFix,
}

impl NmeaParser {
    pub const fn new() -> Self {
        Self {
            line: [0u8; 96],
            len: 0,
            in_sentence: false,
            fix: GnssFix {
                lat_e7: 0,
                lon_e7: 0,
                alt_dm: 0,
                utc_hhmmss: 0,
                date_ddmmyy: 0,
                speed_cms: 0,
                course_cdeg: 0,
                hdop_e2: 9999,
                sats: 0,
                fix_quality: 0,
                constellations: 0,
                peak_cn0_db: 0,
                valid: false,
                reserved: 0,
            },
        }
    }

    /// Feed one NMEA byte; returns `true` whenever a valid sentence updates `self.fix`.
    pub fn push_byte(&mut self, b: u8) -> bool {
        if b == b'$' {
            self.len = 0;
            self.in_sentence = true;
            return false;
        }
        if !self.in_sentence {
            return false;
        }
        if b == b'\r' || b == b'\n' {
            self.in_sentence = false;
            return self.parse_sentence();
        }
        if self.len < self.line.len() {
            self.line[self.len] = b;
            self.len += 1;
        } else {
            self.in_sentence = false;
        }
        false
    }

    fn parse_sentence(&mut self) -> bool {
        let s = &self.line[..self.len];
        let Some(star) = s.iter().rposition(|&c| c == b'*') else {
            return false;
        };
        if star + 3 > s.len() || !verify_nmea_xor(&s[..star], &s[star + 1..star + 3]) {
            return false;
        }
        let body = &s[..star];
        if body.len() < 6 {
            return false;
        }
        let kind = &body[2..5];
        if kind == b"RMC" {
            Self::parse_rmc(body, &mut self.fix)
        } else if kind == b"GGA" {
            Self::parse_gga(body, &mut self.fix)
        } else if kind == b"GSV" {
            Self::parse_gsv(body, &mut self.fix);
            false
        } else {
            false
        }
    }

    fn parse_gsv(body: &[u8], fix: &mut GnssFix) {
        let base_bit = match &body[0..2] {
            b"GP" => GnssConstellation::GPS.0,
            b"BD" | b"GB" => GnssConstellation::BEIDOU.0,
            b"GL" => GnssConstellation::GLONASS.0,
            b"GA" => GnssConstellation::GALILEO.0,
            b"GQ" => GnssConstellation::QZSS.0,
            _ => 0,
        };
        if base_bit == 0 {
            return;
        }
        let mut fields = body.split(|&c| c == b',');
        let _hdr = fields.next();
        let _total_msgs = fields.next();
        let _msg_num = fields.next();
        let _sats_in_view = fields.next();
        while let (Some(prn_s), Some(_el), Some(_az), Some(snr_s)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        {
            let Some(snr) = parse_uint(snr_s) else {
                continue;
            };
            if snr == 0 {
                continue;
            }
            let snr_u8 = snr.min(99) as u8;
            if snr_u8 > fix.peak_cn0_db {
                fix.peak_cn0_db = snr_u8;
            }
            let bit = if base_bit == GnssConstellation::GPS.0 {
                match parse_uint(prn_s).unwrap_or(0) {
                    193..=255 => GnssConstellation::QZSS.0,
                    65..=96 => GnssConstellation::GLONASS.0,
                    33..=51 => GnssConstellation::SBAS.0,
                    _ => GnssConstellation::GPS.0,
                }
            } else {
                base_bit
            };
            fix.constellations |= bit;
        }
    }

    fn parse_rmc(body: &[u8], fix: &mut GnssFix) -> bool {
        let mut fields = body.split(|&c| c == b',');
        let _hdr = fields.next();
        let time_s = fields.next().unwrap_or(b"");
        let status = fields.next().unwrap_or(b"");
        let lat_s = fields.next().unwrap_or(b"");
        let ns = fields.next().unwrap_or(b"");
        let lon_s = fields.next().unwrap_or(b"");
        let ew = fields.next().unwrap_or(b"");
        let spd_s = fields.next().unwrap_or(b"");
        let cog_s = fields.next().unwrap_or(b"");
        let date_s = fields.next().unwrap_or(b"");

        if let Some(t) = parse_u32_prefix(time_s, 6) {
            fix.utc_hhmmss = t;
        }
        if let Some(d) = parse_u32_prefix(date_s, 6) {
            fix.date_ddmmyy = d;
        }
        if status != b"A" {
            fix.valid = false;
            return false;
        }
        if let (Some(lat), Some(lon)) = (parse_nmea_coord(lat_s, ns), parse_nmea_coord(lon_s, ew)) {
            fix.lat_e7 = lat;
            fix.lon_e7 = lon;
            fix.valid = true;
            if let Some(knots_x100) = parse_scaled_u32(spd_s, 2) {
                // 1 knot = 51.4444 cm/s
                fix.speed_cms =
                    (knots_x100.saturating_mul(5144) / 10_000).min(u16::MAX as u32) as u16;
            }
            if let Some(cog) = parse_scaled_u32(cog_s, 2) {
                fix.course_cdeg = cog.min(35_999) as u16;
            }
            return true;
        }
        false
    }

    fn parse_gga(body: &[u8], fix: &mut GnssFix) -> bool {
        let mut fields = body.split(|&c| c == b',');
        let _hdr = fields.next();
        let time_s = fields.next().unwrap_or(b"");
        let lat_s = fields.next().unwrap_or(b"");
        let ns = fields.next().unwrap_or(b"");
        let lon_s = fields.next().unwrap_or(b"");
        let ew = fields.next().unwrap_or(b"");
        let qual_s = fields.next().unwrap_or(b"");
        let sats_s = fields.next().unwrap_or(b"");
        let hdop_s = fields.next().unwrap_or(b"");
        let alt_s = fields.next().unwrap_or(b"");

        if let Some(t) = parse_u32_prefix(time_s, 6) {
            fix.utc_hhmmss = t;
        }
        let qual = qual_s
            .first()
            .copied()
            .map(|c| c.saturating_sub(b'0'))
            .unwrap_or(0);
        fix.fix_quality = qual;
        fix.sats = parse_uint(sats_s).unwrap_or(0).min(99) as u8;
        if let Some(hdop) = parse_scaled_u32(hdop_s, 2) {
            fix.hdop_e2 = hdop.min(9999) as u16;
        }
        if qual == 0 {
            fix.valid = false;
            return false;
        }
        if let (Some(lat), Some(lon)) = (parse_nmea_coord(lat_s, ns), parse_nmea_coord(lon_s, ew)) {
            fix.lat_e7 = lat;
            fix.lon_e7 = lon;
            fix.valid = true;
        }
        if let Some(alt) = parse_scaled_i32(alt_s, 1) {
            fix.alt_dm = alt;
        }
        fix.valid
    }
}

impl Default for NmeaParser {
    fn default() -> Self {
        Self::new()
    }
}

fn verify_nmea_xor(body: &[u8], hex2: &[u8]) -> bool {
    let mut sum = 0u8;
    for &b in body {
        sum ^= b;
    }
    let hi = hex_nibble(hex2[0]);
    let lo = hex_nibble(hex2[1]);
    matches!((hi, lo), (Some(h), Some(l)) if ((h << 4) | l) == sum)
}

#[inline(always)]
const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'A'..=b'F' => Some(b - b'A' + 10),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    }
}

fn parse_uint(s: &[u8]) -> Option<u32> {
    if s.is_empty() {
        return None;
    }
    let mut v = 0u32;
    for &b in s {
        if !b.is_ascii_digit() {
            return None;
        }
        v = v.checked_mul(10)?.checked_add((b - b'0') as u32)?;
    }
    Some(v)
}

fn parse_u32_prefix(s: &[u8], digits: usize) -> Option<u32> {
    if s.len() < digits {
        return None;
    }
    parse_uint(&s[..digits])
}

fn parse_scaled_u32(s: &[u8], scale: usize) -> Option<u32> {
    if s.is_empty() {
        return None;
    }
    let mut whole = 0u32;
    let mut frac = 0u32;
    let mut frac_digits = 0usize;
    let mut seen_dot = false;
    for &b in s {
        if b == b'.' {
            if seen_dot {
                return None;
            }
            seen_dot = true;
            continue;
        }
        if !b.is_ascii_digit() {
            return None;
        }
        let d = (b - b'0') as u32;
        if !seen_dot {
            whole = whole.checked_mul(10)?.checked_add(d)?;
        } else if frac_digits < scale {
            frac = frac * 10 + d;
            frac_digits += 1;
        }
    }
    while frac_digits < scale {
        frac *= 10;
        frac_digits += 1;
    }
    let mut mult = 1u32;
    for _ in 0..scale {
        mult *= 10;
    }
    whole.checked_mul(mult)?.checked_add(frac)
}

fn parse_scaled_i32(s: &[u8], scale: usize) -> Option<i32> {
    if let Some(rest) = s.strip_prefix(b"-") {
        let u = parse_scaled_u32(rest, scale)?;
        i32::try_from(u).ok()?.checked_neg()
    } else {
        let u = parse_scaled_u32(s, scale)?;
        i32::try_from(u).ok()
    }
}

/// Parse NMEA `ddmm.mmmm` or `dddmm.mmmm` + hemisphere (`N`/`S`/`E`/`W`) into signed `deg * 1e7`.
fn parse_nmea_coord(coord: &[u8], hemi: &[u8]) -> Option<i32> {
    let dot = coord.iter().position(|&c| c == b'.')?;
    if dot < 4 {
        return None;
    }
    let (sign, max_deg) = match hemi {
        b"N" => (1i64, 90i64),
        b"S" => (-1i64, 90i64),
        b"E" => (1i64, 180i64),
        b"W" => (-1i64, 180i64),
        _ => return None,
    };
    let deg_len = dot - 2;
    let deg = parse_uint(&coord[..deg_len])? as i64;
    let min_int = parse_uint(&coord[deg_len..dot])? as i64;
    if min_int >= 60 || deg > max_deg {
        return None;
    }
    let frac_bytes = &coord[dot + 1..];
    let mut frac_e5 = 0i64;
    let mut count = 0usize;
    for &b in frac_bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        if count < 5 {
            frac_e5 = frac_e5 * 10 + (b - b'0') as i64;
            count += 1;
        }
    }
    while count < 5 {
        frac_e5 *= 10;
        count += 1;
    }
    let min_e5 = min_int * 100_000 + frac_e5;
    let deg_e7 = deg * 10_000_000 + (min_e5 * 100) / 60;
    if deg_e7 > max_deg * 10_000_000 {
        return None;
    }
    Some((deg_e7 * sign) as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nmea_rmc_and_gga_fixed_point_parsing() {
        let mut parser = NmeaParser::new();
        let rmc = b"$GPRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*6A\r\n";
        for &b in rmc {
            parser.push_byte(b);
        }
        assert!(parser.fix.valid);
        assert_eq!(parser.fix.utc_hhmmss, 123519);
        assert_eq!(parser.fix.date_ddmmyy, 230394);
        assert_eq!(parser.fix.lat_e7, 481_173_000);
        assert_eq!(parser.fix.lon_e7, 115_166_666);
        assert_eq!(parser.fix.course_cdeg, 8440);
        assert_eq!(parser.fix.speed_cms, 1152);

        let gga = b"$GNGGA,123520,3746.494,N,12225.164,W,1,09,0.9,545.4,M,46.9,M,,*48\r\n";
        let mut updated = false;
        for &b in gga {
            updated |= parser.push_byte(b);
        }
        assert!(updated);
        assert_eq!(parser.fix.fix_quality, 1);
        assert_eq!(parser.fix.sats, 9);
        assert_eq!(parser.fix.hdop_e2, 90);
        assert_eq!(parser.fix.alt_dm, 5454);
        assert!(parser.fix.lon_e7 < 0);
    }

    #[test]
    fn gsv_tracks_constellations_sbas_and_peak_cn0() {
        let mut parser = NmeaParser::new();
        // GPGSV carrying GPS PRN 12 (39 dB) + SBAS EGNOS PRN 36 (123-87, 34 dB)
        let gpgsv = b"$GPGSV,1,1,02,12,45,120,39,36,30,180,34*78\r\n";
        for &b in gpgsv {
            parser.push_byte(b);
        }
        // GLGSV carrying GLONASS slot 08 (NMEA 72, 31 dB)
        let glgsv = b"$GLGSV,1,1,01,72,50,210,31*55\r\n";
        for &b in glgsv {
            parser.push_byte(b);
        }
        let c = GnssConstellation(parser.fix.constellations);
        assert!(c.contains(GnssConstellation::GPS));
        assert!(c.contains(GnssConstellation::SBAS));
        assert!(c.contains(GnssConstellation::GLONASS));
        assert!(!c.contains(GnssConstellation::BEIDOU));
        assert_eq!(parser.fix.peak_cn0_db, 39);
    }

    #[test]
    fn all_casic_commands_have_valid_nmea_xor_checksums() {
        let cmds: &[&[u8]] = &[
            casic::BAUD_115200,
            casic::RATE_1HZ,
            casic::RATE_5HZ,
            casic::RATE_10HZ,
            casic::SENTENCES_GGA_RMC,
            casic::SENTENCES_OEM_K10PRO,
            casic::MODE_GPS_BDS,
            casic::MODE_GPS_BDS_GLO,
            casic::MODE_GLO_ONLY,
            casic::MODE_GPS_BDS_GLO_GAL,
            casic::SBAS_120_135,
            casic::SBAS_120_138,
            casic::QZSS_ENABLE,
            casic::QUERY_FW,
            casic::QUERY_CHIP,
            casic::QUERY_MODE,
            casic::COLD_START,
        ];
        for &cmd in cmds {
            assert_eq!(cmd[0], b'$');
            assert!(cmd.ends_with(b"\r\n"));
            let trimmed = &cmd[1..cmd.len() - 2];
            let star = trimmed.iter().rposition(|&c| c == b'*').unwrap();
            assert!(
                verify_nmea_xor(&trimmed[..star], &trimmed[star + 1..star + 3]),
                "bad CASIC checksum in {:?}",
                core::str::from_utf8(cmd)
            );
        }
    }

    #[test]
    fn rejects_invalid_checksum_and_void_fix() {
        let mut parser = NmeaParser::new();
        let bad_csum = b"$GPRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*00\r\n";
        let mut updated = false;
        for &b in bad_csum {
            updated |= parser.push_byte(b);
        }
        assert!(!updated);
        assert!(!parser.fix.valid);
        assert!(parser.fix.to_unix_epoch().is_none());
    }

    #[test]
    fn gnss_fix_to_unix_epoch_valid_and_leap_day() {
        let mut fix = GnssFix {
            valid: true,
            date_ddmmyy: 71226, // 07-12-2026
            utc_hhmmss: 123519, // 12:35:19 UTC
            ..GnssFix::default()
        };
        assert_eq!(fix.to_unix_epoch(), Some(1_796_646_919));

        // Leap day 2024-02-29 23:59:59 UTC
        fix.date_ddmmyy = 290224;
        fix.utc_hhmmss = 235959;
        assert_eq!(fix.to_unix_epoch(), Some(1_709_251_199));

        // Non-leap year Feb 29 rejected
        fix.date_ddmmyy = 290226;
        assert!(fix.to_unix_epoch().is_none());

        // Invalid fix rejected
        fix.date_ddmmyy = 71226;
        fix.valid = false;
        assert!(fix.to_unix_epoch().is_none());
    }
}
