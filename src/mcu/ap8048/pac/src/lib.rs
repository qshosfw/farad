//! # MVSilicon AP8048 Peripheral Access Crate
//!
//! Clean-room, hand-rolled register map for the MVSilicon AP8048CNF2 (ARM Cortex-M3)
//! used in the Quansheng TK11 transceiver.
//!
//! Addresses and IRQ slots are grounded against the AP8048 datasheets (`AP8048CNF2`),
//! `tk11-v3sch.pdf`, and verified hardware bring-up (`fagci/tk11-fw`, `uv-tk11-firmware-custom`).
//!
//! ## Memory Map (AP8048CNF2)
//!
//! | Region            | Base Address   | Size    | Notes                                    |
//! |-------------------|----------------|---------|------------------------------------------|
//! | XIP SPI NOR Flash | `0x0000_0000`  | 2 MiB   | Internal Quad-IO NOR; bootloader `0..8K*4`|
//! | Application Image | `0x0000_8000`  | 480 KiB | Metadata header @ `+0x80..+0xFF`         |
//! | On-Chip BootROM   | `0x007C_0000`  | 31 KiB  | Mask/OTP ROM + SPI Flash routines        |
//! | SRAM (`XMEM`)     | `0x2000_0000`  | 64 KiB  | Main CPU SRAM (stack in low `XMEM`)      |
//! | SRAM (`VMEM`)     | `0x2001_0000`  | 32 KiB  | Framebuffer / waterfall / asset SRAM     |
//! | SRAM (`PMEM`)     | `0x2001_8000`  | 32 KiB  | Peripheral DMA / BUART ExFIFO / PCM SRAM |
//! | Peripherals       | `0x4000_0000`  | —       | APB/AHB MMIO peripheral bus              |
//! | Periph Bit-Band   | `0x4200_0000`  | —       | Atomic 1-bit peripheral alias region     |
//! | Cortex-M3 PPB     | `0xE000_0000`  | —       | NVIC, SysTick, SCB                       |

#![no_std]

pub mod fshc;
pub mod gpio;
pub mod interrupt;
pub mod metadata;
pub mod spim;

pub use interrupt::{Interrupt, NVIC_PRIO_BITS};
pub use metadata::Ap8048BootHeader;

// ── Memory & Bus Base Addresses ─────────────────────────────────────────────

/// Internal 2 MiB Quad-IO SPI NOR Flash mapped XIP on the FSHC code bus.
pub const XIP_FLASH_BASE: u32 = 0x0000_0000;
/// Application vector table origin after the 32 KiB stock bootloader.
pub const APP_FLASH_ORIGIN: u32 = 0x0000_8000;
/// On-chip mask/OTP BootROM base address (31 KiB; never write).
pub const BOOTROM_BASE: u32 = 0x007C_0000;
/// On-chip SRAM base address (128 KiB total across `XMEM` + `VMEM` + `PMEM`).
pub const SRAM_BASE: u32 = 0x2000_0000;
pub const XMEM_BASE: u32 = 0x2000_0000;
pub const XMEM_BYTES: u32 = 64 * 1024;
pub const VMEM_BASE: u32 = 0x2001_0000;
pub const VMEM_BYTES: u32 = 32 * 1024;
pub const PMEM_BASE: u32 = 0x2001_8000;
pub const PMEM_BYTES: u32 = 32 * 1024;
pub const SRAM_BYTES: u32 = XMEM_BYTES + VMEM_BYTES + PMEM_BYTES;
/// Peripheral MMIO base address.
pub const PERIPH_BASE: u32 = 0x4000_0000;
/// ARMv7-M peripheral bit-band alias region base address.
pub const BITBAND_PERIPH_BASE: u32 = 0x4200_0000;

// ── Verified Peripheral MMIO Base Addresses ─────────────────────────────────

