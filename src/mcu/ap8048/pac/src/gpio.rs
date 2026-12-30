//! AP8048 GPIO register offsets (Banks A, B, C).
//!
//! Each bank occupies 10 contiguous 32-bit registers (40 bytes / `0x28` stride)
//! starting at `GPIO_BASE` (`0x4000_2000`).

use crate::GPIO_BASE;

/// Register stride between GPIO banks (`10 * 4 = 0x28` bytes).
pub const BANK_STRIDE: u32 = 0x28;

/// Bank base addresses.
pub const GPIOA_BASE: u32 = GPIO_BASE;
pub const GPIOB_BASE: u32 = GPIO_BASE + BANK_STRIDE;
pub const GPIOC_BASE: u32 = GPIO_BASE + (BANK_STRIDE * 2);

/// Per-bank register byte offsets.
pub const IN_OFFSET: u32 = 0x00;
pub const OUT_OFFSET: u32 = 0x04;
pub const IE_OFFSET: u32 = 0x08;
pub const OE_OFFSET: u32 = 0x0C;
/// Pull-up/pull-down drive strength (`0`: 20 uA weak, `1`: 70 uA strong).
pub const DS_OFFSET: u32 = 0x10;
/// Digital output drive strength (`0`: 8 mA low-EMI, `1`: 24 mA).
pub const OUTDS_OFFSET: u32 = 0x14;
/// Pull-up / pull-down encoding `{PU, PD}`:
/// `00` = pull-up, `01` = analog input (AIN), `10` = floating, `11` = pull-down.
pub const PU_OFFSET: u32 = 0x18;
pub const PD_OFFSET: u32 = 0x1C;
pub const PULLDOWN1_OFFSET: u32 = 0x20;
pub const PULLDOWN2_OFFSET: u32 = 0x24;

// Convenience absolute register addresses for Bank A/B/C.
pub const GPIO_A_IN: u32 = GPIOA_BASE + IN_OFFSET;
pub const GPIO_A_OUT: u32 = GPIOA_BASE + OUT_OFFSET;
pub const GPIO_B_IN: u32 = GPIOB_BASE + IN_OFFSET;
pub const GPIO_B_OUT: u32 = GPIOB_BASE + OUT_OFFSET;
pub const GPIO_C_IN: u32 = GPIOC_BASE + IN_OFFSET;
pub const GPIO_C_OUT: u32 = GPIOC_BASE + OUT_OFFSET;

/// Interrupt register block indices (word offsets from `GPIO_BASE`).
pub const GPIO_A_INT_BASE: u32 = GPIO_BASE + (0x1F * 4);
pub const GPIO_B_INT_BASE: u32 = GPIO_BASE + (0x23 * 4);
pub const GPIO_C_INT_BASE: u32 = GPIO_BASE + (0x27 * 4);
