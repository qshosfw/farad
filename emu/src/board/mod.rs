//! UV-K1 / UV-K5v3 board-level peripheral models:
//! - ST7565 128×64 monochrome/dithered SPI LCD controller
//! - PY25Q16 2 MiB SPI NOR Flash with optional persistent file backing & test corruption/blank modes
//! - BK4829 / BK4819 3-wire RF transceiver register & telemetry model
//! - 5×4 Keypad Matrix + dedicated PTT pin

pub const FLASH_SIZE: usize = 2 * 1024 * 1024;
pub const SECTOR_SIZE: usize = 4096;

/// RLE-compressed factory radio calibration (512 B) placed at SPI flash `0x010000` in `Normal` mode.
const DEFAULT_CALIB_RLE: [u8; 310] = [
    0x0A, 0x53, 0x55, 0x57, 0x59, 0x5B, 0x5D, 0x5F, 0x62, 0x65, 0xFF, 0x06, 0x05, 0x50, 0x52, 0x54,
    0x56, 0x58, 0x5A, 0x5C, 0x5F, 0x62, 0xFF, 0x06, 0x5A, 0x2D, 0x29, 0x26, 0x23, 0x20, 0x1D, 0x1A,
    0x17, 0x14, 0xFF, 0x06, 0x64, 0x30, 0x2D, 0x29, 0x26, 0x23, 0x20, 0x1D, 0x1A, 0x17, 0xFF, 0x06,
    0x5A, 0x14, 0x11, 0x0E, 0x0B, 0x08, 0x03, 0x02, 0x02, 0x02, 0xFF, 0x06, 0x64, 0x11, 0x0E, 0x0B,
    0x08, 0x05, 0x05, 0x04, 0x04, 0x04, 0xFF, 0x06, 0x32, 0x58, 0x5B, 0x5E, 0x60, 0x63, 0x65, 0x67,
    0x69, 0x6B, 0xFF, 0x06, 0x28, 0x55, 0x58, 0x5B, 0x5D, 0x60, 0x62, 0x64, 0x66, 0x68, 0xFF, 0x06,
    0x41, 0x32, 0x2D, 0x28, 0x24, 0x21, 0x1E, 0x1A, 0x17, 0x16, 0xFF, 0x06, 0x46, 0x37, 0x32, 0x2D,
    0x28, 0x25, 0x22, 0x1E, 0x1B, 0x19, 0xFF, 0x06, 0x5A, 0x19, 0x0F, 0x0A, 0x09, 0x08, 0x07, 0x06,
    0x05, 0x04, 0xFF, 0x06, 0x64, 0x1E, 0x14, 0x0F, 0x0D, 0x0C, 0x0B, 0x0A, 0x09, 0x08, 0xFF, 0x06,
    0x6E, 0x00, 0x78, 0x00, 0x82, 0x00, 0x8C, 0x00, 0xB4, 0x00, 0xBE, 0x00, 0xC8, 0x00, 0xD2, 0x00,
    0x32, 0x32, 0x32, 0x64, 0x64, 0x64, 0x8C, 0x8C, 0x8C, 0xFF, 0x07, 0x32, 0x32, 0x32, 0x64, 0x64,
    0x64, 0x8C, 0x8C, 0x8C, 0xFF, 0x07, 0x4B, 0x4B, 0x4B, 0x78, 0x78, 0x78, 0xA0, 0xA0, 0xA0, 0xFF,
    0x07, 0x32, 0x32, 0x32, 0x64, 0x64, 0x64, 0x8C, 0x8C, 0x8C, 0xFF, 0x07, 0x5A, 0x5A, 0x5A, 0x64,
    0x64, 0x64, 0xA0, 0xA0, 0xA0, 0xFF, 0x07, 0x4B, 0x4B, 0x4B, 0x78, 0x78, 0x78, 0xA0, 0xA0, 0xA0,
    0xFF, 0x07, 0x32, 0x32, 0x32, 0x64, 0x64, 0x64, 0x94, 0x8C, 0x8C, 0xFF, 0x07, 0x9E, 0x05, 0x02,
    0x08, 0x5A, 0x08, 0xB3, 0x08, 0x0A, 0x09, 0x28, 0x0A, 0xFF, 0x04, 0x1E, 0x00, 0x32, 0x00, 0x46,
    0x00, 0x5A, 0x00, 0x6E, 0x00, 0x82, 0x00, 0x96, 0x00, 0xAA, 0x00, 0xC8, 0x00, 0xE6, 0x00, 0xFF,
    0x04, 0x14, 0x00, 0x28, 0x00, 0x3C, 0x00, 0x50, 0x00, 0x64, 0x00, 0x78, 0x00, 0x8C, 0x00, 0xA0,
    0x00, 0xBE, 0x00, 0xDC, 0x00, 0xFF, 0x04, 0x08, 0x0E, 0x13, 0x18, 0x1E, 0xFF, 0x03, 0x04, 0x00,
    0x46, 0x00, 0x50, 0x00, 0x37, 0x0E,
];

