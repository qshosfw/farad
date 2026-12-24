//! DAC1 peripheral registers for PY32F071.
//!
//! DAC1 is on APB1. Channel 1 output is on PA4 (VOICE_DAC).

use crate::APB1_BASE;

pub const DAC_BASE: u32 = APB1_BASE + 0x7400; // 0x4000_7400

pub const DAC_CR: *mut u32 = DAC_BASE as *mut u32;
pub const DAC_SWTRIGR: *mut u32 = (DAC_BASE + 0x04) as *mut u32;
pub const DAC_DHR12R1: *mut u32 = (DAC_BASE + 0x08) as *mut u32;
pub const DAC_DHR12L1: *mut u32 = (DAC_BASE + 0x0C) as *mut u32;
pub const DAC_DHR8R1: *mut u32 = (DAC_BASE + 0x10) as *mut u32;
pub const DAC_DOR1: *const u32 = (DAC_BASE + 0x2C) as *const u32;

pub const CR_EN1: u32 = 1 << 0;
pub const CR_BOFF1: u32 = 1 << 1;
pub const CR_TEN1: u32 = 1 << 2;
pub const CR_TSEL1_MASK: u32 = 0b111 << 3;
pub const CR_TSEL1_TIM7: u32 = 0b010 << 3;
pub const CR_TSEL1_SWTRIG: u32 = 0b111 << 3;
pub const CR_WAVE1_MASK: u32 = 0b11 << 6;
pub const CR_WAVE1_NONE: u32 = 0b00 << 6;
pub const CR_WAVE1_NOISE: u32 = 0b01 << 6;
pub const CR_WAVE1_TRIANGLE: u32 = 0b10 << 6;
pub const CR_MAMP1_MASK: u32 = 0b1111 << 8;
pub const CR_MAMP1_127: u32 = 0b0110 << 8;
pub const CR_MAMP1_511: u32 = 0b1000 << 8;
pub const CR_DMAEN1: u32 = 1 << 12;
pub const SWTRIGR_SWTRIG1: u32 = 1 << 0;

/// Encode `DAC_CR.MAMP1[3:0]` (`0..=11`) into register bit positions `11:8`.
#[inline(always)]
pub const fn cr_mamp1(bits: u8) -> u32 {
    ((bits as u32) & 0x0F) << 8
}

/// Select the closest hardware `MAMP1` code (`0..=11`) and triangle peak amplitude (`1..=4095`).
#[inline(always)]
pub const fn mamp_for_amplitude(amp: u16) -> (u32, u32) {
    let bits = if amp <= 2 {
        0u8
    } else if amp <= 5 {
        1
    } else if amp <= 11 {
        2
    } else if amp <= 23 {
        3
    } else if amp <= 47 {
        4
    } else if amp <= 95 {
        5
    } else if amp <= 191 {
        6
    } else if amp <= 383 {
        7
    } else if amp <= 767 {
        8
    } else if amp <= 1535 {
        9
    } else if amp <= 3071 {
        10
    } else {
        11
    };
    let peak = (1u32 << bits) * 2 - 1;
    (cr_mamp1(bits), peak)
}
