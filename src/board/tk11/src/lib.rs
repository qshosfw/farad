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

pub mod factory;
pub mod safety;

use abi::platform::{BoardCapabilities, TargetGeometry};
use ap8048_hal::gpio::{Pin, Port};
use ap8048_pac::Ap8048BootHeader;
use kern_platform_traits::caps::{HwCaps, IoCaps, RfCaps};
use kern_platform_traits::power::{BatteryChemistry, PowerSource, PowerSpec};
use kern_platform_traits::radio::{
    ChainId, RfBackendKind, RfChainDescriptor, RfConversion, RfTopology, rf_cap,
};

pub const BOARD_NAME: &str = "Quansheng TK11";
pub const HW_PROFILE_ID: u8 = 0x20;
pub const DEFAULT_MODEL_ID: u8 = 4;
pub const DEFAULT_MODEL_NAME: [u8; 12] = *b"TK11        ";
pub const BOOTLOADER_SIZE_BYTES: u32 = 32_768;
pub const APP_VTOR_BASE: u32 = 0x0000_8000;

/// Pure compile-time power & battery specification for Quansheng TK11 (`0 B` `.rodata`).
pub const POWER_SPEC: PowerSpec = PowerSpec {
    source: PowerSource::Battery,
    chemistry: BatteryChemistry::LiIon2S,
    cells: 2,
    pack_mask: 0b0011_0000, // 2500 mAh + External
    default_pack_id: 4,
    nominal_mv: 7400,
    warn_mv: 6800,
    shut_mv: 6300,
    warn_min_mv: 6400,
    warn_max_mv: 7100,
    shut_min_mv: 6000,
    shut_max_mv: 6500,
    default_calib_const: 2227,
    default_internal_res_mohm: 140,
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

/// Declarative 64-byte ABI target geometry owned by the Quansheng TK11 BSP.
pub const TARGET_GEOMETRY: TargetGeometry = TargetGeometry {
    size: 64,
    arch_id: TargetGeometry::ARCH_THUMB_V7M,
    mcu_id: 4,
    board_id: 0x0120,
    hw_rev: 1,
    app_flash_base: APP_VTOR_BASE,
    app_flash_limit: 0x0008_0000,
    kboot_base: 0,
    flash_page_bytes: 256,
    sram_size_kb: 128,
    ext_storage_kb: 2048,
    display_w: 128,
    display_h: 64,
    display_mode: TargetGeometry::DISP_MONO_1BPP,
    key_layout: 0x54,
    reserved: 0,
    rf_caps: TargetGeometry::RF_VHF_UHF
        | TargetGeometry::RF_HF_RX
        | TargetGeometry::RF_WFM_RX
        | TargetGeometry::RF_AM_RX
        | TargetGeometry::RF_SSB_RX
        | TargetGeometry::RF_DUAL_RX
        | TargetGeometry::RF_FSK_MODEM
        | TargetGeometry::RF_FREQ_COUNTER
        | TargetGeometry::RF_EXT_CONVERTER,
    io_caps: TargetGeometry::IO_UART_KPLUG
        | TargetGeometry::IO_TORCH_LED
        | TargetGeometry::IO_VOLUME_POT
        | TargetGeometry::IO_DUAL_PTT
        | TargetGeometry::IO_AUDIO_DSP,
    board_tag: *b"TK11\0\0\0\0",
    pad: [0; 12],
};

/// Declarative 32-byte ABI board capability descriptor owned by the Quansheng TK11 BSP.
pub const BOARD_CAPS: BoardCapabilities = BoardCapabilities {
    schema_ver: 1,
    isa_id: BoardCapabilities::ISA_ARMV7M,
    rf_chains: 3,
    display_format: TargetGeometry::DISP_MONO_1BPP,
    board_id: 0x0120,
    display_width: 128,
    display_height: 64,
    input_flags: 0x000F,
    rf_mode_mask: 0x00FF,
    tx_safety_flags: BoardCapabilities::TX_SAFE_PA_DEFAULT_OFF
        | BoardCapabilities::TX_SAFE_BOOT_PTT_LOCKOUT
        | BoardCapabilities::TX_SAFE_PVD_QUENCH,
    declared_features: BoardCapabilities::FEAT_RF_TRANSCEIVER
        | BoardCapabilities::FEAT_BROADCAST_FM
        | BoardCapabilities::FEAT_DUAL_RX
        | BoardCapabilities::FEAT_EXT_CONVERTER
        | BoardCapabilities::FEAT_DUAL_PTT
        | BoardCapabilities::FEAT_AUDIO_DSP
        | BoardCapabilities::FEAT_DMA_AUDIO,
    internal_flash_kb: 2048,
    sram_kb: 128,
    ext_flash_kb: 0,
    _reserved: 0,
};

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
/// MCU-to-mic audio coupling gate (must be driven output-low during TX or BK4829 `REG_64` is dead).
pub const MIC_AUDIO_MUX: Pin = Pin::new(Port::C, 12);

/// Protected 104-byte bootloader AES-128 chip signature sector (`0x1FF000..0x1FFFFF`).
pub const SIG_REGION_START: u32 = 0x1F_F000;

/// Hardware write-fence table passed to [`ap8048_hal::flash::ProtectedFlash`].
/// Guarantees KernFS v2.1 can never overwrite the bootloader, stock channels/calibration,
/// or the bootloader's `0x1FF000` AES-128 chip signature.
pub const PROTECTED_FLASH_RANGES: &[(u32, u32)] = &[
    (0x00_0000, BOOTLOADER_SIZE_BYTES), // Bootloader (32 KiB)
    (0x08_0000, CAL_REGION_END),        // Stock 999 channels + factory calibration
    (SIG_REGION_START, 0x20_0000),      // Bootloader AES-128 chip signature (4 KiB)
];

/// Split-chip hardware frequency counter assignment:
/// - `U201` (`BK4829`, `REG_00 = 0x4829`) executes `REG_32`/`REG_0D`/`REG_0E` counter scans.
/// - `U200` (`BK4819N`, `REG_00 = 0x4839`) performs simultaneous RSSI-delta (`+200 kHz`) confirmation
///   because its hardware counter engine (`REG_0D<15>`) never completes on `0x4839` silicon.
pub const FREQ_COUNTER_CHAIN: ChainId = ChainId(0);
pub const COUNTER_VERIFY_CHAIN: ChainId = ChainId(1);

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

/// Silicon-verified `U201` (`BK4829`, RX0) `REG_33` GPIO bit assignments.
///
/// Package pins map identically on BK4819 and BK4829 (`Pin 28 = bit 6`, ..., `Pin 2 = bit 0`,
/// i.e. `0x40 >> sch_gpio_n` relative to `tk11-v3sch.pdf` old BK4819 labels), verified against
/// `BK4829-BEKEN.pdf` pp. 16-17 and stock 5.00.19 disassembly.
pub mod rx0_gpio {
    pub const F430_RF1: u16 = 1 << 6; // Pin 28 (sch GPIO0 / BK4829 GPIO6)
    pub const TX_5T_EN: u16 = 1 << 5; // Pin 29 (sch GPIO1 / BK4829 GPIO5 — NEVER assert in RX!)
    pub const RX_5R_EN: u16 = 1 << 4; // Pin 30 (sch GPIO2 / BK4829 GPIO4)
    pub const RF_5UC: u16 = 1 << 3; // Pin 31 (sch GPIO3 / BK4829 GPIO3, UHF varactor/rail)
    pub const RF_5VC: u16 = 1 << 2; // Pin 32 (sch GPIO4 / BK4829 GPIO2, VHF/RXV PIN-diode rail)
    pub const F150_RF1: u16 = 1 << 1; // Pin 1  (sch GPIO5 / BK4829 GPIO1)
    pub const CDCSS: u16 = 1 << 0; // Pin 2  (sch GPIO6 / BK4829 GPIO0, input)
    /// Base `REG_33` word (bit 15 set, outputs enabled; bit 8 disables `CDCSS` output driver if desired).
    pub const BASE: u16 = 0x8000;
    /// Stock RX base (`5R_EN` asserted).
    pub const BASE_RX: u16 = BASE | RX_5R_EN;
    /// HF superhet RX0 `REG_33` state for ANT1 BNC (`RF_5VC + 5R_EN` biases PIN diodes D55/D15).
    pub const HF_IF_RX_ANT1: u16 = BASE | RX_5R_EN | RF_5VC;
}

/// Silicon-verified `U200` (`BK4819N`, RX1) `REG_33` GPIO bit assignments (`0x40 >> sch_gpio_n`).
/// Note: RX1's `REG_33` GPIOs remain active even while RX1 is in sleep mode (`REG_30 = 0`).
pub mod rx1_gpio {
    pub const F50_RC: u16 = 1 << 6; // Pin 28 (sch GPIO0)
    pub const F600_RC: u16 = 1 << 5; // Pin 29 (sch GPIO1)
    pub const RF_30EN: u16 = 1 << 4; // Pin 30 (sch GPIO2, 1.8-32 MHz HF mixer/path)
    pub const F800_RC: u16 = 1 << 3; // Pin 31 (sch GPIO3)
    pub const SW_MW: u16 = 1 << 2; // Pin 32 (sch GPIO4, < 1.8 MHz MW/LW path)
    pub const F150_RF2: u16 = 1 << 1; // Pin 1  (sch GPIO5)
    pub const F430_RF2: u16 = 1 << 0; // Pin 2  (sch GPIO6)
    pub const BASE: u16 = 0x8000;
    /// HF superhet LO `REG_33` state (`RF_30EN + SW/MW`).
    pub const HF_LO_MW: u16 = BASE | RF_30EN | SW_MW;
}

/// Stock 5.00.19-verified `(rx0_reg33, rx1_reg33)` front-end switch pair for VFO A (`U201` RX0 / TX).
///
/// For TX on prohibited bands (`< 18 MHz` or `>= 580 MHz`), returns `(BASE, BASE)` with `5T_EN` cleared.
#[inline]
pub const fn select_frontend_masks(freq_hz: u32, tx: bool) -> (u16, u16) {
    if tx {
        if freq_hz < 18_000_000 || freq_hz >= 580_000_000 {
            return (rx0_gpio::BASE, rx1_gpio::BASE);
        } else if freq_hz < 32_000_000 {
            (
                rx0_gpio::BASE | rx0_gpio::TX_5T_EN,
                rx1_gpio::BASE | rx1_gpio::F50_RC | rx1_gpio::RF_30EN,
            )
        } else if freq_hz < 76_000_000 {
            (
                rx0_gpio::BASE | rx0_gpio::TX_5T_EN,
                rx1_gpio::BASE | rx1_gpio::F50_RC,
            )
        } else if freq_hz < 280_000_000 {
            (
                rx0_gpio::BASE | rx0_gpio::TX_5T_EN | rx0_gpio::RF_5VC,
                rx1_gpio::BASE,
            )
        } else {
            (
                rx0_gpio::BASE | rx0_gpio::TX_5T_EN | rx0_gpio::RF_5UC,
                rx1_gpio::BASE,
            )
        }
    } else if freq_hz < 1_800_000 {
        (rx0_gpio::BASE_RX, rx1_gpio::HF_LO_MW)
    } else if freq_hz < 18_000_000 {
        (rx0_gpio::BASE_RX, rx1_gpio::BASE | rx1_gpio::RF_30EN)
    } else if freq_hz < 76_000_000 {
        (rx0_gpio::BASE_RX, rx1_gpio::BASE | rx1_gpio::F50_RC)
    } else if freq_hz < 280_000_000 {
        (
            rx0_gpio::BASE_RX | rx0_gpio::RF_5VC | rx0_gpio::F150_RF1,
            rx1_gpio::BASE,
        )
    } else if freq_hz < 580_000_000 {
        (
            rx0_gpio::BASE_RX | rx0_gpio::RF_5UC | rx0_gpio::F430_RF1,
            rx1_gpio::BASE,
        )
    } else if freq_hz < 760_000_000 {
        (
            rx0_gpio::BASE_RX,
            rx1_gpio::BASE | rx1_gpio::F600_RC | rx1_gpio::F800_RC,
        )
    } else {
        (rx0_gpio::BASE_RX, rx1_gpio::BASE | rx1_gpio::F800_RC)
    }
}

// ── Platform-Agnostic Multi-Chain & Superhet Topology ───────────────────────

/// Default 600 MHz downconverter LO table (`start_hz`, `end_hz`, `lo_hz`),
/// matching stock calibration at `0x0A_0358` (conversion stops at `760 MHz` where stock switches filters).
pub const F600M_DEFAULT_BANDS: [(u32, u32, u32); 4] = [
    (580_000_000, 630_000_000, 450_000_000),
    (630_000_000, 680_000_000, 500_000_000),
    (680_000_000, 730_000_000, 550_000_000),
    (730_000_000, 760_000_000, 570_000_000),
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
                | rf_cap::HIGH_POWER_PA
                | rf_cap::FREQ_COUNTER,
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
    const DUAL_PTT: bool = true;
    const FREQ_COUNTER_CHAIN: Option<ChainId> = Some(FREQ_COUNTER_CHAIN);
    const COUNTER_VERIFY_CHAIN: Option<ChainId> = Some(COUNTER_VERIFY_CHAIN);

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
    fn frontend_masks_match_stock_5_00_19() {
        // RX bands (VFO A: RX0 + RX1)
        assert_eq!(select_frontend_masks(1_000_000, false), (0x8010, 0x8014));
        assert_eq!(select_frontend_masks(7_100_000, false), (0x8010, 0x8010));
        assert_eq!(select_frontend_masks(50_100_000, false), (0x8010, 0x8040));
        assert_eq!(select_frontend_masks(145_500_000, false), (0x8016, 0x8000));
        assert_eq!(select_frontend_masks(433_500_000, false), (0x8058, 0x8000));
        assert_eq!(select_frontend_masks(650_000_000, false), (0x8010, 0x8028));
        assert_eq!(select_frontend_masks(850_000_000, false), (0x8010, 0x8008));

        // TX bands (5T_EN = bit 5 = 0x20, never asserted on prohibited bands)
        assert_eq!(select_frontend_masks(7_100_000, true), (0x8000, 0x8000));
        assert_eq!(select_frontend_masks(27_200_000, true), (0x8020, 0x8050));
        assert_eq!(select_frontend_masks(51_000_000, true), (0x8020, 0x8040));
        assert_eq!(select_frontend_masks(145_500_000, true), (0x8024, 0x8000));
        assert_eq!(select_frontend_masks(433_500_000, true), (0x8028, 0x8000));
        assert_eq!(select_frontend_masks(650_000_000, true), (0x8000, 0x8000));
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