pub fn expand_default_calibration() -> [u8; 512] {
    let mut dst = [0xFFu8; 512];
    let mut i = 0;
    let mut o = 0;
    while i < DEFAULT_CALIB_RLE.len() {
        let b = DEFAULT_CALIB_RLE[i];
        i += 1;
        if b == 0xFF {
            o += DEFAULT_CALIB_RLE[i] as usize;
            i += 1;
        } else {
            dst[o] = b;
            o += 1;
        }
    }
    dst
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlashInitMode {
    /// Load from disk (or create blank + factory calib at `0x010000`).
    Normal,
    /// Brand-new blank erased SPI flash (`0xFF`), with factory calib at `0x010000`.
    BlankWithCalib,
    /// Completely blank erased SPI flash (`0xFF` everywhere, no factory calib).
    BlankNoCalib,
    /// Corrupted non-blank superblocks at `0x0000` / `0x1000` (with factory calib at `0x010000`).
    Corrupt,
}


mod bk1080;
mod bk4829;
mod display;
mod flash;
mod keypad;

pub use bk1080::Bk1080Chip;
pub use bk4829::Bk4829Chip;
pub use display::St7565Panel;
pub use flash::Py25q16Flash;
pub use keypad::{KeypadMatrix, key_name_to_bit};

#[cfg(test)]
mod tests {
    use super::*;

    fn spi_cmd(f: &mut Py25q16Flash, bytes: &[u8]) {
        f.set_cs(true);
        for &b in bytes {
            f.transfer(b);
        }
        f.set_cs(false);
    }

    fn bk_write(bk: &mut Bk4829Chip, reg: u8, val: u16) {
        bk.on_pins(false, false, false);
        let frame = ((reg as u32 & 0x7F) << 16) | (val as u32);
        for bit in (0..24).rev() {
            let sda = ((frame >> bit) & 1) != 0;
            bk.on_pins(false, false, sda);
            bk.on_pins(false, true, sda);
        }
        bk.on_pins(true, true, true);
    }

    #[test]
    fn py25q16_power_cut_drops_writes_deterministically_and_counts_wear() {
        let mut flash = Py25q16Flash::new(None, true, FlashInitMode::BlankNoCalib).unwrap();
        // Arm power cut after 2 programmed bytes.
        flash.arm_power_cut(2);
        spi_cmd(&mut flash, &[0x06]); // WREN
        spi_cmd(&mut flash, &[0x02, 0x00, 0x00, 0x00, 0xAA, 0xBB, 0xCC, 0xDD]);
        assert!(flash.power_cut_triggered);
        assert_eq!(flash.program_bytes, 2);
        assert_eq!(&flash.data[0..4], &[0xAA, 0xBB, 0xFF, 0xFF]);

        // Clearing power cut restores normal 4 KB sector erase & wear tracking.
        flash.clear_power_cut();
        spi_cmd(&mut flash, &[0x06]);
        spi_cmd(&mut flash, &[0x20, 0x00, 0x00, 0x00]);
        assert_eq!(flash.erases, 1);
        assert_eq!(&flash.data[0..4], &[0xFF, 0xFF, 0xFF, 0xFF]);
    }

    #[test]
    fn bk4829_models_tx_mute_dds_and_reg02_irq_latch() {
        let mut bk = Bk4829Chip::new();
        assert_eq!(bk.regs[0x00], 0x4829);

        // Carrier + CTCSS match raises REG_0C[0] and latches into REG_02 on write-0.
        bk.set_rf_signal_full(-75, true, true, false);
        assert_ne!(bk.regs[0x0C] & 0x0001, 0);
        assert_ne!(bk.regs[0x0C] & (1 << 10), 0);
        bk_write(&mut bk, 0x02, 0x0000);
        assert_eq!(bk.regs[0x0C] & 0x0001, 0);
        assert_ne!(bk.regs[0x02] & (1 << 2), 0);

        // Verify TX active, REG_50[15] mute detection, and REG_71 DDS decode (1750 Hz).
        bk_write(&mut bk, 0x30, 0xC3FA);
        assert!(bk.is_tx_active());
        bk_write(&mut bk, 0x50, 0xBB18);
        assert!(bk.is_tx_audio_muted());
        bk_write(&mut bk, 0x50, 0x3B18);
        assert!(!bk.is_tx_audio_muted());
        bk_write(&mut bk, 0x71, 18_068); // 1750 * 10.3244
        assert!((1748..=1752).contains(&bk.tone1_hz()));
    }

    #[test]
    fn bk4829_virtual_air_selectivity_dtmf_and_fsk_fifo() {
        let mut bk = Bk4829Chip::new();
        // Tune directly onto default 145.500 MHz station (-72 dBm)
        let f_10hz = 145_500_000u32 / 10;
        bk_write(&mut bk, 0x38, (f_10hz & 0xFFFF) as u16);
        bk_write(&mut bk, 0x39, (f_10hz >> 16) as u16);
        assert_eq!(bk.tuned_freq_hz(), 145_500_000);
        assert!(bk.rssi_dbm_live() >= -74, "on-channel RSSI should match virtual station");
        assert_ne!(bk.regs[0x0C] & (1 << 1), 0, "squelch/carrier should open on station");

        // Tune 100 kHz off-channel -> noise floor
        let f_off = 145_600_000u32 / 10;
        bk_write(&mut bk, 0x38, (f_off & 0xFFFF) as u16);
        bk_write(&mut bk, 0x39, (f_off >> 16) as u16);
        assert!(bk.rssi_dbm_live() <= -120);
        assert_eq!(bk.regs[0x0C] & (1 << 1), 0);

        // DTMF injection updates REG_0B[11:8] and raises IRQ bit 11
        assert!(bk.inject_dtmf('#'));
        assert_eq!(bk.last_dtmf_nibble(), 0xF);
        bk_write(&mut bk, 0x02, 0x0000);
        assert_ne!(bk.regs[0x02] & (1 << 11), 0);

        // FSK RX & TX FIFO via REG_5F
        assert_eq!(bk.inject_fsk_bytes(&[0xDE, 0xAD, 0xBE, 0xEF]), 2);
        assert_eq!(bk.fsk_rx_fifo.len(), 2);
        bk_write(&mut bk, 0x5F, 0xCAFE);
        assert_eq!(bk.drain_fsk_tx_bytes(), vec![0xFE, 0xCA]);
    }

    fn bk_read(bk: &mut Bk4829Chip, reg: u8) -> u16 {
        // Exact match for `src/board/uv-k1/src/board/buses.rs::RadioBus::read_reg`
        bk.on_pins(true, false, false);
        bk.on_pins(false, false, false);
        let cmd = reg | 0x80;
        for bit in (0..8).rev() {
            let sda = ((cmd >> bit) & 1) != 0;
            bk.on_pins(false, false, sda);
            bk.on_pins(false, true, sda);
        }
        bk.on_pins(false, false, true);
        let mut val = 0u16;
        for _ in 0..16 {
            val <<= 1;
            if bk.sda_out {
                val |= 1;
            }
            bk.on_pins(false, true, true);
            bk.on_pins(false, false, true);
        }
        bk.on_pins(true, true, true);
        val
    }

    #[test]
    fn bk4829_spi_readback_preserves_all_16_bits_without_shift() {
        let mut bk = Bk4829Chip::new();
        assert_eq!(bk_read(&mut bk, 0x00), 0x4829);
        assert_eq!(bk_read(&mut bk, 0x33), 0x9000);
        bk_write(&mut bk, 0x33, 0x9043);
        assert_eq!(bk_read(&mut bk, 0x33), 0x9043);
        // Repeated read-modify-write must never shift or drop bits [1:0] (BT_EN / GPS_EN)
        for _ in 0..10 {
            let v = bk_read(&mut bk, 0x33);
            bk_write(&mut bk, 0x33, v);
        }
        assert_eq!(bk_read(&mut bk, 0x33), 0x9043);
    }
}
