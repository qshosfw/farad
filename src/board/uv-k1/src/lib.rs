//! Quansheng UV-K1 / UV-K5 v3 (`PY32F071xB`) Board Support Package.
//!
//! Symmetric peer to `bsp-uv-k10pro` and `bsp-tk11`; contains only UV-K1/K5v3
//! pinout, calibration slot table, and orthogonal hardware capabilities.

#![no_std]

pub mod pins;

use kern_platform_traits::caps::{HwCaps, IoCaps, RfCaps};
use kern_platform_traits::power::{BatteryChemistry, BatteryPackSpec, PowerSource, PowerSpec};

pub const BOARD_NAME: &str = "Quansheng UV-K1";
pub const HW_PROFILE_ID: u8 = 0x01;
pub const DEFAULT_MODEL_ID: u8 = 0;
pub const DEFAULT_MODEL_NAME: [u8; 12] = *b"UV-K1       ";
pub const BOOTLOADER_SIZE_BYTES: u32 = 10_240;
pub const APP_VTOR_BASE: u32 = 0x0800_2800;

/// Battery packs physically supported by UV-K1 / UV-K5 v3 family.
pub const BATTERY_PACKS: &[BatteryPackSpec] = &[
    BatteryPackSpec {
        id: 0,
        capacity_mah: 1600,
        nominal_mv: 7400,
        internal_res_mohm: 180,
        chemistry: BatteryChemistry::LiIon2S,
        label: "1600 mAh",
    },
    BatteryPackSpec {
        id: 1,
        capacity_mah: 2200,
        nominal_mv: 7400,
        internal_res_mohm: 150,
        chemistry: BatteryChemistry::LiIon2S,
        label: "2200 mAh",
    },
    BatteryPackSpec {
        id: 2,
        capacity_mah: 3500,
        nominal_mv: 7400,
        internal_res_mohm: 120,
        chemistry: BatteryChemistry::LiIon2S,
        label: "3500 mAh",
    },
    BatteryPackSpec {
        id: 3,
        capacity_mah: 1500,
        nominal_mv: 7400,
        internal_res_mohm: 190,
        chemistry: BatteryChemistry::LiIon2S,
        label: "1500 mAh",
    },
    BatteryPackSpec {
        id: 4,
        capacity_mah: 2500,
        nominal_mv: 7400,
        internal_res_mohm: 140,
        chemistry: BatteryChemistry::LiIon2S,
        label: "2500 mAh",
    },
    BatteryPackSpec {
        id: 5,
        capacity_mah: 0,
        nominal_mv: 7400,
        internal_res_mohm: 0,
        chemistry: BatteryChemistry::External,
        label: "External",
    },
];

/// Board-level power & battery calibration specification for UV-K1 / UV-K5 v3.
pub const POWER_SPEC: PowerSpec = PowerSpec {
    source: PowerSource::Battery,
    cells: 2,
    nominal_mv: 7400,
    warn_mv: 6800,
    shut_mv: 6300,
    warn_min_mv: 6400,
    warn_max_mv: 7100,
    shut_min_mv: 6000,
    shut_max_mv: 6500,
    default_calib_const: 2227,
    default_calib_curve: [1438, 2050, 2138, 2227, 2314, 2600],
    default_pack_id: 0,
    packs: BATTERY_PACKS,
};

/// Orthogonal RF + I/O capabilities of the UV-K1 / UV-K5 v3 hardware.
pub const HW_CAPS: HwCaps = HwCaps::new(
    RfCaps::VHF_UHF
        .union(RfCaps::WFM_RX)
        .union(RfCaps::AM_RX)
        .union(RfCaps::FSK_MODEM),
    IoCaps::USB_DEVICE
        .union(IoCaps::UART_HOST)
        .union(IoCaps::TORCH)
        .union(IoCaps::VOLUME_POT),
);
