//! Quansheng UV-K1 / UV-K5 v3 (`PY32F071xB`) Board Support Package.
//!
//! Symmetric peer to `bsp-uv-k10pro` and `bsp-tk11`; contains only UV-K1/K5v3
//! pinout, calibration slot table, and orthogonal hardware capabilities.

#![no_std]

pub mod pins;

use abi::platform::{BoardCapabilities, TargetGeometry};
use kern_platform_traits::caps::{HwCaps, IoCaps, RfCaps};
use kern_platform_traits::power::{BatteryChemistry, PowerSource, PowerSpec};
use kern_platform_traits::radio::{ChainId, RfBackendKind, RfChainDescriptor, RfTopology, rf_cap};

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

/// Declarative 64-byte ABI target geometry owned by the UV-K1 / UV-K5 v3 BSP.
pub const TARGET_GEOMETRY: TargetGeometry = TargetGeometry {
    size: 64,
    arch_id: TargetGeometry::ARCH_THUMB_V6M,
    mcu_id: 1,
    board_id: 0x0101,
    hw_rev: 1,
    app_flash_base: APP_VTOR_BASE,
    app_flash_limit: 0x0802_0000,
    kboot_base: 0x0801_E800,
    flash_page_bytes: 256,
    sram_size_kb: 16,
    ext_storage_kb: 2048,
    display_w: 128,
    display_h: 64,
    display_mode: TargetGeometry::DISP_MONO_1BPP,
    key_layout: 0x44,
    reserved: 0,
    rf_caps: TargetGeometry::RF_VHF_UHF
        | TargetGeometry::RF_WFM_RX
        | TargetGeometry::RF_AM_RX
        | TargetGeometry::RF_FSK_MODEM
        | TargetGeometry::RF_FREQ_COUNTER,
    io_caps: TargetGeometry::IO_USB_CDC
        | TargetGeometry::IO_UART_KPLUG
        | TargetGeometry::IO_TORCH_LED
        | TargetGeometry::IO_VOLUME_POT,
    board_tag: *b"UVK1\0\0\0\0",
    pad: [0; 12],
};

/// Declarative 32-byte ABI board capability descriptor owned by the UV-K1 BSP.
pub const BOARD_CAPS: BoardCapabilities = BoardCapabilities {
    schema_ver: 1,
    isa_id: BoardCapabilities::ISA_ARMV6M,
    rf_chains: 2,
    display_format: TargetGeometry::DISP_MONO_1BPP,
    board_id: 0x0101,
    display_width: 128,
    display_height: 64,
    input_flags: 0x0003,
    rf_mode_mask: 0x007F,
    tx_safety_flags: BoardCapabilities::TX_SAFE_PA_DEFAULT_OFF
        | BoardCapabilities::TX_SAFE_BOOT_PTT_LOCKOUT
        | BoardCapabilities::TX_SAFE_PVD_QUENCH,
    declared_features: BoardCapabilities::FEAT_RF_TRANSCEIVER
        | BoardCapabilities::FEAT_BROADCAST_FM
        | BoardCapabilities::FEAT_USB_CDC,
    internal_flash_kb: 128,
    sram_kb: 16,
    ext_flash_kb: 2048,
    _reserved: 0,
};

/// Zero-sized platform-agnostic RF topology descriptor for Quansheng UV-K1 / UV-K5 v3.
///
/// Single `BK4829` transceiver + `BK1080` broadcast WFM tuner; compiles to 0 B Flash overhead.
pub struct UvK1Topology;

impl RfTopology for UvK1Topology {
    const CHAINS: &'static [RfChainDescriptor] = &[
        RfChainDescriptor {
            id: ChainId(0),
            kind: RfBackendKind::Transceiver,
            caps: rf_cap::RX | rf_cap::TX | rf_cap::FREQ_COUNTER,
            min_hz: 18_000_000,
            max_hz: 1_300_000_000,
            reserved: 0,
        },
        RfChainDescriptor {
            id: ChainId(1),
            kind: RfBackendKind::BroadcastFm,
            caps: rf_cap::RX | rf_cap::WFM,
            min_hz: 64_000_000,
            max_hz: 108_000_000,
            reserved: 0,
        },
    ];
    const SIMULTANEOUS_RX: bool = false;
    const HAS_AUX_LO: bool = false;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topology_is_single_chain_direct() {
        assert!(!UvK1Topology::SIMULTANEOUS_RX);
        assert!(!UvK1Topology::HAS_AUX_LO);
        assert!(!UvK1Topology::DUAL_PTT);
        assert_eq!(UvK1Topology::CHAINS.len(), 2);
        assert_eq!(UvK1Topology::FREQ_COUNTER_CHAIN, Some(ChainId(0)));
    }
}
