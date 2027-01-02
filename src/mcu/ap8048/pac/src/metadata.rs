//! AP8048 bootloader image metadata block (`0x80..0xFF`, 128 bytes).
//!
//! The stock TK11 bootloader (`0x0000_0000..0x0000_7FFF`, `boot_4.x/5.x` encrypted XIP
//! or `boot_6.x–8.x` plaintext XIP) validates this exact header immediately after the
//! 32-word vector table (`0x00..0x7F`) before branching to `Reset_Handler` (code begins
//! at `0x100`). Shifting these offsets by `+0x20` causes cold-boot rejection.
//!
//! Per Quansheng's `BootExample` (`boot.c::jump_to_code_addr`), the bootloader disables
//! Cache/SysTick/IRQs, sets `SCB->VTOR = 0x8000`, and branches directly to `*(0x8004)`
//! without reloading `MSP`; the application's `Reset_Handler` MUST load `MSP` and
//! execute `cpsie i; cpsie f` on entry.

/// Canonical AP8048 SDK code format identifier (`0xB0BE_BDC9`).
pub const AP8048_CODE_IDENT: u32 = 0xB0BE_BDC9;

/// Sentinel value telling the AP8048 bootloader to skip size/CRC/encryption checks.
pub const BOOT_CHECK_DISABLED: u32 = 0xFFFF_FFFF;

/// Fixed 128-byte AP8048 firmware metadata header placed at image offset `0x80..0xFF`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Ap8048BootHeader {
    /// `0x80`: Image size in bytes (`0xFFFF_FFFF` disables size check).
    pub image_size: u32,
    /// `0x84..0x8B`: Product ID & checksum (`0xFF` filled).
    pub pid_chksum: [u8; 8],
    /// `0x8C`: Constant data partition base (`0x0010_0000` on TK11).
    pub const_data_addr: u32,
    /// `0x90`: User data partition base (`0x001A_0000` on TK11).
    pub user_data_addr: u32,
    /// `0x94`: SDK version bytes (`[0x12, 0x02, 0x00, 0x01]` = `v1.0.2.18`).
    pub sdk_ver: [u8; 4],
    /// `0x98`: Firmware CRC (`0xFFFF_FFFF` disables CRC check).
    pub code_crc: u32,
    /// `0x9C`: Code format identifier (`0xB0BE_BDC9`).
    pub code_ident: u32,
    /// `0xA0`: 32.768 kHz oscillator load capacitance trim (`0x0000_0706`).
    pub osc32k_cap: u32,
    /// `0xA4..0xFB`: Reserved user zone (`0xFF` filled).
    pub user_reserved: [u8; 88],
    /// `0xFC..0xFF`: Code encryption flag (`0xFFFF_FFFF` in plaintext builds).
    pub code_encryp_flag: u32,
}

const _: () = assert!(core::mem::size_of::<Ap8048BootHeader>() == 128);

impl Ap8048BootHeader {
    /// Hardware-verified TK11 metadata header compatible with stock bootloaders.
    pub const TK11_DEFAULT: Self = Self {
        image_size: BOOT_CHECK_DISABLED,
        pid_chksum: [0xFF; 8],
        const_data_addr: 0x0010_0000,
        user_data_addr: 0x001A_0000,
        sdk_ver: [0x12, 0x02, 0x00, 0x01],
        code_crc: BOOT_CHECK_DISABLED,
        code_ident: AP8048_CODE_IDENT,
        osc32k_cap: 0x0000_0706,
        user_reserved: [0xFF; 88],
        code_encryp_flag: BOOT_CHECK_DISABLED,
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::offset_of;

    #[test]
    fn header_field_offsets_match_boot_6_00_01() {
        assert_eq!(core::mem::size_of::<Ap8048BootHeader>(), 128);
        assert_eq!(0x80 + offset_of!(Ap8048BootHeader, image_size), 0x80);
        assert_eq!(0x80 + offset_of!(Ap8048BootHeader, const_data_addr), 0x8C);
        assert_eq!(0x80 + offset_of!(Ap8048BootHeader, user_data_addr), 0x90);
        assert_eq!(0x80 + offset_of!(Ap8048BootHeader, sdk_ver), 0x94);
        assert_eq!(0x80 + offset_of!(Ap8048BootHeader, code_crc), 0x98);
        assert_eq!(0x80 + offset_of!(Ap8048BootHeader, code_ident), 0x9C);
        assert_eq!(0x80 + offset_of!(Ap8048BootHeader, osc32k_cap), 0xA0);
        assert_eq!(0x80 + offset_of!(Ap8048BootHeader, code_encryp_flag), 0xFC);
    }
}
