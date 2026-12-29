//! Quansheng TK11 (`MVSilicon AP8048`) Board Support Package Foundations.
//!
//! Hardware-verified against `tk11-v3sch.pdf`, `armel/tk11-teardown`,
//! `fagci/tk11-fw` (tinySA filter sweeps & hardware bring-up), and
//! `UV-TK11-Taiko-Kong-CECHWN`.
//!
//! ## Architecture Summary
//! - **MCU**: MVSilicon AP8048 (ARM Cortex-M3, `thumbv7m-none-eabi`, 2 MiB XIP SPI NOR, 64 KiB CPU SRAM).
//! - **Bootloader**: Stock `boot_6.00.01` (`0x0000_0000..0x0000_7FFF`, 32 KiB); application origin `0x0000_8000`
//!   with mandatory 128-byte [`Ap8048BootHeader`] at `+0x80..+0xFF` (`CODE_IDENT = 0xB0BE_BDC9`).
//! - **RF Chain 0 (`U201`, `BK4829`)**: Primary RX0 (VFO A) + TX transceiver (`CS = PA10`), also serves as
//!   the 21.4 MHz IF receiver during HF (0.15–18 MHz) superhet reception.
//! - **RF Chain 1 (`U200`, `BK4819N`)**: Secondary RX1 (VFO B, `CS = PA11`) and local-oscillator (`LO_IN`)
//!   generator for the HF superhet converter and 600 MHz downconverter.
//! - **RF Chain 2 (`U202`, `RDA5807`)**: Broadcast WFM receiver on shared I2C (`PB9`/`PB8`).

#![no_std]

pub use ap8048_hal as hal;
pub use ap8048_pac as pac;

use ap8048_hal::gpio::{Pin, Port};
use ap8048_pac::Ap8048BootHeader;
use kern_platform_traits::caps::{HwCaps, IoCaps, RfCaps};
use kern_platform_traits::power::{BatteryChemistry, BatteryPackSpec, PowerSource, PowerSpec};
use kern_platform_traits::radio::{
    ChainId, RfBackendKind, RfChainDescriptor, RfConversion, RfTopology, rf_cap,
};

pub const BOARD_NAME: &str = "Quansheng TK11";
pub const HW_PROFILE_ID: u8 = 0x20;
pub const DEFAULT_MODEL_ID: u8 = 4;
pub const DEFAULT_MODEL_NAME: [u8; 12] = *b"TK11        ";
pub const BOOTLOADER_SIZE_BYTES: u32 = 32_768;
pub const APP_VTOR_BASE: u32 = 0x0000_8000;

/// Battery packs physically supported by Quansheng TK11 (2S Li-ion 7.2V, 6:1 ADC divider).
pub const BATTERY_PACKS: &[BatteryPackSpec] = &[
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

/// Board-level power & battery calibration specification for Quansheng TK11.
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
    default_pack_id: 4,
    packs: BATTERY_PACKS,
};

/// Orthogonal RF + I/O capabilities of the Quansheng TK11 hardware.
pub const HW_CAPS: HwCaps = HwCaps::new(
    RfCaps::VHF_UHF
        .union(RfCaps::HF_RX)
        .union(RfCaps::WFM_RX)
        .union(RfCaps::AM_RX)
        .union(RfCaps::SSB_RX)
        .union(RfCaps::DUAL_RX)
        .union(RfCaps::FSK_MODEM),
    IoCaps::UART_HOST
        .union(IoCaps::TORCH)
        .union(IoCaps::VOLUME_POT),
);

/// Canonical AP8048 metadata block required at `APP_VTOR_BASE + 0x80`.
pub const BOOT_HEADER: Ap8048BootHeader = Ap8048BootHeader::TK11_DEFAULT;

// ── Verified Factory Calibration & Storage Regions (XIP SPI NOR) ────────────

/// Factory RF calibration, channels & bandplan region (`0x090000..0x0A0FFF`, 68 KiB).
pub const CAL_REGION_START: u32 = 0x09_0000;
pub const CAL_REGION_END: u32 = 0x0A_1000;
/// HF superhet intermediate frequency (`u32`, units of 10 Hz; default 21.4 MHz = `2_140_000`).
pub const HF_IF_CAL_ADDR: u32 = 0x0A_0340;
pub const HF_IF_DEFAULT_HZ: u32 = 21_400_000;
/// 600 MHz downconverter calibration table (4 × 16-byte `{start, end, lo, 0xFFFF_FFFF}` in 10 Hz).
pub const F600M_CAL_ADDR: u32 = 0x0A_0358;

