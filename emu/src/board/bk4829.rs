//! BK4829 / BK4819 3-wire RF transceiver register & telemetry model.

/// Simulated on-air RF transmitter for realistic VFO, S-meter, spectrum & scanner testing.
#[derive(Clone, Debug)]
pub struct VirtualRfStation {
    pub freq_hz: u32,
    pub rssi_dbm: i16,
    pub ctcss: bool,
    pub ctcss_deci_hz: u16,
    pub dcs: bool,
    pub label: String,
}

/// BK4829 / BK4819 3-wire serial transceiver model (`CSN`, `SCL`, `SDA`) with Virtual RF Air,
/// DTMF decoder (`REG_0B`), FSK 1200/2400 bps FIFO (`REG_5F`), noise/glitch/AF telemetry & PA bias.
#[derive(Clone)]
pub struct Bk4829Chip {
    pub regs: [u16; 128],
    /// Pending hardware interrupt bits latched into `REG_02` on write-0 (per BK4829 silicon).
    pending_irq: u16,
    /// Simulated RF stations present on the virtual airwaves.
    pub stations: Vec<VirtualRfStation>,
    /// Enable realistic slow QSB multipath fading (±6 dB) on virtual air stations.
    pub qsb_fading: bool,
    /// Current QSB multipath fading offset in dB.
    fading_offset_db: i16,
    /// Total 24-bit SPI register transactions clocked into the BK4829.
    pub spi_ops: u64,
    /// Manual RF override (when explicitly forced via `set_rf` RPC with `carrier=true`).
    manual_rf_override: Option<(i16, bool, bool, bool)>,
    /// Hardware 16-bit FSK RX FIFO read by firmware via `REG_5F`.
    pub fsk_rx_fifo: std::collections::VecDeque<u16>,
    /// Hardware 16-bit FSK TX FIFO captured when firmware writes `REG_5F`.
    pub fsk_tx_fifo: Vec<u16>,
    csn: bool,
    scl: bool,
    bit_idx: u8,
    cmd_byte: u8,
    write_val: u16,
    read_val: u16,
    pub(crate) sda_out: bool,
}

impl Bk4829Chip {
    pub fn new() -> Self {
        let mut regs = [0u16; 128];
        regs[0x00] = 0x4829; // Chip ID
        regs[0x33] = 0x9000; // GPIO output latch default (LEDs off)
        regs[0x63] = 0x00C0; // Idle glitch count when squelched
        regs[0x65] = 0x2A18; // High noise/glitch when squelched
        regs[0x67] = 72;     // Quiet noise floor RSSI (~ -124 dBm)
        regs[0x6F] = 0x0004; // Quiet AF amplitude
        let stations = vec![
            VirtualRfStation {
                freq_hz: 145_500_000,
                rssi_dbm: -72,
                ctcss: false,
                ctcss_deci_hz: 0,
                dcs: false,
                label: "2m Calling".to_string(),
            },
            VirtualRfStation {
                freq_hz: 433_500_000,
                rssi_dbm: -68,
                ctcss: true,
                ctcss_deci_hz: 885,
                dcs: false,
                label: "70cm Beacon".to_string(),
            },
            VirtualRfStation {
                freq_hz: 162_550_000,
                rssi_dbm: -64,
                ctcss: false,
                ctcss_deci_hz: 0,
                dcs: false,
                label: "NOAA WX".to_string(),
            },
            VirtualRfStation {
                freq_hz: 446_006_250,
                rssi_dbm: -78,
                ctcss: false,
                ctcss_deci_hz: 0,
                dcs: false,
                label: "PMR446 Ch1".to_string(),
            },
        ];
        Self {
            regs,
            pending_irq: 0,
            stations,
            qsb_fading: false,
            fading_offset_db: 0,
            spi_ops: 0,
            manual_rf_override: None,
            fsk_rx_fifo: std::collections::VecDeque::with_capacity(128),
            fsk_tx_fifo: Vec::new(),
            csn: true,
            scl: true,
            bit_idx: 0,
            cmd_byte: 0,
            write_val: 0,
            read_val: 0,
            sda_out: true,
        }
    }

