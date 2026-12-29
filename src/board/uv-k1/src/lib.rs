//! Quansheng UV-K1 / UV-K5 v3 (`PY32F071xB`) Board Support Package.
//!
//! Symmetric peer to `bsp-uv-k10pro` and `bsp-tk11`; contains only UV-K1/K5v3
//! pinout, calibration slot table, and orthogonal hardware capabilities.

#![no_std]

pub mod pins;

use kern_platform_traits::caps::{HwCaps, IoCaps, RfCaps};

pub const BOARD_NAME: &str = "Quansheng UV-K1";
pub const BOOTLOADER_SIZE_BYTES: u32 = 10_240;
pub const APP_VTOR_BASE: u32 = 0x0800_2800;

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