/// Parallel LCD controller (muxed with FSHC — unused during XIP).
pub const LCDC_BASE: u32 = 0x4000_0000;
/// GPIO controller base (Banks A, B, C at stride `0x28`, pinmux/PWM at `+0xAC..`).
pub const GPIO_BASE: u32 = 0x4000_2000;
/// DMA controller (2 primary channels + alt ch0).
pub const DMAC_BASE: u32 = 0x4000_3000;
/// USB 2.0 Full-Speed OTG controller.
pub const USB_OTG_BASE: u32 = 0x4000_4000;
/// 32 KiB XIP instruction cache + 4 KiB bootloader-pinned TCM.
pub const CACHE_BASE: u32 = 0x4000_5000;
/// FSHC Quad-IO SPI Flash controller.
pub const FSHC_BASE: u32 = 0x4000_6000;
/// SDIO / SD card controller.
pub const SDIO_BASE: u32 = 0x4001_0000;
/// Hardware SPI Master (SPIM1 drives ST7565 LCD on TK11).
pub const SPIM_BASE: u32 = 0x4001_1000;
/// I2S audio serial interface.
pub const I2S_BASE: u32 = 0x4001_3000;
/// Audio PCM FIFO controller (backed by `PMEM`).
pub const PCM_FIFO_BASE: u32 = 0x4001_4000;
/// BUART (console / RigWire UART, TX=PA25, RX=PA24 on TK11; supports `PMEM` ExFIFO).
pub const BUART_BASE: u32 = 0x4001_5000;
/// FUART (fast UART).
pub const FUART_BASE: u32 = 0x4001_6000;
/// Hardware SPI Slave.
pub const SPIS_BASE: u32 = 0x4001_7000;
/// PHUB digital audio crossbar & autonomous hardware Beep tone generator.
pub const PHUB_BASE: u32 = 0x4001_8000;
/// On-chip Stereo 16-bit Sigma-Delta ADC, 20-bit DAC, and hardware EQ.
pub const AUDIO_CODEC_BASE: u32 = 0x4001_A000;
/// Hardware Timer 0 (24-bit down-counter, keypad scan / wake timer).
pub const TIMER0_BASE: u32 = 0x4001_B000;
/// Hardware Timer 1 (24-bit down-counter, software backlight PWM timer).
pub const TIMER1_BASE: u32 = 0x4001_C000;
/// NEC IR decoder.
pub const IR_BASE: u32 = 0x4001_D000;
/// Clock tree & module gating controller.
pub const CLK_BASE: u32 = 0x4001_F000;
/// Module software reset, watchdog (`+0x10C..+0x11C`), and sysctrl.
pub const RST_WDG_BASE: u32 = 0x4002_0000;
/// 12-bit SARADC (ch7=PB24 dual PTT, ch8=PB25 6:1 battery sense).
pub const SARADC_BASE: u32 = 0x4002_1000;
/// Power management / low-power unit / RTC (`+0x100`).
pub const PMU_BASE: u32 = 0x4002_2000;
/// 180-byte battery-backed RTC-domain NVM (`PMU_BASE + 0x400`).
pub const NVM_BASE: u32 = 0x4002_2400;
/// Capacitive touch sensor (CTS).
pub const CTS_BASE: u32 = 0x4002_3000;

/// Compute the Cortex-M3 peripheral bit-band alias address for `(periph_addr, bit)`.
///
/// A single 32-bit store of `0` or `1` to this address atomically clears or sets
/// `bit` of the target MMIO register without read-modify-write races.
#[inline(always)]
pub const fn bitband_periph_addr(periph_addr: u32, bit: u8) -> u32 {
    debug_assert!(periph_addr >= PERIPH_BASE && periph_addr < 0x4010_0000);
    debug_assert!(bit < 32);
    BITBAND_PERIPH_BASE + ((periph_addr - PERIPH_BASE) << 5) + ((bit as u32) << 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitband_matches_verified_tk11_addresses() {
        // Verified against fagci/tk11-fw AGENTS.md & spi.c:
        // GPIO_A_OUT = 0x4000_2004, bit 12 (LCD_LED) -> 0x4204_00B0
        assert_eq!(bitband_periph_addr(gpio::GPIO_A_OUT, 12), 0x4204_00B0);
        // GPIO_B_OUT = 0x4000_202C, bit 3 (LCD_CS) -> 0x4204_058C
        assert_eq!(bitband_periph_addr(gpio::GPIO_B_OUT, 3), 0x4204_058C);
        // GPIO_B_OUT = 0x4000_202C, bit 5 (BK_CLK) -> 0x4204_0594
        assert_eq!(bitband_periph_addr(gpio::GPIO_B_OUT, 5), 0x4204_0594);
    }
}
