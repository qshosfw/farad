//! Board-provided power supply & battery pack specifications.
//!
//! Portable drivers (`drivers::battery`) and firmware services consume [`PowerSpec`]
//! from the active board/platform layer rather than hardcoding cell counts, voltage
//! cutoffs, ADC divider constants, or radio-specific mAh pack lists.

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

/// Declarative battery pack option supported by a board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryPackSpec {
    /// Stable storage/config ID matching `BatteryConfig::battery_type`.
    pub id: u8,
    /// Nominal capacity in mAh (`0` for external DC eliminator).
    pub capacity_mah: u16,
    /// Nominal pack voltage in mV (e.g. `7400` for 2S Li-ion, `3700` for 1S).
    pub nominal_mv: u16,
    /// Typical pack internal resistance in mΩ for TX sag estimation.
    pub internal_res_mohm: u16,
    /// Cell chemistry.
    pub chemistry: BatteryChemistry,
    /// Short user-facing label (e.g. `"1600 mAh"`, `"External"`).
    pub label: &'static str,
}

/// Complete compile-time power & battery hardware specification provided by a board crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PowerSpec {
    pub source: PowerSource,
    pub cells: u8,
    pub nominal_mv: u16,
    pub warn_mv: u16,
    pub shut_mv: u16,
    pub warn_min_mv: u16,
    pub warn_max_mv: u16,
    pub shut_min_mv: u16,
    pub shut_max_mv: u16,
    /// Default ADC calibration constant (counts @ nominal reference voltage) before factory calib.
    pub default_calib_const: u16,
    /// Default 6-point battery ADC calibration curve before factory calib is loaded.
    pub default_calib_curve: [u16; 6],
    /// Default battery pack ID (`BatteryConfig::battery_type`) for this board.
    pub default_pack_id: u8,
    /// Ordered list of battery packs physically supported by this board.
    pub packs: &'static [BatteryPackSpec],
}

impl PowerSpec {
    #[inline(always)]
    pub const fn is_external_only(&self) -> bool {
        matches!(self.source, PowerSource::ExternalDc)
    }

    #[inline(always)]
    pub const fn clamp_warn_mv(&self, mv: u16) -> u16 {
        if mv >= self.warn_min_mv && mv <= self.warn_max_mv {
            mv
        } else {
            self.warn_mv
        }
    }

    #[inline(always)]
    pub const fn clamp_shut_mv(&self, mv: u16) -> u16 {
        if mv >= self.shut_min_mv && mv <= self.shut_max_mv {
            mv
        } else {
            self.shut_mv
        }
    }

    #[inline]
    pub fn pack_by_id(&self, id: u8) -> Option<&'static BatteryPackSpec> {
        let mut i = 0;
        while i < self.packs.len() {
            if self.packs[i].id == id {
                return Some(&self.packs[i]);
            }
            i += 1;
        }
        None
    }
}