    pub fn on_pins(&mut self, csn: bool, scl: bool, sda_mosi: bool) {
        if csn {
            self.csn = true;
            self.scl = scl;
            self.bit_idx = 0;
            self.sda_out = true;
            return;
        }
        if self.csn && !csn {
            // Falling edge of CSN starts a new 24-bit frame
            self.csn = false;
            self.bit_idx = 0;
            self.cmd_byte = 0;
            self.write_val = 0;
        }
        // Rising edge of SCL clocks bits
        if !self.scl && scl {
            if self.bit_idx < 8 {
                self.cmd_byte = (self.cmd_byte << 1) | u8::from(sda_mosi);
                self.bit_idx += 1;
                if self.bit_idx == 8 && (self.cmd_byte & 0x80) != 0 {
                    self.spi_ops = self.spi_ops.saturating_add(1);
                    let reg = (self.cmd_byte & 0x7F) as usize;
                    self.read_val = if reg == 0x5F {
                        self.fsk_rx_fifo.pop_front().unwrap_or(0)
                    } else {
                        self.regs[reg]
                    };
                }
            } else if (self.cmd_byte & 0x80) != 0 {
                // Read cycle bits are shifted out on SCL falling edges below; keep SDA stable during SCL high.
            } else if self.bit_idx < 24 {
                self.write_val = (self.write_val << 1) | u16::from(sda_mosi);
                self.bit_idx += 1;
                if self.bit_idx == 24 {
                    self.spi_ops = self.spi_ops.saturating_add(1);
                    let reg = (self.cmd_byte & 0x7F) as usize;
                    if reg == 0x02 && self.write_val == 0 {
                        // BK4829 silicon: writing 0 to REG_02 latches pending IRQs for readback
                        // and clears REG_0C[0] interrupt indicator.
                        self.regs[0x02] = self.pending_irq;
                        self.pending_irq = 0;
                        self.regs[0x0C] &= !0x0001;
                    } else if reg == 0x5F {
                        // FSK TX FIFO write
                        if self.fsk_tx_fifo.len() < 256 {
                            self.fsk_tx_fifo.push(self.write_val);
                        }
                        self.regs[0x5F] = self.write_val;
                    } else if reg == 0x59 && (self.write_val & 0x8000) != 0 {
                        // Clear FSK TX FIFO bit
                        self.fsk_tx_fifo.clear();
                        self.regs[reg] = self.write_val;
                    } else if reg == 0x59 && (self.write_val & 0x4000) != 0 {
                        // Clear FSK RX FIFO bit
                        self.fsk_rx_fifo.clear();
                        self.regs[reg] = self.write_val;
                    } else {
                        self.regs[reg] = self.write_val;
                        if reg == 0x38 || reg == 0x39 {
                            self.update_air_reception();
                        }
                    }
                }
            }
        } else if self.scl && !scl && (self.cmd_byte & 0x80) != 0 && self.bit_idx >= 8 {
            // BK4829 silicon shifts readback data MSB-first onto SDATA on each SCL falling edge
            // starting right after the 8th command bit so the host can sample during SCL low or high.
            if self.bit_idx < 24 {
                let shift = 15u8 - (self.bit_idx - 8);
                self.sda_out = ((self.read_val >> shift) & 1) != 0;
                self.bit_idx = self.bit_idx.saturating_add(1);
            } else {
                self.sda_out = true;
            }
        }
        self.scl = scl;
    }

