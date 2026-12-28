//! ATGM336H-5N31 (`AT6558-5N-31`, `URANUS5,V5.3.0.0`) Multi-Constellation GNSS Receiver
//! (`U702` on Quansheng UV-K10 Pro).
//!
//! Hardware-verified against `UVK10PRO_SCH.pdf` and `uvk10-gps-fix` (`GNSSTest-0.5`):
//! - Powered via `BK4829` `GPIO6` (`REG_33` bit 0 = `0x0001`, `GPS_EN`), which enables the
//!   `XC6204B332` 3.3 V LDO (`U701`) and flips `U401`/`U404` (`BL1551B`) analog switches to
//!   route `USART1` (`PA9`/`PA10`) between the Kenwood K-plug and GNSS.
//! - Emits authentic checksummed NMEA-0183 `$GNGGA`, `$GNRMC`, and per-constellation `$G*GSV`
//!   (`$GPGSV` including SBAS PRN 36, `$BDGSV`, `$GLGSV`).
//! - Accepts bidirectional CASIC `$PCAS` commands (`$PCAS02`, `$PCAS04`, `$PCAS06`, `$PCAS10`,
//!   `$PCAS15`) with NMEA XOR checksum validation and `V_BACK` volatile mode retention.

use std::collections::VecDeque;

#[derive(Clone, Debug)]
pub struct Atgm336hGnss {
    pub powered: bool,
    pub lat_deg: f64,
    pub lon_deg: f64,
    pub alt_m: f32,
    pub hdop: f32,
    pub sats: u8,
    pub fix_valid: bool,
    /// Volatile constellation mask (`bit 0=GPS, bit 1=BeiDou, bit 2=GLONASS`), retained via `V_BACK`.
    pub constellation_mask: u8,
    /// SBAS enabled via `$PCAS15,4,...` (adds EGNOS/WAAS PRN 36 in `$GPGSV`).
    pub sbas_enabled: bool,
    /// QZSS enabled via `$PCAS15,5,...`.
    pub qzss_enabled: bool,
    /// Update interval in ms (`$PCAS02`, default `1000` ms = 1 Hz).
    pub period_ms: u64,
    /// Fault injection: simulates the factory-pinched K10 Pro GPS coax (BeiDou-only, HDOP 9.4, no GPS/GLO).
    pub fault_pinched_cable: bool,
    pub rx_fifo: VecDeque<u8>,
    tx_line: Vec<u8>,
    last_emit_ms: u64,
    cold_start_blank_ticks: u8,
    pub dyn_mode: u8,
    pub standby_until_ms: u64,
    pub nmea_mask: u8,
    pub aid_ini_count: u16,
    bin_buf: Vec<u8>,
}

impl Atgm336hGnss {
    pub fn new() -> Self {
        Self {
            powered: false,
            lat_deg: 37.7749,
            lon_deg: -122.4194,
            alt_m: 16.0,
            hdop: 0.9,
            sats: 9,
            fix_valid: true,
            constellation_mask: 0x03, // Default AT6558-5N-31: GPS + BeiDou
            sbas_enabled: false,
            qzss_enabled: false,
            period_ms: 1000,
            fault_pinched_cable: false,
            rx_fifo: VecDeque::with_capacity(512),
            tx_line: Vec::with_capacity(64),
            last_emit_ms: 0,
            cold_start_blank_ticks: 0,
            dyn_mode: 0,
            standby_until_ms: 0,
            nmea_mask: 0x07,
            aid_ini_count: 0,
            bin_buf: Vec::with_capacity(80),
        }
    }

