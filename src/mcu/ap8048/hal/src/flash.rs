//! Clean-room AP8048 internal 2 MiB SPI NOR Flash guard & BootROM interface.
//!
//! Uses the AP8048's built-in on-chip mask/OTP BootROM routines (`0x007C_0411..21`)
//! so XIP firmware can read, program, and erase flash sectors without linking any
//! proprietary MVSilicon `.a`/`.lib` binaries.
//!
//! Enforces compile-time/runtime write-fencing over protected regions (bootloader,
//! factory calibration, and the `0x1FF000` bootloader AES-128 chip signature).

#[cfg(target_arch = "arm")]
use pac::fshc;
use pac::fshc::SpiFlashInfo;

/// Flash erase sector granularity (4 KiB).
pub const SECTOR_BYTES: u32 = 4_096;
/// Flash page program granularity (256 B).
pub const PAGE_BYTES: u32 = 256;
/// Total internal Quad-IO SPI NOR capacity on AP8048CNF2 (2 MiB).
pub const FLASH_CAPACITY_BYTES: u32 = 2 * 1024 * 1024;

/// Typed flash error returned by [`ProtectedFlash`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FlashError {
    /// Target range overlaps a write-fenced region (bootloader, factory cal, or chip signature).
    ProtectedRegion,
    /// Target address/length exceeds flash capacity or overflows.
    OutOfBounds,
    /// Erase address or length is not 4 KiB sector-aligned.
    Unaligned,
    /// Write source buffer resides in XIP flash (AP8048 requires SRAM source buffer).
    SourceInXip,
    /// On-chip BootROM routine returned a non-zero status code.
    RomError(i32),
}

/// Checks whether `[start, start + len)` overlaps any `[lo, hi)` protected range.
#[inline]
pub const fn overlaps_protected(start: u32, len: u32, protected: &[(u32, u32)]) -> bool {
    let Some(end) = start.checked_add(len) else {
        return true;
    };
    let mut i = 0;
    while i < protected.len() {
        let (p_lo, p_hi) = protected[i];
        if start < p_hi && end > p_lo {
            return true;
        }
        i += 1;
    }
    false
}

/// Returns `true` if `ptr` points into the AP8048 XIP flash window (`0x0000_0000..0x0080_0000`).
#[inline(always)]
pub fn is_xip_pointer(ptr: *const u8) -> bool {
    (ptr as usize) < 0x0080_0000
}

/// Write-fenced wrapper over AP8048 BootROM flash primitives.
pub struct ProtectedFlash {
    info: SpiFlashInfo,
    protected: &'static [(u32, u32)],
}

impl ProtectedFlash {
    /// Construct a write-fenced flash handle for the given protected address ranges.
    pub const fn new(info: SpiFlashInfo, protected: &'static [(u32, u32)]) -> Self {
        Self { info, protected }
    }

    /// Return the 14-byte BootROM flash geometry descriptor.
    #[inline(always)]
    pub const fn info(&self) -> SpiFlashInfo {
        self.info
    }

    /// Validate a write or erase operation against capacity and write-fence rules.
    pub fn validate_write(
        &self,
        addr: u32,
        len: u32,
        require_sector_align: bool,
    ) -> Result<(), FlashError> {
        let Some(end) = addr.checked_add(len) else {
            return Err(FlashError::OutOfBounds);
        };
        if end > FLASH_CAPACITY_BYTES {
            return Err(FlashError::OutOfBounds);
        }
        if require_sector_align
            && ((addr & (SECTOR_BYTES - 1)) != 0 || (len & (SECTOR_BYTES - 1)) != 0)
        {
            return Err(FlashError::Unaligned);
        }
        if overlaps_protected(addr, len, self.protected) {
            return Err(FlashError::ProtectedRegion);
        }
        Ok(())
    }

    /// Read bytes via the on-chip BootROM routine (`0x007C_0411`) with IRQs masked.
    #[cfg(target_arch = "arm")]
    pub fn read(&self, addr: u32, dst: &mut [u8]) -> Result<(), FlashError> {
        let Some(end) = addr.checked_add(dst.len() as u32) else {
            return Err(FlashError::OutOfBounds);
        };
        if end > FLASH_CAPACITY_BYTES {
            return Err(FlashError::OutOfBounds);
        }
        type RomReadFn = unsafe extern "C" fn(*const SpiFlashInfo, u32, *mut u8, u32) -> i32;
        let rc = cortex_m::interrupt::free(|_| unsafe {
            let f: RomReadFn = core::mem::transmute(fshc::ROM_FLASH_READ as usize);
            f(&self.info, addr, dst.as_mut_ptr(), dst.len() as u32)
        });
        if rc == 0 {
            Ok(())
        } else {
            Err(FlashError::RomError(rc))
        }
    }

