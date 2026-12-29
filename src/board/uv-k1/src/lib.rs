//! Quansheng UV-K1 / UV-K5 v3 (`PY32F071xB`) Board Support Package.
//!
//! Symmetric peer to `bsp-uv-k10pro` and `bsp-tk11`; contains only UV-K1/K5v3
//! pinout, calibration slot table, and orthogonal hardware capabilities.

#![no_std]

pub mod pins;

use kern_platform_traits::caps::{HwCaps, IoCaps, RfCaps};
use kern_platform_traits::power::{BatteryChemistry, PowerSource, PowerSpec};

pub const BOARD_NAME: &str = "Quansheng UV-K1";
pub const HW_PROFILE_ID: u8 = 0x01;
pub const DEFAULT_MODEL_ID: u8 = 0;
pub const DEFAULT_MODEL_NAME: [u8; 12] = *b"UV-K1       ";
pub const BOOTLOADER_SIZE_BYTES: u32 = 10_240;
pub const APP_VTOR_BASE: u32 = 0x0800_2800;

/// Pure compile-time power & battery specification for UV-K1 / UV-K5 v3 (`0 B` `.rodata`).
pub const POWER_SPEC: PowerSpec = PowerSpec {
    source: PowerSource::Battery,
    chemistry: BatteryChemistry::LiIon2S,
    cells: 2,
    pack_mask: 0b0011_1111, // 1600/2200/3500/1500/2500 mAh + External
    default_pack_id: 0,
    nominal_mv: 7400,
    warn_mv: 6800,
    shut_mv: 6300,
    warn_min_mv: 6400,
    warn_max_mv: 7100,
    shut_min_mv: 6000,
    shut_max_mv: 6500,
    default_calib_const: 2227,
    default_internal_res_mohm: 180,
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
