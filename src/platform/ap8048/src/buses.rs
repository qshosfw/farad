//! High-performance, EMI-safe TK11 hardware bus implementations:
//! - [`Tk11LcdBus`]: `SPIM1` Mode 3 (1.5 MHz, 8 mA low-EMI) + automatic DMA for SRAM slices
//! - [`Tk11DualRadioBus`]: Atomic bit-band dual-chain SPI (`U201` BK4829 + `U200` BK4819N)
//!   with IRQ-safe critical sections, keypad-safe idle restoration, and hardware-enforced
//!   [`Tk11TxGate`] register scrubbing
//! - [`Tk11FlashStorage`]: Write-fenced [`BlockDevice`] over the 2 MiB internal Quad-IO NOR

use ap8048_hal::flash::{FlashError, PAGE_BYTES, ProtectedFlash, SECTOR_BYTES, is_xip_pointer};
use ap8048_hal::gpio::DriveStrength;
use ap8048_hal::periph::spim;
use bsp_tk11::safety::Tk11TxGate;
use kern_platform_traits::display::CommandDisplayBus;
use kern_platform_traits::radio::{ChainId, MultiChainRadioBus, RadioBus, RfConversion};
use kern_platform_traits::spi::SpiDevice;
use kern_platform_traits::storage::{BlockDevice, StorageError};
use kern_platform_traits::time::Delay;

use crate::platform_api::time;

// ── 1. ST7565 LCD Bus (`SPIM1` + Atomic Bit-Band CS/A0 + DMA) ───────────────

/// Zero-sized ST7565 display bus for Quansheng TK11 (`PA20/PA21` SPIM1, `PB3` CS, `PB2` A0).
#[derive(Copy, Clone, Default)]
pub struct Tk11LcdBus;

impl Delay for Tk11LcdBus {
    #[inline(always)]
    fn delay_us(&mut self, us: u32) {
        time::delay_us(us);
    }

    #[inline(always)]
    fn delay_ms(&mut self, ms: u32) {
        time::delay_ms(ms);
    }
}

impl SpiDevice for Tk11LcdBus {
    #[inline(always)]
    fn write_byte(&mut self, byte: u8) {
        let _ = spim::transfer_byte(byte);
    }

    #[inline(always)]
    fn transfer_byte(&mut self, byte: u8) -> u8 {
        spim::transfer_byte(byte)
    }

    /// Uses hardware `SPIM1` DMA for SRAM buffers `>= 16 B` (zero CPU loop overhead);
    /// uses fast PIO for short command sequences or XIP flash slices.
    #[inline]
    fn write_bytes(&mut self, buf: &[u8]) {
        if buf.len() >= 16 && !is_xip_pointer(buf.as_ptr()) {
            spim::write_dma_blocking(buf);
        } else {
            for &b in buf {
                let _ = spim::transfer_byte(b);
            }
        }
    }

    #[inline(always)]
    fn wait_idle(&mut self) {}
}

impl CommandDisplayBus for Tk11LcdBus {
    const RESET_DELAY_MS: u8 = 120;
    const BOOSTER_DELAY_MS: u8 = 40;

    #[inline(always)]
    fn cs_low(&mut self) {
        bsp_tk11::LCD_CS.set_low();
    }

    #[inline(always)]
    fn cs_high(&mut self) {
        bsp_tk11::LCD_CS.set_high();
    }

    #[inline(always)]
    fn dc_low(&mut self) {
        bsp_tk11::LCD_A0.set_low();
    }

    #[inline(always)]
    fn dc_high(&mut self) {
        bsp_tk11::LCD_A0.set_high();
    }
}

// ── 2. Dual-Transceiver Atomic Bit-Band SPI (`U201` BK4829 + `U200` BK4819N) ─

/// Hardware-enforced, IRQ-safe, bit-band atomic SPI bus for both TK11 Beken transceivers.
///
/// - `ChainId(0)` = `U201` (`BK4829`, `PA10` CS0): primary RX0 / TX / HF IF.
///   Every write passes through [`Tk11TxGate::sanitize_rx0_write`].
/// - `ChainId(1)` = `U200` (`BK4819N`, `PA11` CS1): secondary RX1 / HF & 600M LO.
pub struct Tk11DualRadioBus {
    active_chain: ChainId,
    tx_gate: Tk11TxGate,
}