    /// Program bytes via the on-chip BootROM routine (`0x007C_0415`) after fence validation.
    /// `src` MUST reside in SRAM (never XIP flash).
    #[cfg(target_arch = "arm")]
    pub fn write(&self, addr: u32, src: &[u8]) -> Result<(), FlashError> {
        self.validate_write(addr, src.len() as u32, false)?;
        if is_xip_pointer(src.as_ptr()) {
            return Err(FlashError::SourceInXip);
        }
        type RomWriteFn = unsafe extern "C" fn(*const SpiFlashInfo, u32, *const u8, u32) -> i32;
        let rc = cortex_m::interrupt::free(|_| unsafe {
            let gates = (fshc::CLK_GATES_REG as *mut u32).read_volatile();
            (fshc::CLK_GATES_REG as *mut u32).write_volatile(gates & !fshc::CLK_GATE_FSHC_BIT);
            let f: RomWriteFn = core::mem::transmute(fshc::ROM_FLASH_WRITE as usize);
            let r = f(&self.info, addr, src.as_ptr(), src.len() as u32);
            (fshc::CLK_GATES_REG as *mut u32).write_volatile(gates);
            r
        });
        if rc == 0 {
            Ok(())
        } else {
            Err(FlashError::RomError(rc))
        }
    }

    /// Erase one or more 4 KiB sectors via the on-chip BootROM routine (`0x007C_0419`).
    #[cfg(target_arch = "arm")]
    pub fn erase_sectors(&self, addr: u32, len: u32) -> Result<(), FlashError> {
        self.validate_write(addr, len, true)?;
        type RomEraseFn = unsafe extern "C" fn(*const SpiFlashInfo, u32, u32) -> i32;
        let rc = cortex_m::interrupt::free(|_| unsafe {
            let gates = (fshc::CLK_GATES_REG as *mut u32).read_volatile();
            (fshc::CLK_GATES_REG as *mut u32).write_volatile(gates & !fshc::CLK_GATE_FSHC_BIT);
            let f: RomEraseFn = core::mem::transmute(fshc::ROM_FLASH_ERASE as usize);
            let r = f(&self.info, addr, len);
            (fshc::CLK_GATES_REG as *mut u32).write_volatile(gates);
            r
        });
        if rc == 0 {
            Ok(())
        } else {
            Err(FlashError::RomError(rc))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TK11_FENCES: &[(u32, u32)] = &[
        (0x00_0000, 0x00_8000), // Bootloader
        (0x08_0000, 0x0A_1000), // Stock channels + factory calibration
        (0x1F_F000, 0x20_0000), // Bootloader AES-128 chip signature
    ];

    #[test]
    fn write_fencing_blocks_bootloader_cal_and_signature() {
        let fl = ProtectedFlash::new(SpiFlashInfo::default(), TK11_FENCES);
        assert_eq!(
            fl.validate_write(0x00_0000, 4096, true),
            Err(FlashError::ProtectedRegion)
        );
        assert_eq!(
            fl.validate_write(0x07_F000, 8192, true),
            Err(FlashError::ProtectedRegion)
        );
        assert_eq!(
            fl.validate_write(0x0A_0340, 4, false),
            Err(FlashError::ProtectedRegion)
        );
        assert_eq!(
            fl.validate_write(0x1F_F000, 4096, true),
            Err(FlashError::ProtectedRegion)
        );
        assert_eq!(
            fl.validate_write(0x0B_0001, 4096, true),
            Err(FlashError::Unaligned)
        );
        assert_eq!(
            fl.validate_write(0x20_0000, 4096, true),
            Err(FlashError::OutOfBounds)
        );
        // KernFS user region (0x0B0000..0x1FEFFF) is permitted.
        assert_eq!(fl.validate_write(0x0B_0000, 4096, true), Ok(()));
        assert_eq!(fl.validate_write(0x1F_E000, 256, false), Ok(()));
    }
}
