//! Quansheng UV-K10 Pro hardware model descriptor.
//!
//! Verified against `UVK10PRO_SCH.pdf` & `src/board/uv-k1/src/pins/k10_pro.rs`.

use super::{BoardModel, ModelId, PinRef};

pub const UV_K10PRO: BoardModel = BoardModel {
    id: ModelId::UvK10Pro,
    name: "UV-K10Pro",
    mcu_name: "PY32F071C1",
    app_flash_offset: 0x2000,
    calib_flash_addr: 0x02_0000,
    has_flashlight: false,
    has_rgb_backlight: true,
    has_si4732_hf: true,
    has_ble_coproc: true,
    has_gnss_mux: true,
    has_extra_key_row: true,
    has_lse_rtc: true,
    has_aprs_af_tap: true,
    lcd_a0: PinRef::new(5, 2),       // PF2 (NRST remapped)
    lcd_cs: PinRef::new(1, 2),       // PB2
    flash_cs: PinRef::new(0, 3),     // PA3
    audio_pa: PinRef::new(0, 6),     // PA6 (swapped w/ PA8 vs K1)
    ptt: PinRef::new(2, 13),         // PC13
    bk_scl: PinRef::new(5, 5),       // PF5
    bk_sda: PinRef::new(5, 6),       // PF6
    bk_csn: PinRef::new(5, 9),       // PF9
    fm_scl: PinRef::new(1, 8),       // PB8 (shared I2C1: BK1080 + Si4732)
    fm_sda: PinRef::new(1, 9),       // PB9
    flashlight: None,
    mono_backlight: None,
    power_sense: Some(PinRef::new(1, 7)), // PB7 rotary switch sense
    kb_cols: [
        PinRef::new(5, 8),  // PF8
        PinRef::new(1, 4),  // PB4
        PinRef::new(1, 3),  // PB3
        PinRef::new(0, 14), // PA14 (SWCLK shared)
    ],
    kb_rows: [
        PinRef::new(1, 15), // PB15
        PinRef::new(1, 14), // PB14
        PinRef::new(1, 13), // PB13
        PinRef::new(1, 12), // PB12
    ],
    kb_row5: Some(PinRef::new(0, 8)), // PA8
};