impl Tk11DualRadioBus {
    pub const fn new() -> Self {
        Self {
            active_chain: ChainId(0),
            tx_gate: Tk11TxGate::new(),
        }
    }

    #[inline(always)]
    pub fn tx_gate(&self) -> &Tk11TxGate {
        &self.tx_gate
    }

    #[inline(always)]
    pub fn set_conversion(&mut self, conv: RfConversion) {
        self.tx_gate.set_conversion(conv);
    }

    #[inline(always)]
    pub fn set_tx_grant(&mut self, granted: bool, max_bias: u8, max_gain: u8) {
        self.tx_gate.set_tx_grant(granted, max_bias, max_gain);
    }

    #[inline(always)]
    fn cs_pin(chain: ChainId) -> ap8048_hal::gpio::Pin {
        if chain.0 == 0 {
            bsp_tk11::BK0_CSN
        } else {
            bsp_tk11::BK1_CSN
        }
    }

    /// Half-bit delay (~0.5 µs @ 48 MHz = 24 cycles).
    #[inline(always)]
    fn delay_half_bit() {
        cortex_m::asm::delay(24);
    }

    /// Select/turnaround delay (~1.0 µs @ 48 MHz = 48 cycles).
    #[inline(always)]
    fn delay_turnaround() {
        cortex_m::asm::delay(48);
    }

    /// Shift out 8 bits MSB-first via atomic bit-band stores.
    /// Split into 8-bit calls to avoid 16-bit compiler optimization traps.
    #[inline(always)]
    fn write_u8(mut byte: u8) {
        let mut i = 0;
        while i < 8 {
            bsp_tk11::BK_SCK.set_low();
            if (byte & 0x80) != 0 {
                bsp_tk11::BK_SDA.set_high();
            } else {
                bsp_tk11::BK_SDA.set_low();
            }
            Self::delay_half_bit();
            bsp_tk11::BK_SCK.set_high();
            Self::delay_half_bit();
            byte <<= 1;
            i += 1;
        }
    }

    /// Shift in 16 bits MSB-first via atomic bit-band reads.
    #[inline(always)]
    fn read_u16() -> u16 {
        bsp_tk11::BK_SDA.configure_input(ap8048_hal::gpio::Pull::None);
        let mut val = 0u16;
        let mut i = 0;
        while i < 16 {
            bsp_tk11::BK_SCK.set_low();
            Self::delay_half_bit();
            bsp_tk11::BK_SCK.set_high();
            Self::delay_half_bit();
            val = (val << 1) | (bsp_tk11::BK_SDA.is_high() as u16);
            i += 1;
        }
        bsp_tk11::BK_SDA.configure_output(DriveStrength::Low8mA);
        val
    }
}

impl Default for Tk11DualRadioBus {
    fn default() -> Self {
        Self::new()
    }
}

impl MultiChainRadioBus for Tk11DualRadioBus {
    const CHAIN_COUNT: usize = 2;

    #[inline(always)]
    fn select_chain(&mut self, chain: ChainId) {
        self.active_chain = chain;
    }

    fn read_reg_on(&mut self, chain: ChainId, addr: u8) -> u16 {
        let cs = Self::cs_pin(chain);
        cortex_m::interrupt::free(|_| {
            bsp_tk11::BK_SCK.set_low();
            Self::delay_turnaround();
            cs.set_low();
            Self::delay_turnaround();
            Self::write_u8(addr | 0x80);
            Self::delay_turnaround();
            let val = Self::read_u16();
            cs.set_high();
            Self::delay_turnaround();
            // Restore keypad-safe idle HIGH state on shared PB5/PB4 lines.
            bsp_tk11::BK_SCK.set_high();
            bsp_tk11::BK_SDA.set_high();
            val
        })
    }

    fn write_reg_on(&mut self, chain: ChainId, addr: u8, val: u16) {
        let safe_val = if chain.0 == 0 {
            self.tx_gate.sanitize_rx0_write(addr, val)
        } else {
            val
        };
        let cs = Self::cs_pin(chain);
        cortex_m::interrupt::free(|_| {
            bsp_tk11::BK_SCK.set_low();
            Self::delay_turnaround();
            cs.set_low();
            Self::delay_turnaround();
            Self::write_u8(addr & 0x7F);
            Self::write_u8((safe_val >> 8) as u8);
            Self::write_u8((safe_val & 0xFF) as u8);
            cs.set_high();
            Self::delay_turnaround();
            // Restore keypad-safe idle HIGH state on shared PB5/PB4 lines.
            bsp_tk11::BK_SCK.set_high();
            bsp_tk11::BK_SDA.set_high();
        });
    }
}

