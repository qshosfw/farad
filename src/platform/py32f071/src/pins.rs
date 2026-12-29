//! Compile-time board pinout & capability selection across peer PY32F071 board crates.
//!
//! Marketing variants sharing an identical PCB/bootloader contract (such as UV-K1 and UV-K5v3)
//! share a single board crate (`bsp-uv-k1`) so firmware images remain unified without needless splits.

#[cfg(not(feature = "target_k10pro"))]
pub use bsp_uv_k1::pins::*;

#[cfg(feature = "target_k10pro")]
pub use bsp_uv_k10pro::pins::*;

/// Compact compile-time hardware capability summary exposed to upper layers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoardSpec {
    /// Internal OEM/USB reference model code (`"K1"` for K1/K5v3 family, `"K8"` for K10 Pro).
    pub internal_model_id: &'static str,
    /// User-facing USB / product name (`"Quansheng UV-K1"` vs `"Quansheng UV-K10 Pro"`).
    pub usb_product_default: &'static str,
    /// RigWire HELLO hardware profile identifier.
    pub hw_profile_id: u8,
    /// Default `SystemConfig::model` index for this board.
    pub default_model_id: u8,
    /// Default 12-byte space-padded model name for `SystemConfig::custom_model`.
    pub default_model_name: [u8; 12],
    /// MCU display name (from platform layer, never hardcoded in firmware).
    pub mcu_name: &'static str,
    /// MCU SRAM capacity in KiB (from platform layer).
    pub sram_kb: u16,
    /// Orthogonal RF + I/O capability bitmask pair.
    pub hw_caps: kern_platform_traits::caps::HwCaps,
    /// Board-provided power supply, voltage bounds & supported battery pack bitmask (`Copy`, `0 B` `.rodata`).
    pub power: kern_platform_traits::power::PowerSpec,
    pub has_flashlight: bool,
    pub has_rgb_backlight: bool,
    pub has_coproc: bool,
    pub has_gnss: bool,
    pub has_extra_key_row: bool,
    pub flash_base: u32,
    pub factory_cert_addr: usize,
    pub factory_calib_slots: &'static [calib::FactoryCalibSlot],
}

/// Resolved hardware profile for the active target.
pub const BOARD_SPEC: BoardSpec = BoardSpec {
    internal_model_id: if cfg!(feature = "target_k10pro") {
        "K8"
    } else {
        "K1"
    },
    usb_product_default: if cfg!(feature = "target_k10pro") {
        "Quansheng UV-K10 Pro"
    } else {
        "Quansheng UV-K1"
    },
    #[cfg(feature = "target_k10pro")]
    hw_profile_id: bsp_uv_k10pro::HW_PROFILE_ID,
    #[cfg(not(feature = "target_k10pro"))]
    hw_profile_id: bsp_uv_k1::HW_PROFILE_ID,
    #[cfg(feature = "target_k10pro")]
    default_model_id: bsp_uv_k10pro::DEFAULT_MODEL_ID,
    #[cfg(not(feature = "target_k10pro"))]
    default_model_id: bsp_uv_k1::DEFAULT_MODEL_ID,
    #[cfg(feature = "target_k10pro")]
    default_model_name: bsp_uv_k10pro::DEFAULT_MODEL_NAME,
    #[cfg(not(feature = "target_k10pro"))]
    default_model_name: bsp_uv_k1::DEFAULT_MODEL_NAME,
    mcu_name: "PY32F071xB",
    sram_kb: 16,
    #[cfg(feature = "target_k10pro")]
    hw_caps: bsp_uv_k10pro::HW_CAPS,
    #[cfg(not(feature = "target_k10pro"))]
    hw_caps: bsp_uv_k1::HW_CAPS,
    #[cfg(feature = "target_k10pro")]
    power: bsp_uv_k10pro::POWER_SPEC,
    #[cfg(not(feature = "target_k10pro"))]
    power: bsp_uv_k1::POWER_SPEC,
    has_flashlight: HAS_FLASHLIGHT,
    has_rgb_backlight: HAS_RGB_BACKLIGHT,
    has_coproc: HAS_COPROC,
    has_gnss: HAS_GNSS,
    has_extra_key_row: HAS_EXTRA_KEY_ROW,
    flash_base: py32_hal::flash::FIRMWARE_MIN_ADDR,
    factory_cert_addr: py32_hal::uid::FACTORY_CERT_ADDR,
    factory_calib_slots: FACTORY_CALIB_SLOTS,
};
