//! BK1080 I2C broadcast FM receiver register model.

/// BK1080 Broadcast FM Receiver (64–108 MHz) I2C slave on `PF5` (`FM_SCL`) / `PF6` (`FM_SDA`),
/// 7-bit address `0x40` (`0x80` write / `0x81` read) with virtual FM broadcast stations.
#[derive(Clone)]
pub struct Bk1080Chip {
    pub regs: [u16; 32],
    scl: bool,
    sda_in: bool,
    sda_out: bool,
    active: bool,
    bit_idx: u8,
    cur_byte: u8,
    phase: u8, // 0=addr, 1=reg, 2=w_hi, 3=w_lo, 4=r_hi, 5=r_lo
    reg_idx: usize,
    pending_hi: u8,
}

impl Bk1080Chip {
    pub fn new() -> Self {
        let mut regs = [0u16; 32];
        regs[0x00] = 0x1080; // Device ID
        regs[0x01] = 0x1080; // Chip ID
        regs[0x05] = 0x0A1F; // Default 87.5-108 MHz, 100 kHz spacing, max vol
        regs[0x0A] = 0x4012; // STC=1, baseline RSSI
        Self {
            regs,
            scl: true,
            sda_in: true,
            sda_out: true,
            active: false,
            bit_idx: 0,
            cur_byte: 0,
            phase: 0,
            reg_idx: 0,
            pending_hi: 0,
        }
    }

    pub fn sda_level(&self) -> bool {
        self.sda_out
    }

    /// Tuned FM broadcast frequency in kHz (standard 87.5 MHz + `ch * 100 kHz`).
    pub fn tuned_khz(&self) -> u32 {
        let ch = (self.regs[0x03] & 0x03FF) as u32;
        let band = (self.regs[0x05] >> 6) & 0x03;
        let base_khz = match band {
            0 => 87_500,
            1 => 76_000,
            2 => 76_000,
            _ => 64_000,
        };
        let step_khz = match (self.regs[0x05] >> 4) & 0x03 {
            0 => 200,
            1 => 100,
            _ => 50,
        };
        base_khz + ch * step_khz
    }

    pub fn rssi(&self) -> u8 {
        (self.regs[0x0A] & 0x007F) as u8
    }

    pub fn stereo(&self) -> bool {
        (self.regs[0x0A] & 0x0100) != 0
    }

    fn update_fm_status(&mut self) {
        const FM_STATIONS_KHZ: &[u32] = &[88_500, 93_300, 98_100, 101_500, 104_300, 107_700];
        let tuned = self.tuned_khz();
        let mut rssi: u16 = 8;
        let mut stereo = false;
        for &st in FM_STATIONS_KHZ {
            let d = tuned.abs_diff(st);
            if d == 0 {
                rssi = 58;
                stereo = true;
                break;
            } else if d <= 100 {
                rssi = rssi.max(32);
            }
        }
        // REG_0A: bit 14 = STC (Seek/Tune Complete), bit 8 = Stereo, bits [6:0] = RSSI
        self.regs[0x0A] = (1 << 14) | (if stereo { 1 << 8 } else { 0 }) | (rssi & 0x7F);
        self.regs[0x0B] = self.regs[0x03] & 0x03FF; // READCHAN
    }

    pub fn on_pins(&mut self, scl: bool, sda: bool) {
        // I2C START: SDA falling while SCL high
        if self.scl && scl && self.sda_in && !sda {
            self.active = true;
            self.bit_idx = 0;
            self.cur_byte = 0;
            self.phase = 0;
            self.sda_out = true;
        } else if self.scl && scl && !self.sda_in && sda {
            // I2C STOP: SDA rising while SCL high
            self.active = false;
            self.sda_out = true;
        } else if self.active && !self.scl && scl {
            // Rising edge of SCL
            if self.phase == 4 || self.phase == 5 {
                // Master reading from BK1080
                if self.bit_idx < 8 {
                    let val = self.regs[self.reg_idx & 31];
                    let byte = if self.phase == 4 { (val >> 8) as u8 } else { (val & 0xFF) as u8 };
                    self.sda_out = ((byte >> (7 - self.bit_idx)) & 1) != 0;
                    self.bit_idx += 1;
                } else {
                    self.sda_out = true;
                    self.bit_idx = 0;
                    if self.phase == 4 {
                        self.phase = 5;
                    } else {
                        self.reg_idx = (self.reg_idx + 1) & 31;
                        self.phase = 4;
                    }
                }
            } else if self.bit_idx < 8 {
                self.cur_byte = (self.cur_byte << 1) | u8::from(sda);
                self.bit_idx += 1;
                if self.bit_idx == 8 {
                    // ACK bit on 9th clock
                    self.sda_out = match self.phase {
                        0 => (self.cur_byte & 0xFE) != 0x80, // ACK only for 0x80/0x81
                        _ => false,
                    };
                }
            } else {
                // 9th clock completed
                self.sda_out = true;
                self.bit_idx = 0;
                match self.phase {
                    0 => {
                        if (self.cur_byte & 0xFE) == 0x80 {
                            self.phase = if (self.cur_byte & 1) != 0 { 4 } else { 1 };
                        } else {
                            self.active = false;
                        }
                    }
                    1 => {
                        self.reg_idx = ((self.cur_byte >> 1) & 31) as usize;
                        self.phase = if (self.cur_byte & 1) != 0 { 4 } else { 2 };
                    }
                    2 => {
                        self.pending_hi = self.cur_byte;
                        self.phase = 3;
                    }
                    3 => {
                        let v = ((self.pending_hi as u16) << 8) | (self.cur_byte as u16);
                        self.regs[self.reg_idx & 31] = v;
                        if self.reg_idx == 0x03 {
                            self.update_fm_status();
                        }
                        self.reg_idx = (self.reg_idx + 1) & 31;
                        self.phase = 2;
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