impl RadioBus for Tk11DualRadioBus {
    #[inline(always)]
    fn read_reg(&mut self, addr: u8) -> u16 {
        self.read_reg_on(self.active_chain, addr)
    }

    #[inline(always)]
    fn write_reg(&mut self, addr: u8, val: u16) {
        self.write_reg_on(self.active_chain, addr, val);
    }
}

// ── 3. Write-Fenced 2 MiB Internal NOR BlockDevice for KernFS v2.1 ──────────

/// KernFS v2.1 `BlockDevice` backed by AP8048CNF2's 2 MiB internal Quad-IO SPI NOR.
///
/// Enforces [`bsp_tk11::PROTECTED_FLASH_RANGES`] on every write/erase and automatically
/// splits unaligned writes into 256-byte SRAM-staged page programs.
pub struct Tk11FlashStorage {
    flash: ProtectedFlash,
}

impl Tk11FlashStorage {
    pub const fn new(info: ap8048_pac::fshc::SpiFlashInfo) -> Self {
        Self {
            flash: ProtectedFlash::new(info, bsp_tk11::PROTECTED_FLASH_RANGES),
        }
    }

    #[inline(always)]
    fn map_err(err: FlashError) -> StorageError {
        match err {
            FlashError::ProtectedRegion => StorageError::WriteProtect,
            FlashError::OutOfBounds | FlashError::Unaligned | FlashError::SourceInXip => {
                StorageError::OutOfBounds
            }
            FlashError::RomError(_) => StorageError::Busy,
        }
    }
}

impl BlockDevice for Tk11FlashStorage {
    fn read(&mut self, offset: u32, buf: &mut [u8]) -> Result<(), StorageError> {
        #[cfg(target_arch = "arm")]
        {
            self.flash.read(offset, buf).map_err(Self::map_err)
        }
        #[cfg(not(target_arch = "arm"))]
        {
            let _ = (offset, buf);
            Ok(())
        }
    }

    fn program(&mut self, offset: u32, data: &[u8]) -> Result<(), StorageError> {
        self.flash
            .validate_write(offset, data.len() as u32, false)
            .map_err(Self::map_err)?;

        #[cfg(target_arch = "arm")]
        {
            let mut cur_off = offset;
            let mut rem = data;
            let mut sram_stage = [0xFFu8; PAGE_BYTES as usize];
            while !rem.is_empty() {
                let page_rem = (PAGE_BYTES - (cur_off & (PAGE_BYTES - 1))) as usize;
                let chunk = rem.len().min(page_rem);
                let src = if is_xip_pointer(rem.as_ptr()) {
                    sram_stage[..chunk].copy_from_slice(&rem[..chunk]);
                    &sram_stage[..chunk]
                } else {
                    &rem[..chunk]
                };
                self.flash.write(cur_off, src).map_err(Self::map_err)?;
                cur_off += chunk as u32;
                rem = &rem[chunk..];
            }
        }
        #[cfg(not(target_arch = "arm"))]
        {
            let _ = PAGE_BYTES;
        }
        Ok(())
    }

    fn erase_sector(&mut self, sector: u32) -> Result<(), StorageError> {
        let addr = sector
            .checked_mul(SECTOR_BYTES)
            .ok_or(StorageError::OutOfBounds)?;
        self.flash
            .validate_write(addr, SECTOR_BYTES, true)
            .map_err(Self::map_err)?;
        #[cfg(target_arch = "arm")]
        {
            self.flash
                .erase_sectors(addr, SECTOR_BYTES)
                .map_err(Self::map_err)?;
        }
        Ok(())
    }

    #[inline(always)]
    fn sector_size(&self) -> u32 {
        SECTOR_BYTES
    }

    #[inline(always)]
    fn total_sectors(&self) -> u32 {
        ap8048_hal::flash::FLASH_CAPACITY_BYTES / SECTOR_BYTES
    }
}
