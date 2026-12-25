//! Si4732-A10 All-Band AM/FM/SW/LW/SSB Receiver I2C Slave (`U600` on UV-K10 Pro).
//!
//! Shares `I2C1` (`PB8`/`PB9`) with `BK1080` at 7-bit address `0x11` (`0x22` write / `0x23` read).
//! Models `POWER_UP`, `GET_REV`, `FM_TUNE_FREQ`, `AM_TUNE_FREQ`, `FM_RSQ_STATUS`, `AM_RSQ_STATUS`,
//! `GPO_CTL` (`GPO2` = `AM_EN` HF LNA gate), and `SET_PROPERTY`/`GET_PROPERTY`.

#[derive(Clone, Debug)]
pub struct Si4732Chip {
    pub powered: bool,
    pub mode: u8, // 0=FM, 1=AM/SW/LW/SSB
    pub tuned_freq_khz: u32,
    pub rssi_dbuv: u8,
    pub snr_db: u8,
    pub gpo2_am_en: bool,
    pub ssb_loaded: bool,
    cmd_buf: Vec<u8>,
    resp_buf: Vec<u8>,
    resp_idx: usize,
    // Minimal bit-bang I2C state
    scl: bool,
    sda_in: bool,
    sda_out: bool,
    active: bool,
    bit_idx: u8,
    cur_byte: u8,
    phase: u8, // 0=addr, 1=write_cmd, 2=read_resp
}

impl Si4732Chip {
    pub const I2C_ADDR_7BIT: u8 = 0x11;

    pub fn new() -> Self {
        Self {
            powered: false,
            mode: 1,
            tuned_freq_khz: 7_074, // 40m FT8 default
            rssi_dbuv: 12,
            snr_db: 4,
            gpo2_am_en: false,
            ssb_loaded: false,
            cmd_buf: Vec::with_capacity(16),
            resp_buf: vec![0x80], // CTS=1 ready
            resp_idx: 0,
            scl: true,
            sda_in: true,
            sda_out: true,
            active: false,
            bit_idx: 0,
            cur_byte: 0,
            phase: 0,
        }
    }

    pub fn sda_level(&self) -> bool {
        self.sda_out
    }