// ── Verified Pinout (`tk11-v3sch.pdf` & `fagci/tk11-fw`) ────────────────────

/// ST7565 LCD (`SPIM1` mode 3, 1.5 MHz, 8 mA low-EMI drive).
pub const LCD_SCK: Pin = Pin::new(Port::A, 20);
pub const LCD_MOSI: Pin = Pin::new(Port::A, 21);
pub const LCD_CS: Pin = Pin::new(Port::B, 3);
pub const LCD_A0: Pin = Pin::new(Port::B, 2);
/// Backlight control (GPIO only — dimmed via 22.7 kHz TIMER1 software PWM).
pub const LCD_BACKLIGHT: Pin = Pin::new(Port::A, 12);

/// Dual BK4829 / BK4819N shared software SPI (lines shared with keypad `OUT4`/`OUT5`).
pub const BK_SCK: Pin = Pin::new(Port::B, 5);
pub const BK_SDA: Pin = Pin::new(Port::B, 4);
/// `U201` (`BK4829`) chip select (`1_4829_EN`, RX0 / VFO A / TX).
pub const BK0_CSN: Pin = Pin::new(Port::A, 10);
/// `U200` (`BK4819N`) chip select (`2_4829_EN`, RX1 / VFO B / HF LO).
pub const BK1_CSN: Pin = Pin::new(Port::A, 11);

/// `U202` (`RDA5807M`) I2C bus (shared with keypad `OUT1`/`OUT2`, external 10k pull-ups).
pub const FM_I2C_SCL: Pin = Pin::new(Port::B, 9);
pub const FM_I2C_SDA: Pin = Pin::new(Port::B, 8);
pub const RDA5807_I2C_ADDR: u8 = 0x11;

/// `U14` (`LN4898`) speaker audio amplifier enable.
pub const AUDIO_PA_EN: Pin = Pin::new(Port::C, 11);

/// Status & flashlight LEDs (shared with SWD — release SWD via `GpioSwIoConfig(0xFF)` first).
pub const RX_LED: Pin = Pin::new(Port::C, 13);
pub const FLASHLIGHT: Pin = Pin::new(Port::C, 14);

/// Dual-level PTT (`PB24` / ADC ch7: direct 0V = PTT1, R144 divider ~1.05V = PTT2).
pub const PTT_ADC_PIN: Pin = Pin::new(Port::B, 24);
pub const PTT2_PIN: Pin = Pin::new(Port::A, 24);

/// Battery sense (`PB25` / ADC ch8, 2S Li-ion 7.2V via R408 100k / R409 20k = 6:1 divider).
pub const VBAT_ADC_PIN: Pin = Pin::new(Port::B, 25);
pub const VBAT_DIV_NUM: u32 = 6;

/// Console / Debug BUART (`115200 8N1`).
pub const BUART_TX: Pin = Pin::new(Port::A, 25);
pub const BUART_RX: Pin = Pin::new(Port::A, 24);

/// 5×4 Keypad matrix pins (`OUT1..OUT5` columns, `IN1..IN4` rows).
pub const KB_COLS: [Pin; 5] = [
    Pin::new(Port::B, 9), // OUT1 (shared with FM_I2C_SCL)
    Pin::new(Port::B, 8), // OUT2 (shared with FM_I2C_SDA)
    Pin::new(Port::B, 6), // OUT3
    Pin::new(Port::B, 5), // OUT4 (shared with BK_SCK)
    Pin::new(Port::B, 4), // OUT5 (shared with BK_SDA)
];
pub const KB_ROWS: [Pin; 4] = [
    Pin::new(Port::B, 20), // IN1 (also SIDE1 K21)
    Pin::new(Port::B, 21), // IN2 (also SIDE2 K22)
    Pin::new(Port::B, 22), // IN3
    Pin::new(Port::B, 26), // IN4
];

// ── Dual-Transceiver Identity & RF Filter Routing (`REG_33` GPIO bits) ──────

/// Identifies which of the two on-board Beken RF transceivers is addressed.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum BkChip {
    /// `U201` (`BK4829`): Primary RX0 (VFO A), TX, and 21.4 MHz HF IF receiver.
    PrimaryRx0Tx = 0,
    /// `U200` (`BK4819N`): Secondary RX1 (VFO B) and HF / 600 MHz local oscillator.
    SecondaryRx1Lo = 1,
}

