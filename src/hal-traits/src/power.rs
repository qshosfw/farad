//! Pure compile-time board power & battery specifications (`0 B` `.rodata`, `0` runtime loops).
//!
//! All fields are plain `Copy` scalars with no pointers, slices, or strings, and every
//! helper is `#[inline(always)] const fn`. When accessed from a `const BOARD_SPEC`, LLVM
//! constant-folds every bound, mask, and default straight into Thumb-1 immediates.

/// Primary power supply topology of the radio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PowerSource {
    /// Rechargeable battery pack (handheld / portable).
    Battery = 0,
    /// Fixed external DC supply (mobile / base station; no battery pack).
    ExternalDc = 1,
}

/// Supported battery cell chemistry families.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum BatteryChemistry {
    LiIon2S = 0,
    LiIon1S = 1,
    LiFePo4 = 2,
    NiMh = 3,
    External = 4,
}

/// Pure compile-time power & battery hardware specification provided by a board crate.
///
/// Zero pointers, zero strings, zero slices — constant-folds completely at compile time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PowerSpec {
    pub source: PowerSource,
    pub chemistry: BatteryChemistry,
    pub cells: u8,
    /// Bitmask of supported `BatteryConfig::battery_type` IDs (`bit i` = pack ID `i`).
    pub pack_mask: u8,
    pub default_pack_id: u8,
    pub nominal_mv: u16,
    pub warn_mv: u16,
    pub shut_mv: u16,
    pub warn_min_mv: u16,
    pub warn_max_mv: u16,
    pub shut_min_mv: u16,
    pub shut_max_mv: u16,
    /// Default ADC calibration constant (counts @ nominal reference voltage) before factory calib.
    pub default_calib_const: u16,
    /// Typical pack internal resistance in mΩ for TX sag estimation.
    pub default_internal_res_mohm: u16,
}

impl PowerSpec {
    #[inline(always)]
    pub const fn is_external_only(self) -> bool {
        matches!(self.source, PowerSource::ExternalDc)
    }

    #[inline(always)]
    pub const fn supports_pack(self, id: u8) -> bool {
        id < 8 && ((self.pack_mask >> id) & 1) != 0
    }

    #[inline(always)]
    pub const fn clamp_warn_mv(self, mv: u16) -> u16 {
        if mv >= self.warn_min_mv && mv <= self.warn_max_mv {
            mv
        } else {
            self.warn_mv
        }
    }

    #[inline(always)]
    pub const fn clamp_shut_mv(self, mv: u16) -> u16 {
        if mv >= self.shut_min_mv && mv <= self.shut_max_mv {
            mv
        } else {
            self.shut_mv
        }
    }
}