    pub fn set_powered(&mut self, on: bool) {
        if on && !self.powered {
            self.powered = true;
            self.last_emit_ms = 0;
            self.tx_line.clear();
        } else if !on {
            self.powered = false;
            self.rx_fifo.clear();
            self.tx_line.clear();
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

    /// Inject or clear the factory-pinched antenna cable fault documented in `uvk10-gps-fix`.
    #[allow(dead_code)]
    pub fn set_fault_pinched_cable(&mut self, pinched: bool) {
        self.fault_pinched_cable = pinched;
        if pinched {
            self.hdop = 9.4;
            self.sats = 4;
        } else {
            self.hdop = 0.8;
            self.sats = 15;
        }
    }

    /// Feed one UART TX byte sent by the host MCU over `USART1` (when `BL1551B` routes to GNSS).
    pub fn on_tx_byte(&mut self, b: u8) {
        if !self.powered {
            return;
        }
        // CASIC Binary Protocol (`0xBA 0xCE`, len_le16, class, id, payload[len], cksum_le32)
        if !self.bin_buf.is_empty() || b == 0xBA {
            self.bin_buf.push(b);
            if self.bin_buf.len() == 2 && self.bin_buf[1] != 0xCE {
                self.bin_buf.clear();
            } else if self.bin_buf.len() >= 6 {
                let plen = u16::from_le_bytes([self.bin_buf[2], self.bin_buf[3]]) as usize;
                if plen > 64 || (plen & 3) != 0 {
                    self.bin_buf.clear();
                } else if self.bin_buf.len() == 10 + plen {
                    let frame = std::mem::take(&mut self.bin_buf);
                    self.handle_casic_binary(&frame);
                }
            }
            return;
        }
        if b == b'$' {
            self.tx_line.clear();
            return;
        }
        if b == b'\r' || b == b'\n' {
            if !self.tx_line.is_empty() {
                let line = std::mem::take(&mut self.tx_line);
                self.handle_casic_line(&line);
            }
            return;
        }
        if self.tx_line.len() < 80 {
            self.tx_line.push(b);
        }
    }

    fn handle_casic_binary(&mut self, frame: &[u8]) {
        let plen = u16::from_le_bytes([frame[2], frame[3]]) as usize;
        let cls = frame[4];
        let id = frame[5];
        let mut ck = ((id as u32) << 24)
            .wrapping_add((cls as u32) << 16)
            .wrapping_add(plen as u32);
        for chunk in frame[6..6 + plen].chunks_exact(4) {
            let w = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            ck = ck.wrapping_add(w);
        }
        let rx_ck = u32::from_le_bytes([
            frame[6 + plen],
            frame[7 + plen],
            frame[8 + plen],
            frame[9 + plen],
        ]);
        if ck != rx_ck {
            return;
        }
        // AID-INI (Class 0x0B, ID 0x01): Assisted-GNSS position/time injection -> instant hot start
        if cls == 0x0B && id == 0x01 {
            self.aid_ini_count = self.aid_ini_count.saturating_add(1);
            self.cold_start_blank_ticks = 0;
        }
    }

    fn handle_casic_line(&mut self, raw: &[u8]) {
        let Ok(s) = std::str::from_utf8(raw) else {
            return;
        };
        let Some((body, hex_cs)) = s.rsplit_once('*') else {
            return;
        };
        if hex_cs.len() < 2 {
            return;
        }
        let Ok(rx_cs) = u8::from_str_radix(&hex_cs[..2], 16) else {
            return;
        };
        if nmea_checksum(body) != rx_cs {
            return;
        }
        let parts: Vec<&str> = body.split(',').collect();
        match parts.as_slice() {
            ["PCAS02", ms] => {
                if let Ok(v) = ms.parse::<u64>() {
                    self.period_ms = v.clamp(100, 5000);
                }
            }
            ["PCAS03", gga, _, _, gsv, rmc, ..] => {
                let b_gga = gga.parse::<u8>().unwrap_or(1) != 0;
                let b_gsv = gsv.parse::<u8>().unwrap_or(1) != 0;
                let b_rmc = rmc.parse::<u8>().unwrap_or(1) != 0;
                self.nmea_mask = u8::from(b_gga) | (u8::from(b_rmc) << 1) | (u8::from(b_gsv) << 2);
            }
            ["PCAS04", mode_hex] => {
                if let Ok(m) = u8::from_str_radix(mode_hex, 16) {
                    // AT6558-5N-31 supports bits 0..2 (GPS=1, BDS=2, GLO=4)
                    self.constellation_mask = m & 0x07;
                }
            }
            ["PCAS11", mode] => {
                if let Ok(m) = mode.parse::<u8>() {
                    self.dyn_mode = m;
                }
            }
            ["PCAS12", secs] => {
                if let Ok(s) = secs.parse::<u64>() {
                    self.standby_until_ms =
                        self.last_emit_ms.saturating_add(s.saturating_mul(1000));
                }
            }
            ["PCAS06", "0"] => {
                self.push_sentence("GPTXT,01,01,02,SW=URANUS5,V5.3.0.0");
            }
            ["PCAS06", "1"] => {
                self.push_sentence("GPTXT,01,01,02,IC=AT6558-5N-31-0C510800");
            }
            ["PCAS06", "2"] => {
                let mut mo = String::new();
                if (self.constellation_mask & 1) != 0 {
                    mo.push('G');
                }
                if (self.constellation_mask & 2) != 0 {
                    mo.push('B');
                }
                if (self.constellation_mask & 4) != 0 {
                    mo.push('R');
                }
                self.push_sentence(&format!("GPTXT,01,01,02,MO={mo}"));
            }
            ["PCAS10", "2"] => {
                // Volatile cold start: drop fix for 1 burst before re-acquiring
                self.cold_start_blank_ticks = 1;
            }
            ["PCAS15", "4", mask_hex] => {
                if let Ok(v) = u32::from_str_radix(mask_hex, 16) {
                    self.sbas_enabled = v != 0;
                }
            }
            ["PCAS15", "5", mask_hex] => {
                if let Ok(v) = u32::from_str_radix(mask_hex, 16) {
                    self.qzss_enabled = v != 0;
                }
            }
            _ => {}
        }
    }

    /// Emit periodic NMEA-0183 `$GNGGA` + `$GNRMC` + `$G*GSV` bursts when powered.
    pub fn tick_ms(&mut self, now_ms: u64) {
        if !self.powered || (self.standby_until_ms != 0 && now_ms < self.standby_until_ms) {
            return;
        }
        self.standby_until_ms = 0;
        if self.last_emit_ms != 0 && now_ms.saturating_sub(self.last_emit_ms) < self.period_ms {
            return;
        }
        self.last_emit_ms = now_ms.max(1);
        let secs = (now_ms / 1000) % 60;
        let mins = (now_ms / 60_000) % 60;
        let hrs = (now_ms / 3_600_000) % 24;

        let valid_now =
            self.fix_valid && self.cold_start_blank_ticks == 0 && self.constellation_mask != 0;
        if self.cold_start_blank_ticks > 0 {
            self.cold_start_blank_ticks -= 1;
        }

        let (lat_d, lat_m, ns) = split_deg(self.lat_deg, 'N', 'S');
        let (lon_d, lon_m, ew) = split_deg(self.lon_deg, 'E', 'W');
        let fix_q = if !valid_now {
            0
        } else if self.sbas_enabled && !self.fault_pinched_cable {
            2 // DGPS / SBAS corrected
        } else {
            1
        };
        let rmc_st = if valid_now { 'A' } else { 'V' };
        let sats = if valid_now { self.sats } else { 0 };
        let hdop = if valid_now { self.hdop } else { 99.9 };

        let gga_body = format!(
            "GNGGA,{hrs:02}{mins:02}{secs:02}.00,{lat_d:02}{lat_m:07.4},{ns},{lon_d:03}{lon_m:07.4},{ew},{fix_q},{sats:02},{hdop:.1},{:.1},M,0.0,M,,",
            self.alt_m
        );
        let rmc_body = format!(
            "GNRMC,{hrs:02}{mins:02}{secs:02}.00,{rmc_st},{lat_d:02}{lat_m:07.4},{ns},{lon_d:03}{lon_m:07.4},{ew},10.0,058.4,271226,,,A"
        );
        self.push_sentence(&gga_body);
        self.push_sentence(&rmc_body);

        // Emit per-constellation GSV sentences matching active CASIC mode & cable health
        // (kept < 256 B total burst so a single 1 Hz emit never laps the 256 B USART1 DMA ring)
        if (self.constellation_mask & 1) != 0 && !self.fault_pinched_cable {
            if self.sbas_enabled {
                self.push_sentence("GPGSV,1,1,02,12,45,120,40,36,30,180,34");
            } else {
                self.push_sentence("GPGSV,1,1,01,12,45,120,40");
            }
        }
        if (self.constellation_mask & 2) != 0 {
            let bds_snr = if self.fault_pinched_cable { 28 } else { 42 };
            self.push_sentence(&format!("BDGSV,1,1,01,07,50,160,{bds_snr}"));
        }
        if (self.constellation_mask & 4) != 0 && !self.fault_pinched_cable {
            self.push_sentence("GLGSV,1,1,01,72,50,210,31");
        }
    }

    fn push_sentence(&mut self, body: &str) {
        let csum = nmea_checksum(body);
        let full = format!("${body}*{csum:02X}\r\n");
        for &b in full.as_bytes() {
            if self.rx_fifo.len() < 1024 {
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
        assert!(s.contains("$GPGSV,"), "missing GPGSV: {s}");
        assert!(s.contains("$BDGSV,"), "missing BDGSV: {s}");
        assert!(!s.contains("$GLGSV,"), "GLONASS should be off by default");
        for line in s.lines() {
            let inner = line.strip_prefix('$').unwrap();
            let (body, hex_cs) = inner.split_once('*').unwrap();
            let expected = u8::from_str_radix(hex_cs, 16).unwrap();
            assert_eq!(nmea_checksum(body), expected, "bad NMEA checksum on {line}");
        }
    }

    #[test]
    fn casic_commands_enable_glonass_sbas_and_report_chip_identity() {
        let mut g = Atgm336hGnss::new();
        g.set_powered(true);
        for &b in b"$PCAS04,7*1E\r\n$PCAS15,4,7FFFF*06\r\n$PCAS06,0*1B\r\n$PCAS06,1*1A\r\n$PCAS06,2*19\r\n" {
            g.on_tx_byte(b);
        }
        g.tick_ms(1000);
        let s: String = g.rx_fifo.iter().map(|&b| b as char).collect();
        assert!(s.contains("SW=URANUS5,V5.3.0.0"), "missing FW reply: {s}");
        assert!(
            s.contains("IC=AT6558-5N-31-0C510800"),
            "missing IC reply: {s}"
        );
        assert!(s.contains("MO=GBR"), "missing MO=GBR reply: {s}");
        assert!(s.contains("$GLGSV,"), "GLONASS GSV should be active: {s}");
        assert!(
            s.contains(",36,30,180,34*"),
            "SBAS PRN 36 should be present: {s}"
        );
        // Fix quality upgrades to 2 (DGPS/SBAS)
        assert!(s.contains(",W,2,09,"), "expected SBAS fix quality 2: {s}");
    }

    #[test]
    fn pinched_cable_fault_degrades_hdop_and_drops_gps_glonass() {
        let mut g = Atgm336hGnss::new();
        g.set_powered(true);
        for &b in b"$PCAS04,7*1E\r\n" {
            g.on_tx_byte(b);
        }
        g.set_fault_pinched_cable(true);
        g.tick_ms(1000);
        let s: String = g.rx_fifo.iter().map(|&b| b as char).collect();
        assert!(s.contains(",9.4,"), "expected degraded HDOP 9.4: {s}");
        assert!(
            !s.contains("$GPGSV,"),
            "GPS should be deaf under pinched cable"
        );
        assert!(
            !s.contains("$GLGSV,"),
            "GLONASS should be deaf under pinched cable"
        );
        assert!(s.contains("$BDGSV,"), "BeiDou should remain weak/present");
    }
}