impl BkChip {
    #[inline(always)]
    pub const fn cs_pin(self) -> Pin {
        match self {
            Self::PrimaryRx0Tx => BK0_CSN,
            Self::SecondaryRx1Lo => BK1_CSN,
        }
    }
}

/// Verified `U201` (`BK4829`, RX0) `REG_33` GPIO bit assignments (`tk11-v3sch.pdf`).
pub mod rx0_gpio {
    pub const F430_RF1: u16 = 1 << 0; // GPIO0
    pub const TX_5T_EN: u16 = 1 << 1; // GPIO1 (never assert in RX)
    pub const RX_5R_EN: u16 = 1 << 2; // GPIO2
    pub const RF_5UC: u16 = 1 << 3;   // GPIO3 (UHF varactor/rail)
    pub const RF_5VC: u16 = 1 << 4;   // GPIO4 (VHF/RXV PIN-diode rail; required for ANT1 HF)
    pub const F150_RF1: u16 = 1 << 5; // GPIO5
    /// Output-disable mask for GPIO6 (`CDCSS` input): bit 14 = 1.
    pub const BASE_RX: u16 = 0xC000 | RX_5R_EN;
    /// HF superhet RX0 `REG_33` state (`RF_5VC + 5R_EN` biases ANT1 PIN diodes D55/D15).
    pub const HF_IF_RX: u16 = 0x8000 | RF_5VC | RX_5R_EN;
}

/// Verified `U200` (`BK4819N`, RX1) `REG_33` GPIO bit assignments (`tk11-v3sch.pdf`).
pub mod rx1_gpio {
    pub const F50_RC: u16 = 1 << 0;   // GPIO0
    pub const F600_RC: u16 = 1 << 1;  // GPIO1
    pub const RF_30EN: u16 = 1 << 2;  // GPIO2 (1.8–32 MHz HF path)
    pub const F800_RC: u16 = 1 << 3;  // GPIO3
    pub const SW_MW: u16 = 1 << 4;    // GPIO4 (< 1.8 MHz MW/LW path)
    pub const F150_RF2: u16 = 1 << 5; // GPIO5
    pub const F430_RF2: u16 = 1 << 6; // GPIO6
    pub const BASE: u16 = 0x8000;
    /// HF superhet LO `REG_33` state (`RF_30EN + SW/MW`).
    pub const HF_LO: u16 = BASE | RF_30EN | SW_MW;
}

/// Recommended RX1 (`U200`) front-end filter bit based on empirical tinySA sweeps (`tk11-hardware.md`).
#[inline]
pub const fn select_rx1_filter_mask(freq_hz: u32) -> u16 {
    if freq_hz < 1_800_000 {
        rx1_gpio::BASE | rx1_gpio::SW_MW
    } else if freq_hz < 32_000_000 {
        rx1_gpio::BASE | rx1_gpio::RF_30EN
    } else if freq_hz < 255_000_000 {
        rx1_gpio::BASE | rx1_gpio::F600_RC
    } else if freq_hz < 590_000_000 {
        rx1_gpio::BASE | rx1_gpio::F50_RC
    } else if freq_hz < 760_000_000 {
        rx1_gpio::BASE | rx1_gpio::F600_RC
    } else if freq_hz < 900_000_000 {
        rx1_gpio::BASE | rx1_gpio::F800_RC
    } else if freq_hz < 1_150_000_000 {
        rx1_gpio::BASE | rx1_gpio::F50_RC
    } else {
        rx1_gpio::BASE | rx1_gpio::F800_RC
    }
}

// ── Platform-Agnostic Multi-Chain & Superhet Topology ───────────────────────

/// Default 600 MHz downconverter LO table (`start_hz`, `end_hz`, `lo_hz`),
/// matching stock calibration table at `0x0A_0358`.
pub const F600M_DEFAULT_BANDS: [(u32, u32, u32); 4] = [
    (580_000_000, 630_000_000, 450_000_000),
    (630_000_000, 680_000_000, 500_000_000),
    (680_000_000, 730_000_000, 550_000_000),
    (730_000_000, 780_000_000, 570_000_000),
];

/// Zero-sized platform-agnostic RF topology descriptor for Quansheng TK11.
///
/// Exposes simultaneous dual-RX (live dual-watch + uninterrupted background panorama),
/// `U200` auxiliary LO superhet/downconverter routing, and `U202` `RDA5807M` WFM through
/// `kern_platform_traits::radio::RfTopology` with 0 B cost on single-chain boards.
pub struct Tk11Topology;