    pub fn mode_name(&self) -> &'static str {
        if !self.powered {
            "OFF"
        } else if self.mode == 0 {
            "FM"
        } else if self.ssb_loaded {
            "SSB"
        } else {
            "AM"
        }
    }

    fn update_signal(&mut self) {
        const HF_STATIONS: &[(u32, u8, u8)] = &[
            (1_990, 42, 18),   // 160m CW beacon
            (3_573, 48, 22),   // 80m FT8
            (5_000, 56, 28),   // WWV 5 MHz
            (7_074, 62, 32),   // 40m FT8
            (10_000, 60, 30),  // WWV 10 MHz
            (14_074, 64, 34),  // 20m FT8
            (14_200, 52, 24),  // 20m SSB calling
            (15_000, 58, 28),  // WWV 15 MHz
        ];
        if self.mode == 1 {
            let mut best_rssi = 10u8;
            let mut best_snr = 2u8;
            for &(freq, rssi, snr) in HF_STATIONS {
                if self.tuned_freq_khz.abs_diff(freq) <= 3 {
                    let boost = if self.gpo2_am_en { 10 } else { 0 };
                    best_rssi = rssi.saturating_add(boost).min(90);
                    best_snr = snr;
                    break;
                }
            }
            self.rssi_dbuv = best_rssi;
            self.snr_db = best_snr;
        } else {
            self.rssi_dbuv = 24;
            self.snr_db = 10;
        }
    }

    fn exec_cmd(&mut self) {
        if self.cmd_buf.is_empty() {
            return;
        }
        let op = self.cmd_buf[0];
        self.resp_buf.clear();
        self.resp_idx = 0;
        match op {
            0x01 => {
                // POWER_UP
                self.powered = true;
                self.mode = self.cmd_buf.get(1).copied().unwrap_or(0x11) & 0x0F;
                self.update_signal();
                self.resp_buf.push(0x80);
            }
            0x11 => {
                // POWER_DOWN
                self.powered = false;
                self.gpo2_am_en = false;
                self.resp_buf.push(0x80);
            }
            0x10 => {
                // GET_REV -> CTS, PN=0x20 (Si4732), FW="30", PATCH, CMP="40", CHIPREV='A'
                self.resp_buf.extend_from_slice(&[
                    0x80, 0x20, b'3', b'0', 0x00, 0x00, b'4', b'0', b'A',
                ]);
            }
            0x20 if self.cmd_buf.len() >= 4 => {
                // FM_TUNE_FREQ (10 kHz units)
                let f10 = u16::from_be_bytes([self.cmd_buf[2], self.cmd_buf[3]]) as u32;
                self.mode = 0;
                self.tuned_freq_khz = f10 * 10;
                self.update_signal();
                self.resp_buf.push(0x81); // CTS | STCINT
            }
            0x40 if self.cmd_buf.len() >= 4 => {
                // AM_TUNE_FREQ (1 kHz units)
                let f_khz = u16::from_be_bytes([self.cmd_buf[2], self.cmd_buf[3]]) as u32;
                self.mode = 1;
                self.tuned_freq_khz = f_khz;
                self.update_signal();
                self.resp_buf.push(0x81);
            }
            0x23 | 0x43 => {
                // FM_RSQ_STATUS / AM_RSQ_STATUS
                self.resp_buf.extend_from_slice(&[
                    0x80,
                    0x01,
                    0x01,
                    0x00,
                    self.rssi_dbuv,
                    self.snr_db,
                    0x00,
                    0x00,
                ]);
            }
            0x81 if self.cmd_buf.len() >= 2 => {
                // GPO_CTL: bit 2 = GPO2 (AM_EN HF LNA)
                self.gpo2_am_en = (self.cmd_buf[1] & (1 << 2)) != 0;
                self.update_signal();
                self.resp_buf.push(0x80);
            }
            _ => {
                // ACK any other command/property write with CTS=1
                self.resp_buf.push(0x80);
            }
        }
        self.cmd_buf.clear();
    }

    pub fn on_pins(&mut self, scl: bool, sda: bool) {
        if self.scl && scl && self.sda_in && !sda {
            // START
            self.active = true;
            self.bit_idx = 0;
            self.cur_byte = 0;
            self.phase = 0;
            self.sda_out = true;
        } else if self.scl && scl && !self.sda_in && sda {
            // STOP
            if self.phase == 1 && !self.cmd_buf.is_empty() {
                self.exec_cmd();
            }
            self.active = false;
            self.sda_out = true;
        } else if self.active && !self.scl && scl {
            if self.phase == 2 {
                if self.bit_idx < 8 {
                    let b = self.resp_buf.get(self.resp_idx).copied().unwrap_or(0);
                    self.sda_out = ((b >> (7 - self.bit_idx)) & 1) != 0;
                    self.bit_idx += 1;
                } else {
                    self.sda_out = true;
                    self.bit_idx = 0;
                    self.resp_idx = self.resp_idx.saturating_add(1);
                }
            } else if self.bit_idx < 8 {
                self.cur_byte = (self.cur_byte << 1) | u8::from(sda);
                self.bit_idx += 1;
                if self.bit_idx == 8 {
                    self.sda_out = match self.phase {
                        0 => (self.cur_byte >> 1) != Self::I2C_ADDR_7BIT,
                        _ => false,
                    };
                }
            } else {
                self.sda_out = true;
                self.bit_idx = 0;
                match self.phase {
                    0 => {
                        if (self.cur_byte >> 1) == Self::I2C_ADDR_7BIT {
                            self.phase = if (self.cur_byte & 1) != 0 { 2 } else { 1 };
                            if self.phase == 1 {
                                self.cmd_buf.clear();
                            } else {
                                self.resp_idx = 0;
                            }
                        } else {
                            self.active = false;
                        }
                    }
                    1 => {
                        if self.cmd_buf.len() < 16 {
                            self.cmd_buf.push(self.cur_byte);
                        }
                    }
                    _ => {}
                }
                self.cur_byte = 0;
            }
        }
        self.scl = scl;
        self.sda_in = sda;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn i2c_start(s: &mut Si4732Chip) {
        s.on_pins(true, true);
        s.on_pins(true, false);
        s.on_pins(false, false);
    }

    fn i2c_stop(s: &mut Si4732Chip) {
        s.on_pins(false, false);
        s.on_pins(true, false);
        s.on_pins(true, true);
    }

    fn i2c_write_byte(s: &mut Si4732Chip, byte: u8) -> bool {
        for i in (0..8).rev() {
            let bit = ((byte >> i) & 1) != 0;
            s.on_pins(false, bit);
            s.on_pins(true, bit);
        }
        // Sample ACK driven by slave immediately after 8th rising edge (while SCL goes low/high)
        s.on_pins(false, true);
        let ack = !s.sda_level();
        s.on_pins(true, true);
        s.on_pins(false, true);
        ack
    }

    fn i2c_read_byte(s: &mut Si4732Chip) -> u8 {
        let mut out = 0u8;
        for _ in 0..8 {
            s.on_pins(false, true);
            s.on_pins(true, true);
            out = (out << 1) | u8::from(s.sda_level());
        }
        s.on_pins(false, false);
        s.on_pins(true, false);
        out
    }

    #[test]
    fn si4732_i2c_power_up_tune_and_gpo2_lna() {
        let mut chip = Si4732Chip::new();
        // POWER_UP in AM mode
        i2c_start(&mut chip);
        assert!(i2c_write_byte(&mut chip, 0x22));
        i2c_write_byte(&mut chip, 0x01);
        i2c_write_byte(&mut chip, 0x11);
        i2c_stop(&mut chip);
        assert!(chip.powered);

        // GET_REV
        i2c_start(&mut chip);
        i2c_write_byte(&mut chip, 0x22);
        i2c_write_byte(&mut chip, 0x10);
        i2c_stop(&mut chip);
        i2c_start(&mut chip);
        assert!(i2c_write_byte(&mut chip, 0x23));
        assert_eq!(i2c_read_byte(&mut chip), 0x80); // CTS
        assert_eq!(i2c_read_byte(&mut chip), 0x20); // PN = Si4732
        i2c_stop(&mut chip);

        // AM_TUNE_FREQ 7074 kHz (40m FT8)
        i2c_start(&mut chip);
        i2c_write_byte(&mut chip, 0x22);
        for b in [0x40u8, 0x00, 0x1B, 0xA2] {
            i2c_write_byte(&mut chip, b);
        }
        i2c_stop(&mut chip);
        assert_eq!(chip.tuned_freq_khz, 7_074);
        let rssi_off = chip.rssi_dbuv;

        // GPO_CTL GPO2=1 boosts HF AM_EN LNA
        i2c_start(&mut chip);
        i2c_write_byte(&mut chip, 0x22);
        i2c_write_byte(&mut chip, 0x81);
        i2c_write_byte(&mut chip, 1 << 2);
        i2c_stop(&mut chip);
        assert!(chip.gpo2_am_en);
        assert!(chip.rssi_dbuv > rssi_off);
    }
}
