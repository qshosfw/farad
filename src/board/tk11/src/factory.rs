//! Zero-copy, bounds-validated parsers for Quansheng TK11 factory calibration data.
//!
//! Verified against retail 5.x and 6.x TK11 flash dumps (`0x0A_0000..0x0A_0397`)
//! and stock 5.00.19 disassembly (`uv-tk11-firmware-custom/tk11/docs/tk11-factory-data.md`).
//!
//! All functions are `#![no_std]`, zero-heap, and strictly validate flash bytes before
//! accepting them (corrupted or erased `0xFF` flash falls back cleanly to safe defaults).

/// Factory flash offsets (physical SPI NOR addresses).
pub const SQUELCH_ADDR: u32 = 0x0A_0000;
pub const SQUELCH_BACKUP_ADDR: u32 = 0x0A_0138;
pub const TX_POWER_ADDR: u32 = 0x0A_0270;
pub const BATTERY_ADDR: u32 = 0x0A_02F0;
pub const VOX_OPEN_ADDR: u32 = 0x0A_0300;
pub const VOX_CLOSE_ADDR: u32 = 0x0A_0318;
pub const MIC_GAIN_ADDR: u32 = 0x0A_0330;
pub const XTAL_OFFSET_ADDR: u32 = 0x0A_0338;
pub const AUDIO_GAIN_ADDR: u32 = 0x0A_033C;
pub const HF_IF_ADDR: u32 = 0x0A_0340;
pub const F600M_TABLE_ADDR: u32 = 0x0A_0358;

/// Valid HF superhet intermediate frequency range (`18..=100 MHz`, default `21.4 MHz`).
pub const HF_IF_MIN_HZ: u32 = 18_000_000;
pub const HF_IF_MAX_HZ: u32 = 100_000_000;
pub const HF_IF_DEFAULT_HZ: u32 = 21_400_000;

/// Hardcoded stock 13-band lower edges (Hz) used by TK11 squelch tables (`0x0A_0000`).
pub const SQUELCH_BAND_STARTS_HZ: [u32; 13] = [
    153_000,       // 0: 0.153 - 1.8 MHz (MW/LW)
    1_800_000,     // 1: 1.8 - 18 MHz (HF)
    18_000_000,    // 2: 18 - 32 MHz
    32_000_000,    // 3: 32 - 76 MHz
    108_000_000,   // 4: 108 - 136 MHz (Air)
    136_000_000,   // 5: 136 - 174 MHz (2m VHF)
    174_000_000,   // 6: 174 - 350 MHz
    350_000_000,   // 7: 350 - 400 MHz
    400_000_000,   // 8: 400 - 470 MHz (70cm UHF)
    470_000_000,   // 9: 470 - 580 MHz
    580_000_000,   // 10: 580 - 760 MHz (600M downconverter)
    760_000_000,   // 11: 760 - 1000 MHz
    1_000_000_000, // 12: 1000 - 1160 MHz
];

/// Evaluated BK4829/BK4819N squelch thresholds for a given band and level (`1..=9`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SquelchThresholds {
    pub rssi_open: u8,
    pub rssi_close: u8,
    pub noise_open: u8,
    pub noise_close: u8,
    pub glitch_open: u8,
    pub glitch_close: u8,
}

/// 24-byte factory squelch calibration record for one band (`0x0A_0000 + band * 24`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct FactorySquelchBand {
    pub rssi_open_base: u8,
    pub rssi_open_slope: i8,
    pub rssi_close_base: u8,
    pub rssi_close_slope: i8,
    pub noise_open_base: u8,
    pub noise_open_slope: i8,
    pub noise_close_base: u8,
    pub noise_close_slope: i8,
    pub glitch_open_base: u8,
    pub glitch_open_slope: i8,
    pub glitch_close_base: u8,
    pub glitch_close_slope: i8,
}

impl FactorySquelchBand {
    /// Parse a 24-byte raw slice from `0x0A_0000 + band * 24` and validate levels 1 and 9.
    pub fn parse_and_validate(raw: &[u8]) -> Option<Self> {
        if raw.len() < 12 {
            return None;
        }
        let rec = Self {
            rssi_open_base: raw[0],
            rssi_open_slope: raw[1] as i8,
            rssi_close_base: raw[2],
            rssi_close_slope: raw[3] as i8,
            noise_open_base: raw[4],
            noise_open_slope: raw[5] as i8,
            noise_close_base: raw[6],
            noise_close_slope: raw[7] as i8,
            glitch_open_base: raw[8],
            glitch_open_slope: raw[9] as i8,
            glitch_close_base: raw[10],
            glitch_close_slope: raw[11] as i8,
        };
        // Validate both endpoints (levels 1 and 9) so corrupt/blank flash is rejected.
        rec.eval(1)?;
        rec.eval(9)?;
        Some(rec)
    }