impl RfTopology for Tk11Topology {
    const CHAINS: &'static [RfChainDescriptor] = &[
        RfChainDescriptor {
            id: ChainId(0),
            kind: RfBackendKind::Transceiver,
            caps: rf_cap::RX
                | rf_cap::TX
                | rf_cap::DUAL_RX
                | rf_cap::HF_IF
                | rf_cap::HIGH_POWER_PA,
            min_hz: 150_000,
            max_hz: 1_300_000_000,
            reserved: 0,
        },
        RfChainDescriptor {
            id: ChainId(1),
            kind: RfBackendKind::Transceiver,
            caps: rf_cap::RX | rf_cap::DUAL_RX | rf_cap::LO_GEN | rf_cap::AUTO_FILTER,
            min_hz: 150_000,
            max_hz: 1_300_000_000,
            reserved: 0,
        },
        RfChainDescriptor {
            id: ChainId(2),
            kind: RfBackendKind::BroadcastFm,
            caps: rf_cap::RX | rf_cap::WFM,
            min_hz: 87_000_000,
            max_hz: 108_000_000,
            reserved: 0,
        },
    ];
    const SIMULTANEOUS_RX: bool = true;
    const HAS_AUX_LO: bool = true;

    #[inline]
    fn conversion_for(freq_hz: u32, hf_if_hz: u32) -> RfConversion {
        if freq_hz < 18_000_000 {
            let if_hz = if hf_if_hz == 0 {
                HF_IF_DEFAULT_HZ
            } else {
                hf_if_hz
            };
            return RfConversion::UpconvertIf {
                if_hz,
                lo_chain: ChainId(1),
            };
        }
        let mut i = 0;
        while i < F600M_DEFAULT_BANDS.len() {
            let (start, end, lo_hz) = F600M_DEFAULT_BANDS[i];
            if freq_hz >= start && freq_hz < end {
                return RfConversion::DownconvertIf {
                    lo_hz,
                    lo_chain: ChainId(1),
                };
            }
            i += 1;
        }
        RfConversion::Direct
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rx1_filter_selection_matches_tinysa_boundaries() {
        assert_eq!(select_rx1_filter_mask(1_000_000), rx1_gpio::BASE | rx1_gpio::SW_MW);
        assert_eq!(select_rx1_filter_mask(7_100_000), rx1_gpio::BASE | rx1_gpio::RF_30EN);
        assert_eq!(select_rx1_filter_mask(145_500_000), rx1_gpio::BASE | rx1_gpio::F600_RC);
        assert_eq!(select_rx1_filter_mask(433_500_000), rx1_gpio::BASE | rx1_gpio::F50_RC);
        assert_eq!(select_rx1_filter_mask(850_000_000), rx1_gpio::BASE | rx1_gpio::F800_RC);
        assert_eq!(select_rx1_filter_mask(1_090_000_000), rx1_gpio::BASE | rx1_gpio::F50_RC);
        assert_eq!(select_rx1_filter_mask(1_296_000_000), rx1_gpio::BASE | rx1_gpio::F800_RC);
    }

    #[test]
    fn boot_header_ident_matches_sdk() {
        assert_eq!(BOOT_HEADER.code_ident, 0xB0BE_BDC9);
        assert_eq!(BOOT_HEADER.const_data_addr, 0x0010_0000);
        assert_eq!(BOOT_HEADER.user_data_addr, 0x001A_0000);
    }

    #[test]
    fn topology_exposes_dual_rx_and_superhet_conversion() {
        assert!(Tk11Topology::SIMULTANEOUS_RX);
        assert!(Tk11Topology::HAS_AUX_LO);
        assert_eq!(Tk11Topology::CHAINS.len(), 3);

        // HF (< 18 MHz) uses U200 (Chain 1) as high-side LO with 21.4 MHz IF
        assert_eq!(
            Tk11Topology::conversion_for(7_074_000, HF_IF_DEFAULT_HZ),
            RfConversion::UpconvertIf {
                if_hz: 21_400_000,
                lo_chain: ChainId(1),
            }
        );
        // VHF/UHF is direct conversion
        assert_eq!(
            Tk11Topology::conversion_for(145_500_000, HF_IF_DEFAULT_HZ),
            RfConversion::Direct
        );
        // 600 MHz band downconverts via U200 (Chain 1)
        assert_eq!(
            Tk11Topology::conversion_for(650_000_000, HF_IF_DEFAULT_HZ),
            RfConversion::DownconvertIf {
                lo_hz: 500_000_000,
                lo_chain: ChainId(1),
            }
        );
    }
}