    /// Evaluate virtual RF airwaves at the currently tuned frequency (`REG_38`/`REG_39`)
    /// with a realistic ±25 kHz IF selectivity roll-off curve, `REG_78` squelch hysteresis,
    /// `REG_68` CTCSS frequency detection, and optional QSB multipath fading.
    pub fn update_air_reception(&mut self) {
        if let Some((rssi, carrier, ctcss, dcs)) = self.manual_rf_override {
            self.apply_rf_regs(rssi, carrier, ctcss, dcs, 0);
            return;
        }
        let tuned = self.tuned_freq_hz();
        let was_open = (self.regs[0x0C] & (1 << 1)) != 0;
        // BK4829 REG_78: [15:8] RSSI open threshold, [7:0] RSSI close threshold
        let (sq_open_dbm, sq_close_dbm) = if self.regs[0x78] != 0 {
            let open_raw = ((self.regs[0x78] >> 8) & 0xFF) as i16;
            let close_raw = (self.regs[0x78] & 0xFF) as i16;
            ((open_raw / 2) - 160, (close_raw / 2) - 160)
        } else {
            (-112, -116)
        };
        let sq_thresh = if was_open { sq_close_dbm } else { sq_open_dbm };
        let fade = if self.qsb_fading { self.fading_offset_db } else { 0 };

        let mut best_rssi: i16 = -124;
        let mut best_carrier = false;
        let mut best_ctcss = false;
        let mut best_ctcss_deci_hz: u16 = 0;
        let mut best_dcs = false;

        for st in &self.stations {
            let delta = tuned.abs_diff(st.freq_hz);
            if delta <= 30_000 {
                // Smooth IF passband roll-off: 0 dB at 0 Hz, -16 dB at 12.5 kHz, -42 dB at 25 kHz
                let atten_db = if delta <= 4_000 {
                    0
                } else if delta <= 12_500 {
                    ((delta - 4_000) * 16 / 8_500) as i16
                } else {
                    16 + ((delta - 12_500) * 32 / 17_500) as i16
                };
                let eff_rssi = (st.rssi_dbm - atten_db + fade).clamp(-124, -20);
                if eff_rssi > best_rssi {
                    best_rssi = eff_rssi;
                    best_carrier = eff_rssi > sq_thresh;
                    best_ctcss = best_carrier && (st.ctcss || st.ctcss_deci_hz > 0) && delta <= 6_000;
                    best_ctcss_deci_hz = if best_ctcss {
                        if st.ctcss_deci_hz > 0 { st.ctcss_deci_hz } else { 885 }
                    } else {
                        0
                    };
                    best_dcs = best_carrier && st.dcs && delta <= 6_000;
                }
            }
        }
        self.apply_rf_regs(best_rssi, best_carrier, best_ctcss, best_dcs, best_ctcss_deci_hz);
    }

    /// Advance slow multipath QSB fading (~0.35 Hz triangle wave, ±6 dB) when enabled.
    pub fn tick_fading(&mut self, virtual_ms: u64) {
        if !self.qsb_fading {
            if self.fading_offset_db != 0 {
                self.fading_offset_db = 0;
                self.update_air_reception();
            }
            return;
        }
        // 2800 ms period triangle wave in [-6, +6] dB
        let phase = (virtual_ms % 2800) as i16;
        let next = if phase < 1400 {
            -6 + (phase * 12) / 1400
        } else {
            6 - ((phase - 1400) * 12) / 1400
        };
        if next != self.fading_offset_db {
            self.fading_offset_db = next;
            self.update_air_reception();
        }
    }

    pub fn add_station_full(
        &mut self,
        freq_hz: u32,
        rssi_dbm: i16,
        ctcss_deci_hz: u16,
        dcs: bool,
        label: String,
    ) {
        self.stations.retain(|s| s.freq_hz != freq_hz);
        self.stations.push(VirtualRfStation {
            freq_hz,
            rssi_dbm: rssi_dbm.clamp(-130, -25),
            ctcss: ctcss_deci_hz > 0,
            ctcss_deci_hz,
            dcs,
            label,
        });
        self.manual_rf_override = None;
        self.update_air_reception();
    }

    pub fn remove_station(&mut self, freq_hz: u32) -> bool {
        let before = self.stations.len();
        self.stations.retain(|s| s.freq_hz != freq_hz);
        let removed = self.stations.len() != before;
        if removed {
            self.update_air_reception();
        }
        removed
    }