    /// Compute thresholds for squelch level `1..=9` (`threshold = base + slope * level`).
    pub fn eval(&self, level: u8) -> Option<SquelchThresholds> {
        if level == 0 || level > 9 {
            return None;
        }
        let lv = level as i16;
        let calc = |base: u8, slope: i8, max: i16| -> Option<u8> {
            let v = (base as i16) + (slope as i16) * lv;
            if v >= 0 && v <= max {
                Some(v as u8)
            } else {
                None
            }
        };
        let rssi_open = calc(self.rssi_open_base, self.rssi_open_slope, 255)?;
        let rssi_close = calc(self.rssi_close_base, self.rssi_close_slope, 255)?;
        let noise_open = calc(self.noise_open_base, self.noise_open_slope, 127)?;
        let noise_close = calc(self.noise_close_base, self.noise_close_slope, 127)?;
        let glitch_open = calc(self.glitch_open_base, self.glitch_open_slope, 255)?;
        let glitch_close = calc(self.glitch_close_base, self.glitch_close_slope, 255)?;
        // Opening must always be strictly harder than closing.
        if rssi_open <= rssi_close || noise_open >= noise_close || glitch_open >= glitch_close {
            return None;
        }
        Some(SquelchThresholds {
            rssi_open,
            rssi_close,
            noise_open,
            noise_close,
            glitch_open,
            glitch_close,
        })
    }
}

/// Resolve the 13-band squelch index (`0..=12`) for `freq_hz`.
#[inline]
pub const fn squelch_band_index(freq_hz: u32) -> usize {
    let mut idx = 0usize;
    let mut i = 1usize;
    while i < SQUELCH_BAND_STARTS_HZ.len() {
        if freq_hz >= SQUELCH_BAND_STARTS_HZ[i] {
            idx = i;
        }
        i += 1;
    }
    idx
}

/// 16-byte factory TX power record (`0x0A_0270`, bands 2..=9).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct FactoryTxBand {
    pub low: [u8; 3],
    pub mid: [u8; 3],
    pub high: [u8; 3],
    pub pa_gain: u8,
}

/// Discrete TX power steps matching calibrated TK11 VHF/UHF PA behavior.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum TxPowerStep {
    Low1 = 0, // < 20 mW
    Low2 = 1, // ~125 mW
    Low3 = 2, // ~250 mW
    Low4 = 3, // ~500 mW
    Low5 = 4, // ~1 W (factory Low)
    Mid = 5,  // ~4 W (factory Mid)
    High = 6, // ~6-7 W (factory High)
}

impl FactoryTxBand {
    /// Parse and sanity-check a 16-byte factory TX record (e.g. band 5 VHF or band 8 UHF).
    pub fn parse_and_validate(raw: &[u8]) -> Option<Self> {
        if raw.len() < 10 {
            return None;
        }
        let rec = Self {
            low: [raw[0], raw[1], raw[2]],
            mid: [raw[3], raw[4], raw[5]],
            high: [raw[6], raw[7], raw[8]],
            pa_gain: raw[9],
        };
        if rec.pa_gain == 0 || rec.pa_gain > 0x3F {
            return None;
        }
        let mut p = 0;
        while p < 3 {
            let l = rec.low[p];
            let m = rec.mid[p];
            let h = rec.high[p];
            if l < 20 || l > 80 || m <= l || h <= m || h > 200 {
                return None;
            }
            p += 1;
        }
        Some(rec)
    }

    /// Piecewise-linear interpolation of `(bias, gain)` across `[f_low, f_center, f_high]`.
    ///
    /// Accounts for the measured UHF driver saturation between `-24` and `-15 dBm`
    /// (`is_uhf = true` reduces `REG_36<5:0>` gain to `0x00 / 0x02 / 0x04` for Low1..Low3).
    pub fn reg36_params(
        &self,
        freq_hz: u32,
        f_low_hz: u32,
        f_center_hz: u32,
        f_high_hz: u32,
        step: TxPowerStep,
        is_uhf: bool,
    ) -> (u8, u8) {
        let interp = |pts: [u8; 3]| -> u8 {
            if freq_hz <= f_low_hz {
                pts[0]
            } else if freq_hz >= f_high_hz {
                pts[2]
            } else if freq_hz <= f_center_hz {
                let num = (freq_hz - f_low_hz) as i64 * (pts[1] as i64 - pts[0] as i64);
                let den = (f_center_hz - f_low_hz) as i64;
                (pts[0] as i64 + num / den) as u8
            } else {
                let num = (freq_hz - f_center_hz) as i64 * (pts[2] as i64 - pts[1] as i64);
                let den = (f_high_hz - f_center_hz) as i64;
                (pts[1] as i64 + num / den) as u8
            }
        };

        let low_b = interp(self.low);
        let mid_b = interp(self.mid);
        let high_b = interp(self.high);
        let max_g = self.pa_gain.min(0x3F);

        let (bias, gain) = match (step, is_uhf) {
            (TxPowerStep::Low1, false) => (((low_b as u16) * 64 / 100) as u8, max_g),
            (TxPowerStep::Low2, false) => (((low_b as u16) * 74 / 100) as u8, max_g),
            (TxPowerStep::Low3, false) => (((low_b as u16) * 81 / 100) as u8, max_g),
            (TxPowerStep::Low4, false) => (((low_b as u16) * 91 / 100) as u8, max_g),
            (TxPowerStep::Low1, true) => (((low_b as u16) * 50 / 100) as u8, 0x00),
            (TxPowerStep::Low2, true) => (((low_b as u16) * 50 / 100) as u8, 0x02.min(max_g)),
            (TxPowerStep::Low3, true) => (((low_b as u16) * 50 / 100) as u8, 0x04.min(max_g)),
            (TxPowerStep::Low4, true) => (((low_b as u16) * 75 / 100) as u8, max_g),
            (TxPowerStep::Low5, _) => (low_b, max_g),
            (TxPowerStep::Mid, _) => (mid_b, max_g),
            (TxPowerStep::High, _) => (high_b, max_g),
        };
        (bias.min(high_b), gain.min(max_g))
    }

