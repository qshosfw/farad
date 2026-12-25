//! ATGM336H-5N31 Multi-Constellation GNSS Receiver (`U700` on UV-K10 Pro).
//!
//! Powered via `BK4829` `GPIO6` (`GPS_EN`) which also flips `U401`/`U404` (`BL1551B`)
//! analog switches to route `USART1` (`PA9`/`PA10`) between the Kenwood K-plug and GNSS.
//! Emits authentic checksummed NMEA-0183 `$GNGGA` and `$GNRMC` sentences.

use std::collections::VecDeque;

#[derive(Clone, Debug)]
pub struct Atgm336hGnss {
    pub powered: bool,
    pub lat_deg: f64,
    pub lon_deg: f64,
    pub alt_m: f32,
    pub sats: u8,
    pub fix_valid: bool,
    pub rx_fifo: VecDeque<u8>,
    last_emit_ms: u64,
}

impl Atgm336hGnss {
    pub fn new() -> Self {
        Self {
            powered: false,
            lat_deg: 37.7749,
            lon_deg: -122.4194,
            alt_m: 16.0,
            sats: 9,
            fix_valid: true,
            rx_fifo: VecDeque::with_capacity(256),
            last_emit_ms: 0,
        }
    }

    pub fn set_powered(&mut self, on: bool) {
        if on && !self.powered {
            self.powered = true;
            self.last_emit_ms = 0;
        } else if !on {
            self.powered = false;
            self.rx_fifo.clear();
        }
    }

    #[allow(dead_code)]
    pub fn set_position(&mut self, lat_deg: f64, lon_deg: f64, alt_m: f32, sats: u8) {
        self.lat_deg = lat_deg.clamp(-90.0, 90.0);
        self.lon_deg = lon_deg.clamp(-180.0, 180.0);
        self.alt_m = alt_m;
        self.sats = sats.min(24);
        self.fix_valid = sats >= 4;
    }

    /// Emit 1 Hz NMEA-0183 `$GNGGA` + `$GNRMC` bursts when powered.
    pub fn tick_ms(&mut self, now_ms: u64) {
        if !self.powered {
            return;
        }
        if self.last_emit_ms != 0 && now_ms.saturating_sub(self.last_emit_ms) < 1000 {
            return;
        }
        self.last_emit_ms = now_ms.max(1);
        let secs = (now_ms / 1000) % 60;
        let mins = (now_ms / 60_000) % 60;
        let hrs = (now_ms / 3_600_000) % 24;

        let (lat_d, lat_m, ns) = split_deg(self.lat_deg, 'N', 'S');
        let (lon_d, lon_m, ew) = split_deg(self.lon_deg, 'E', 'W');
        let fix_q = if self.fix_valid { 1 } else { 0 };
        let rmc_st = if self.fix_valid { 'A' } else { 'V' };

        let gga_body = format!(
            "GNGGA,{hrs:02}{mins:02}{secs:02}.00,{lat_d:02}{lat_m:07.4},{ns},{lon_d:03}{lon_m:07.4},{ew},{fix_q},{:02},0.9,{:.1},M,0.0,M,,",
            self.sats, self.alt_m
        );
        let rmc_body = format!(
            "GNRMC,{hrs:02}{mins:02}{secs:02}.00,{rmc_st},{lat_d:02}{lat_m:07.4},{ns},{lon_d:03}{lon_m:07.4},{ew},0.0,0.0,251226,,,A"
        );
        self.push_sentence(&gga_body);
        self.push_sentence(&rmc_body);
    }

    fn push_sentence(&mut self, body: &str) {
        let csum = nmea_checksum(body);
        let full = format!("${body}*{csum:02X}\r\n");
        for &b in full.as_bytes() {
            if self.rx_fifo.len() < 512 {
                self.rx_fifo.push_back(b);
            }
        }
    }
}

fn split_deg(val: f64, pos: char, neg: char) -> (u32, f64, char) {
    let hem = if val >= 0.0 { pos } else { neg };
    let abs = val.abs();
    let d = abs.floor() as u32;
    let m = (abs - d as f64) * 60.0;
    (d, m, hem)
}

pub fn nmea_checksum(body: &str) -> u8 {
    body.bytes().fold(0u8, |acc, b| acc ^ b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gnss_emits_valid_checksummed_nmea() {
        let mut g = Atgm336hGnss::new();
        g.set_powered(true);
        g.set_position(48.8566, 2.3522, 35.0, 11);
        g.tick_ms(1000);
        let s: String = g.rx_fifo.iter().map(|&b| b as char).collect();
        assert!(s.contains("$GNGGA,"), "missing GNGGA: {s}");
        assert!(s.contains("$GNRMC,"), "missing GNRMC: {s}");
        for line in s.lines() {
            let inner = line.strip_prefix('$').unwrap();
            let (body, hex_cs) = inner.split_once('*').unwrap();
            let expected = u8::from_str_radix(hex_cs, 16).unwrap();
            assert_eq!(nmea_checksum(body), expected, "bad NMEA checksum on {line}");
        }
    }
}
