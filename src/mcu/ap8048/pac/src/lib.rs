//! # MVSilicon AP8048 Peripheral Access Crate
//!
//! Minimal, hand-rolled register map for the MVSilicon AP8048 (ARM Cortex-M3)
//! used in the Quansheng TK11 transceiver.
//!
//! Addresses and IRQ slots are grounded against the AP8048 SDK (`MVs18_01_07`),
//! `tk11-v3sch.pdf`, and verified hardware bring-up (`fagci/tk11-fw`).
//!
//! ## Memory Map (AP8048)
//!
//! | Region            | Base Address   | Notes                                    |
//! |-------------------|----------------|------------------------------------------|
//! | XIP SPI NOR Flash | `0x0000_0000`  | 2 MiB; stock bootloader `0x0000..0x7FFF` |
//! | Application Image | `0x0000_8000`  | Metadata header @ `+0x80..+0xFF`         |
//! | SRAM              | `0x2000_0000`  | 64 KiB usable CPU SRAM                   |
//! | Peripherals       | `0x4000_0000`  | APB/AHB MMIO peripheral bus              |
//! | Periph Bit-Band   | `0x4200_0000`  | Atomic 1-bit peripheral alias region     |
//! | Cortex-M3 PPB     | `0xE000_0000`  | NVIC, SysTick, SCB                       |

#![no_std]

pub mod gpio;
pub mod interrupt;
pub mod metadata;

pub use interrupt::{Interrupt, NVIC_PRIO_BITS};
pub use metadata::Ap8048BootHeader;

// ── Memory & Bus Base Addresses ─────────────────────────────────────────────

/// External SPI NOR Flash mapped XIP on the FSHC code bus.
pub const XIP_FLASH_BASE: u32 = 0x0000_0000;
/// Application vector table origin after the 32 KiB stock bootloader (`boot_6.00.01`).
pub const APP_FLASH_ORIGIN: u32 = 0x0000_8000;
/// On-chip SRAM base address.
pub const SRAM_BASE: u32 = 0x2000_0000;
/// Peripheral MMIO base address.
pub const PERIPH_BASE: u32 = 0x4000_0000;
/// ARMv7-M peripheral bit-band alias region base address.
pub const BITBAND_PERIPH_BASE: u32 = 0x4200_0000;

// ── Verified Peripheral MMIO Base Addresses ─────────────────────────────────

/// GPIO controller base (Banks A, B, C at stride `0x28`).
pub const GPIO_BASE: u32 = 0x4000_2000;
/// BUART (console / debug UART, TX=PA25, RX=PA24 on TK11).
pub const BUART_BASE: u32 = 0x4001_5000;
/// FUART (fast UART).
pub const FUART_BASE: u32 = 0x4001_6000;
/// Hardware Timer 0 (keypad scan / wake timer).
pub const TIMER0_BASE: u32 = 0x4001_B000;
/// Hardware Timer 1 (software backlight PWM timer).
pub const TIMER1_BASE: u32 = 0x4001_C000;
/// Clock tree & module gating controller.
pub const CLK_BASE: u32 = 0x4001_F000;
/// Power management / low-power unit.
pub const PMU_BASE: u32 = 0x4002_2000;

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
