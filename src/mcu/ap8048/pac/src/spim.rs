//! AP8048 SPIM (Hardware SPI Master) MMIO register offsets (`0x4001_1000`).
//!
//! Used by the Quansheng TK11 for the ST7565 LCD (`PA20` SCK, `PA21` MOSI,
//! SPIM1 mode 3 at 1.5 MHz / 8 mA low-EMI drive to prevent RF front-end ingress).

use crate::{SPIM_BASE, bitband_periph_addr};

pub const RX_OFFSET: u32 = 0x00;
pub const TX_OFFSET: u32 = 0x04;
pub const STATUS_OFFSET: u32 = 0x1C;
pub const CTRL_OFFSET: u32 = 0x20;

pub const SPIM_RX: u32 = SPIM_BASE + RX_OFFSET;
pub const SPIM_TX: u32 = SPIM_BASE + TX_OFFSET;
pub const SPIM_STATUS: u32 = SPIM_BASE + STATUS_OFFSET;

/// Peripheral bit-band alias for SPIM transfer-done flag (`0x4001_101C` bit 0 -> `0x4222_0380`?
/// Verified from `uv-tk11-firmware-custom/App/driver/mb_flash.c`: `SPIM_DONE_BIT = 0x4222_041C`,
/// corresponding to byte `0x4001_1020`, bit 7).
pub const SPIM_DONE_BITBAND: u32 = bitband_periph_addr(SPIM_BASE + CTRL_OFFSET, 7);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spim_done_bitband_matches_tk11_hardware() {
        assert_eq!(SPIM_DONE_BITBAND, 0x4222_041C);
    }
}
