//! Modular per-model hardware descriptors grounded in Farad schematics & `src/board/*`.
//!
//! Each supported radio model provides a declarative [`BoardModel`] describing its exact
//! GPIO pin routing, peripheral inventory, factory calibration slot layout, bootloader offset,
//! and front-end chips.

pub mod uv_k1;
pub mod uv_k10pro;

/// Supported Quansheng hardware models.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelId {
    UvK1,
    UvK5v3,
    UvK10Pro,
}

impl ModelId {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "uv-k1" | "k1" | "uvk1" => Some(Self::UvK1),
            "uv-k5v3" | "k5v3" | "k5" | "uv-k5" | "uv-k6" | "k6" => Some(Self::UvK5v3),
            "uv-k10pro" | "k10pro" | "k10" | "uvk10pro" => Some(Self::UvK10Pro),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::UvK1 => "UV-K1",
            Self::UvK5v3 => "UV-K5v3",
            Self::UvK10Pro => "UV-K10Pro",
        }
    }

    pub fn spec(self) -> &'static BoardModel {
        match self {
            Self::UvK1 => &uv_k1::UV_K1,
            Self::UvK5v3 => &uv_k1::UV_K5V3,
            Self::UvK10Pro => &uv_k10pro::UV_K10PRO,
        }
    }
}

/// Port index into `Py32Soc::gpio` (`A=0, B=1, C=2, D=3, F=5`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PinRef {
    pub port: usize,
    pub pin: u8,
}

impl PinRef {
    pub const fn new(port: usize, pin: u8) -> Self {
        Self { port, pin }
    }
}

/// Declarative hardware capability & schematic pinout descriptor for one radio model.
#[derive(Clone, Copy, Debug)]
#[allow(dead_code)]
pub struct BoardModel {
    pub id: ModelId,
    pub name: &'static str,
    pub mcu_name: &'static str,
    pub app_flash_offset: usize,
    pub calib_flash_addr: usize,
    pub has_flashlight: bool,
    pub has_rgb_backlight: bool,
    pub has_si4732_hf: bool,
    pub has_ble_coproc: bool,
    pub has_gnss_mux: bool,
    pub has_extra_key_row: bool,
    pub has_lse_rtc: bool,
    pub has_aprs_af_tap: bool,
    pub lcd_a0: PinRef,
    pub lcd_cs: PinRef,
    pub flash_cs: PinRef,
    pub audio_pa: PinRef,
    pub ptt: PinRef,
    pub bk_scl: PinRef,
    pub bk_sda: PinRef,
    pub bk_csn: PinRef,
    pub fm_scl: PinRef,
    pub fm_sda: PinRef,
    pub flashlight: Option<PinRef>,
    pub mono_backlight: Option<PinRef>,
    pub power_sense: Option<PinRef>,
    pub kb_cols: [PinRef; 4],
    pub kb_rows: [PinRef; 4],
    pub kb_row5: Option<PinRef>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_descriptors_match_schematic_diffs() {
        let k1 = ModelId::UvK1.spec();
        let k10 = ModelId::UvK10Pro.spec();
        assert_eq!(k1.app_flash_offset, 0x2800);
        assert_eq!(k10.app_flash_offset, 0x2000);
        assert!(k1.has_flashlight && !k10.has_flashlight);
        assert!(!k1.has_rgb_backlight && k10.has_rgb_backlight);
        assert!(!k1.has_si4732_hf && k10.has_si4732_hf);
        assert!(!k1.has_ble_coproc && k10.has_ble_coproc);
        assert!(!k1.has_gnss_mux && k10.has_gnss_mux);
        assert_eq!(k1.lcd_a0, PinRef::new(0, 6));
        assert_eq!(k10.lcd_a0, PinRef::new(5, 2));
        assert_eq!(ModelId::parse("k5v3"), Some(ModelId::UvK5v3));
    }
}
