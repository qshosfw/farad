//! AP8048 FSHC (SPI Flash Controller) MMIO registers & on-chip BootROM ABI.
//!
//! Register offsets at `FSHC_BASE` (`0x4000_6000`) are documented in the AP80 SDK
//! `EraseInTCM` flash driver. On the Quansheng TK11, the 4 KiB TCM pins XIP
//! `0x0000_0000..0x0000_1000` (owned by the bootloader), so user firmware at
//! `0x0000_8000` performs flash I/O either via the on-chip BootROM routines
//! (`0x007C_0411..21`) or via an `XMEM` `.ramfunc` driver targeting `FSHC_BASE`.

use crate::{BOOTROM_BASE, CLK_BASE, FSHC_BASE};

/// FSHC register byte offsets from [`FSHC_BASE`] (`0x4000_6000`).
pub const RX_FIFO_OFFSET: u32 = 0x00;
pub const TX_FIFO_OFFSET: u32 = 0x04;
pub const CTRL_OFFSET: u32 = 0x08;
pub const DATA_LEN_OFFSET: u32 = 0x0C;
pub const CMD_OFFSET: u32 = 0x10;
pub const ADDR_OFFSET: u32 = 0x14;
pub const CMD_ADDR_LEN_OFFSET: u32 = 0x18;
pub const CMD_TYPE_OFFSET: u32 = 0x1C;
pub const START_OFFSET: u32 = 0x20;
pub const FIFO_STATUS_OFFSET: u32 = 0x24;
pub const BUSY_OFFSET: u32 = 0x2C;
pub const BYPASS_HPM_OFFSET: u32 = 0x40;
pub const HPM_TRIG_OFFSET: u32 = 0x48;
pub const CRM_STATUS_OFFSET: u32 = 0x50;

pub const FSHC_CTRL: u32 = FSHC_BASE + CTRL_OFFSET;
pub const FSHC_BUSY: u32 = FSHC_BASE + BUSY_OFFSET;

/// Clock gate register (`CLK_BASE + 0x10`); bit 5 gates the FSHC controller clock.
pub const CLK_GATES_REG: u32 = CLK_BASE + 0x10;
pub const CLK_GATE_FSHC_BIT: u32 = 1 << 5;

/// On-chip mask/OTP BootROM SPI Flash entry points (Thumb addresses, bit 0 set).
/// Safe to invoke from XIP code because they execute from on-chip ROM (`0x007C_0000`).
pub const ROM_FLASH_READ: u32 = BOOTROM_BASE + 0x0411;
pub const ROM_FLASH_WRITE: u32 = BOOTROM_BASE + 0x0415;
pub const ROM_FLASH_ERASE: u32 = BOOTROM_BASE + 0x0419;
pub const ROM_FLASH_IOCTL: u32 = BOOTROM_BASE + 0x0421;

/// 14-byte packed descriptor passed to AP8048 BootROM flash routines (`SPI_FLASH_INFO`).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C, packed)]
pub struct SpiFlashInfo {
    pub mid: u8,
    pub did: u16,
    pub sqi_mode_flag: u8,
    pub sqi_write_flag: u8,
    pub capacity: u32,
    pub none_area_protect: u8,
    pub half_area_protect: u8,
    pub three_quarter_area_protect: u8,
    pub seven_eighth_area_protect: u8,
    pub all_area_protect: u8,
}

const _: () = assert!(core::mem::size_of::<SpiFlashInfo>() == 14);