    /// Encode `(bias, gain)` into the BK4829 `REG_36` TX power register word.
    #[inline(always)]
    pub const fn encode_reg36(bias: u8, gain: u8) -> u16 {
        ((bias as u16) << 8) | 0x0080 | ((gain as u16) & 0x3F)
    }
}

/// Validate the factory HF intermediate frequency word (`0x0A_0340`, units of 10 Hz).
#[inline]
pub const fn parse_hf_if_hz(raw_10hz: u32) -> u32 {
    let Some(hz) = raw_10hz.checked_mul(10) else {
        return HF_IF_DEFAULT_HZ;
    };
    if hz >= HF_IF_MIN_HZ && hz <= HF_IF_MAX_HZ {
        hz
    } else {
        HF_IF_DEFAULT_HZ
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn squelch_band_eval_and_rejection() {
        // Real TK11 400-470 MHz example: base 95, slope +2 => L1=97, L9=113.
        let raw = [
            95u8,
            2u8, // RSSI open: 95 + 2*L
            90u8,
            2u8, // RSSI close: 90 + 2*L
            55u8,
            (-3i8) as u8, // Noise open: 55 - 3*L
            60u8,
            (-3i8) as u8, // Noise close: 60 - 3*L
            35u8,
            (-3i8) as u8, // Glitch open: 35 - 3*L
            45u8,
            (-3i8) as u8, // Glitch close: 45 - 3*L
        ];
        let band = FactorySquelchBand::parse_and_validate(&raw).unwrap();
        let l1 = band.eval(1).unwrap();
        assert_eq!(l1.rssi_open, 97);
        assert_eq!(l1.rssi_close, 92);
        assert_eq!(l1.noise_open, 52);
        assert_eq!(band.eval(9).unwrap().rssi_open, 113);

        // Blank 0xFF flash must be rejected cleanly.
        assert!(FactorySquelchBand::parse_and_validate(&[0xFF; 24]).is_none());
    }

    #[test]
    fn tx_power_interpolation_and_uhf_gain_clamping() {
        let raw = [40u8, 44, 48, 90, 96, 102, 150, 160, 170, 0x3F];
        let band = FactoryTxBand::parse_and_validate(&raw).unwrap();
        // VHF center is 146 MHz (exact midpoint read).
        let (b_mid, g_mid) = band.reg36_params(
            146_000_000,
            136_000_000,
            146_000_000,
            174_000_000,
            TxPowerStep::Mid,
            false,
        );
        assert_eq!((b_mid, g_mid), (96, 0x3F));
        assert_eq!(FactoryTxBand::encode_reg36(b_mid, g_mid), 0x60BF);

        // UHF Low1..Low3 reduce PA gain below driver saturation threshold.
        assert_eq!(
            band.reg36_params(
                435_000_000,
                400_000_000,
                435_000_000,
                470_000_000,
                TxPowerStep::Low1,
                true
            ),
            (22, 0x00)
        );
        assert_eq!(
            band.reg36_params(
                435_000_000,
                400_000_000,
                435_000_000,
                470_000_000,
                TxPowerStep::Low2,
                true
            ),
            (22, 0x02)
        );
        assert_eq!(
            band.reg36_params(
                435_000_000,
                400_000_000,
                435_000_000,
                470_000_000,
                TxPowerStep::Low3,
                true
            ),
            (22, 0x04)
        );
    }

    #[test]
    fn hf_if_validator_falls_back_on_corrupt_flash() {
        assert_eq!(parse_hf_if_hz(0x0020_A760), 21_400_000);
        assert_eq!(parse_hf_if_hz(0xFFFF_FFFF), 21_400_000);
        assert_eq!(parse_hf_if_hz(0), 21_400_000);
    }
}