    pub fn clear_stations(&mut self) {
        self.stations.clear();
        self.manual_rf_override = None;
        self.update_air_reception();
    }

    pub fn modulation_name(&self) -> &'static str {
        let af_mode = (self.regs[0x47] >> 8) & 0x0F;
        if af_mode == 7 {
            "AM"
        } else if af_mode == 5 {
            "USB"
        } else {
            "FM"
        }
    }

    pub fn bandwidth_khz(&self) -> u16 {
        // REG_43[14:12] RF filter BW: >= 4 is wide (25 kHz), < 4 is narrow (12.5 kHz)
        let bw = (self.regs[0x43] >> 12) & 0x07;
        if bw == 0 || bw >= 4 { 25 } else { 12 }
    }

    pub fn tx_power_mw(&self) -> u16 {
        if !self.is_tx_active() {
            return 0;
        }
        let bias = self.pa_bias() as u32;
        if bias == 0 {
            0
        } else {
            ((bias * 5_000) / 255).min(5_500) as u16
        }
    }

    pub fn write_reg_direct(&mut self, reg: u8, val: u16) {
        let idx = (reg & 0x7F) as usize;
        self.regs[idx] = val;
        if idx == 0x38 || idx == 0x39 || idx == 0x78 {
            self.update_air_reception();
        }
    }

    /// Inject a decoded DTMF symbol (`0-9`, `A-D`, `*`, `#`) into `REG_0B[11:8]` + IRQ bit 11.
    pub fn inject_dtmf(&mut self, ch: char) -> bool {
        let code: u16 = match ch.to_ascii_uppercase() {
            '0' => 0x0,
            '1' => 0x1,
            '2' => 0x2,
            '3' => 0x3,
            '4' => 0x4,
            '5' => 0x5,
            '6' => 0x6,
            '7' => 0x7,
            '8' => 0x8,
            '9' => 0x9,
            'A' => 0xA,
            'B' => 0xB,
            'C' => 0xC,
            'D' => 0xD,
            '*' => 0xE,
            '#' => 0xF,
            _ => return false,
        };
        self.regs[0x0B] = (self.regs[0x0B] & !0x0F00) | (code << 8);
        self.raise_irq(1 << 11); // INT_DTMF_5TONE_FOUND
        true
    }

    /// Inject raw FSK packet bytes into the hardware 16-bit FSK RX FIFO (`REG_5F`) + raise FSK RX IRQ.
    pub fn inject_fsk_bytes(&mut self, data: &[u8]) -> usize {
        let mut words = 0usize;
        for chunk in data.chunks(2) {
            let lo = chunk[0] as u16;
            let hi = if chunk.len() > 1 { chunk[1] as u16 } else { 0 };
            self.fsk_rx_fifo.push_back((hi << 8) | lo);
            words += 1;
        }
        if words > 0 {
            self.raise_irq((1 << 6) | (1 << 7)); // FSK RX sync + FIFO almost full
        }
        words
    }

    pub fn drain_fsk_tx_bytes(&mut self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.fsk_tx_fifo.len() * 2);
        for w in self.fsk_tx_fifo.drain(..) {
            out.push((w & 0xFF) as u8);
            out.push((w >> 8) as u8);
        }
        out
    }

    pub fn sda_level(&self) -> bool {
        self.sda_out
    }

    pub fn status_led(&self) -> &'static str {
        match self.regs[0x33] & 0x03 {
            1 => "red",
            2 => "green",
            3 => "orange",
            _ => "off",
        }
    }

    pub fn tuned_freq_hz(&self) -> u32 {
        let lo = self.regs[0x38] as u32;
        let hi = self.regs[0x39] as u32;
        ((hi << 16) | lo) * 10
    }

    pub fn rssi_dbm_live(&self) -> i16 {
        ((self.regs[0x67] & 0x01FF) as i16 / 2) - 160
    }

    pub fn pa_bias(&self) -> u8 {
        (self.regs[0x36] & 0xFF) as u8
    }

    pub fn noise_level(&self) -> u8 {
        (self.regs[0x65] & 0x7F) as u8
    }

    pub fn glitch_level(&self) -> u8 {
        (self.regs[0x63] & 0xFF) as u8
    }

    pub fn af_amplitude(&self) -> u8 {
        (self.regs[0x6F] & 0x7F) as u8
    }

    pub fn last_dtmf_nibble(&self) -> u8 {
        ((self.regs[0x0B] >> 8) & 0x0F) as u8
    }

    /// Physical RF injection: RSSI, carrier/squelch, and CTCSS/DCS subaudible match + IRQ latching.
    pub fn set_rf_signal_full(
        &mut self,
        rssi_dbm: i16,
        carrier: bool,
        ctcss_match: bool,
        dcs_match: bool,
    ) {
        self.manual_rf_override = if carrier || rssi_dbm > -119 {
            Some((rssi_dbm, carrier, ctcss_match, dcs_match))
        } else {
            None
        };
        self.apply_rf_regs(rssi_dbm, carrier, ctcss_match, dcs_match, if ctcss_match { 885 } else { 0 });
    }

    fn apply_rf_regs(
        &mut self,
        rssi_dbm: i16,
        carrier: bool,
        ctcss_match: bool,
        dcs_match: bool,
        ctcss_deci_hz: u16,
    ) {
        // BK4829 RSSI register = (dBm + 160) * 2
        let raw = ((rssi_dbm.clamp(-155, -20) + 160) * 2) as u16;
        self.regs[0x67] = raw & 0x01FF;
        let was_open = (self.regs[0x0C] & (1 << 1)) != 0;
        if carrier {
            self.regs[0x65] = 0x0402;
            self.regs[0x63] = 0x0008;
            self.regs[0x6F] = 0x0038;
            self.regs[0x0C] |= 1 << 1;
            if !was_open {
                self.raise_irq(1 << 2); // INT_SQUELCH_LOST (squelch opened)
            }
        } else {
            self.regs[0x65] = 0x2A18;
            self.regs[0x63] = 0x00C0;
            self.regs[0x6F] = 0x0004;
            self.regs[0x0C] &= !(1 << 1);
            if was_open {
                self.raise_irq(1 << 3); // INT_SQUELCH_FOUND (squelch closed)
            }
        }
        if ctcss_match {
            self.regs[0x0C] |= 1 << 10;
            // BK4829 REG_68[12:0] = detected CTCSS frequency word (hz * 20.64888)
            let word = ((ctcss_deci_hz as u64 * 20_649) / 10_000) as u16;
            self.regs[0x68] = word & 0x1FFF;
            self.raise_irq(1 << 11);
        } else {
            self.regs[0x0C] &= !(1 << 10);
            self.regs[0x68] = 0x8000;
        }
        if dcs_match {
            self.regs[0x0C] |= 1 << 14;
            self.raise_irq(1 << 13);
        } else {
            self.regs[0x0C] &= !(1 << 14);
        }
    }

    pub fn raise_irq(&mut self, mask: u16) {
        self.pending_irq |= mask;
        self.regs[0x0C] |= 0x0001;
    }

    /// True when BK4829 PA + TX DSP are powered on (`REG_30` bits 1 & 9).
    pub fn is_tx_active(&self) -> bool {
        (self.regs[0x30] & 0x0202) == 0x0202
    }

    /// True when `REG_50[15]` master TX audio/tone/FSK mute bit is asserted.
    pub fn is_tx_audio_muted(&self) -> bool {
        (self.regs[0x50] & 0x8000) != 0
    }

    /// Decoded Tone1 DDS frequency in Hz from `REG_71` (`val = hz * 10.3244`).
    pub fn tone1_hz(&self) -> u32 {
        (((self.regs[0x71] & 0x7FFF) as u64 * 10_000) / 103_244) as u32
    }
}

