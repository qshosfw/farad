//! Quansheng UV-K1 & UV-K5v3 hardware model descriptors.
//!
//! Matches `src/board/uv-k1/src/pins/k1_family.rs`.

use super::{BoardModel, ModelId, PinRef};

pub const UV_K1: BoardModel = BoardModel {
    id: ModelId::UvK1,
    name: "UV-K1",
    mcu_name: "PY32F071xB",
    app_flash_offset: 0x2800,
    calib_flash_addr: 0x01_0000,
    has_flashlight: true,
    has_rgb_backlight: false,
    has_si4732_hf: false,
    has_ble_coproc: false,
    has_gnss_mux: false,
    has_extra_key_row: false,
    has_lse_rtc: false,
    has_aprs_af_tap: false,
    lcd_a0: PinRef::new(0, 6),       // PA6
    lcd_cs: PinRef::new(1, 2),       // PB2
    flash_cs: PinRef::new(0, 3),     // PA3
    audio_pa: PinRef::new(0, 8),     // PA8
    ptt: PinRef::new(1, 10),         // PB10
    bk_scl: PinRef::new(1, 8),       // PB8
    bk_sda: PinRef::new(1, 9),       // PB9
    bk_csn: PinRef::new(5, 9),       // PF9
    fm_scl: PinRef::new(5, 5),       // PF5
    fm_sda: PinRef::new(5, 6),       // PF6
    flashlight: Some(PinRef::new(2, 13)), // PC13
    mono_backlight: Some(PinRef::new(5, 8)), // PF8
    power_sense: None,
    kb_cols: [
        PinRef::new(1, 6), // PB6
        PinRef::new(1, 5), // PB5
        PinRef::new(1, 4), // PB4
        PinRef::new(1, 3), // PB3
    ],
    kb_rows: [
        PinRef::new(1, 15), // PB15
        PinRef::new(1, 14), // PB14
        PinRef::new(1, 13), // PB13
        PinRef::new(1, 12), // PB12
    ],
    kb_row5: None,
};

pub const UV_K5V3: BoardModel = BoardModel {
    id: ModelId::UvK5v3,
    name: "UV-K5v3",
    ..UV_K1
};
