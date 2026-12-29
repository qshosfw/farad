//! Stock Quansheng bootloader profiles, DFU stub generation, and image loader.

use super::{APP_FLASH_OFFSET, FLASH_BASE, FLASH_LEN, K10PRO_APP_FLASH_OFFSET, SRAM_BASE, SRAM_LEN};

/// Multi-architecture bootloader profiles supported natively by `farad-emu`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootloaderProfile {
    /// Quansheng UV-K1 / UV-K5v3 10 KiB stock 7.0x BL (`0x0518`/`0x0530`/`0x0519`/`0x051A`/`0x05DD`).
    UvK1Stock702,
    /// Quansheng UV-K10 Pro 8 KiB stock 8.0x BL (`0x02C0`/`0x02D8`/`0x02C1`/`0x02C2`, stock LCD bar).
    UvK10ProStock802,
    /// muzkr/moto 10 KiB UF2 MSC bootloader (`VID:PID 36B7:FFFF`, `"Moto"`).
    MotoUf2,
    /// External dumped bootloader ROM (`--bootloader <path>`) executing natively on ARMv6-M.
    ExternalRom,
}

impl BootloaderProfile {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "uv-k1" | "uv-k1-7.02" | "k1" | "7.02" => Some(Self::UvK1Stock702),
            "uv-k10pro" | "uv-k10pro-8.02" | "k10pro" | "8.02" => Some(Self::UvK10ProStock802),
            "moto" | "moto-uf2" | "uf2" => Some(Self::MotoUf2),
            "external" | "rom" => Some(Self::ExternalRom),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::UvK1Stock702 => "uv-k1-7.02",
            Self::UvK10ProStock802 => "uv-k10pro-8.02",
            Self::MotoUf2 => "moto-uf2",
            Self::ExternalRom => "external",
        }
    }

    pub fn app_flash_offset(self) -> usize {
        match self {
            Self::UvK10ProStock802 => K10PRO_APP_FLASH_OFFSET,
            _ => APP_FLASH_OFFSET,
        }
    }
}


pub(super) fn crc32_mpeg2_word(mut crc: u32, word: u32) -> u32 {
    crc ^= word;
    for _ in 0..32 {
        if (crc & 0x8000_0000) != 0 {
            crc = (crc << 1) ^ 0x04C1_1DB7;
        } else {
            crc <<= 1;
        }
    }
    crc
}

pub(super) const QS_BL_OBFUS: [u8; 16] = [
    0x16, 0x6c, 0x14, 0xe6, 0x2e, 0x91, 0x0d, 0x40, 0x21, 0x35, 0xd5, 0x40, 0x13, 0x03, 0xe9, 0x80,
];

pub(super) fn is_valid_armv6m_vectors(img: &[u8]) -> bool {
    if img.len() < 8 {
        return false;
    }
    let sp = u32::from_le_bytes(img[0..4].try_into().unwrap());
    let rst = u32::from_le_bytes(img[4..8].try_into().unwrap());
    (SRAM_BASE..=SRAM_BASE + SRAM_LEN as u32).contains(&sp)
        && (sp & 3) == 0
        && (rst & 1) == 1
        && (FLASH_BASE..FLASH_BASE + FLASH_LEN as u32).contains(&(rst & !1))
}

pub(super) fn qs_bl_obfuscate(buf: &mut [u8]) {
    for (i, b) in buf.iter_mut().enumerate() {
        *b ^= QS_BL_OBFUS[i & 15];
    }
}

pub(super) fn qs_bl_crc16_xmodem(data: &[u8]) -> u16 {
    let mut crc: u16 = 0;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            if (crc & 0x8000) != 0 {
                crc = (crc << 1) ^ 0x1021;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

pub(super) fn populate_bootloader_stub(flash: &mut [u8], profile: BootloaderProfile) {
    let bl_len = profile.app_flash_offset();
    flash[..bl_len].fill(0xFF);

    // Authentic ARMv6-M RVCT vector table + trampoline at 0x0800_0000:
    //   Reset (0x0800_00D4): ldr r0, [pc, #16] (SystemInit); blx r0; ldr r0, [pc, #16] (__main); bx r0
    //   SystemInit (0x0800_0100): bx lr
    //   __main     (0x0800_0104): wfi; b .-2
    let msp: u32 = match profile {
        BootloaderProfile::UvK10ProStock802 => 0x2000_2D80,
        _ => 0x2000_2C00,
    };
    flash[0x00..0x04].copy_from_slice(&msp.to_le_bytes());
    flash[0x04..0x08].copy_from_slice(&0x0800_00D5u32.to_le_bytes());
    // Default infinite-loop vectors for NMI..SysTick
    for i in 2..16 {
        flash[i * 4..i * 4 + 4].copy_from_slice(&0x0800_00DDu32.to_le_bytes());
    }
    if profile != BootloaderProfile::MotoUf2 {
        // RVCT trampoline at 0x0800_00D4
        let tramp: [u16; 6] = [0x4804, 0x4780, 0x4804, 0x4700, 0xE7FE, 0xE7FE];
        for (idx, w) in tramp.iter().enumerate() {
            flash[0xD4 + idx * 2..0xD6 + idx * 2].copy_from_slice(&w.to_le_bytes());
        }
        flash[0xE8..0xEC].copy_from_slice(&0x0800_0101u32.to_le_bytes()); // SystemInit
        flash[0xEC..0xF0].copy_from_slice(&0x0800_0105u32.to_le_bytes()); // __main
        flash[0x100..0x102].copy_from_slice(&0x4770u16.to_le_bytes()); // bx lr
        flash[0x104..0x106].copy_from_slice(&0xBF30u16.to_le_bytes()); // wfi
        flash[0x106..0x108].copy_from_slice(&0xE7FDu16.to_le_bytes()); // b 0x104
    } else {
        // Moto UF2 non-RVCT reset loop + "Moto" tag
        flash[0xD4..0xD6].copy_from_slice(&0xE7FEu16.to_le_bytes());
        flash[0x120..0x124].copy_from_slice(b"Moto");
    }

    // Authentic USB Device Descriptor (18 B: bLength=0x12, bDescriptorType=0x01, bcdUSB=0x0200, bMaxPacket=0x40)
    let (vid, pid): (u16, u16) = match profile {
        BootloaderProfile::MotoUf2 => (0x36B7, 0xFFFF),
        _ => (0x36B7, 0x0001),
    };
    let usb_desc_off = match profile {
        BootloaderProfile::UvK10ProStock802 => 0x1E00,
        _ => 0x1F20,
    };
    let usb_desc: [u8; 18] = [
        0x12,
        0x01,
        0x00,
        0x02,
        0x00,
        0x00,
        0x00,
        0x40,
        (vid & 0xFF) as u8,
        (vid >> 8) as u8,
        (pid & 0xFF) as u8,
        (pid >> 8) as u8,
        0x00,
        0x01,
        0x01,
        0x02,
        0x03,
        0x01,
    ];
    flash[usb_desc_off..usb_desc_off + 18].copy_from_slice(&usb_desc);

    match profile {
        BootloaderProfile::UvK10ProStock802 => {
            // Version "8.02.05\0" at 0x1EBA + synthetic factory cert at 0x1F00
            flash[0x1EBA..0x1EC2].copy_from_slice(b"8.02.05\0");
            flash[0x1F00..0x1F10].copy_from_slice(&[
                0x2C, 0x40, 0xC8, 0x9B, 0x27, 0x88, 0xF2, 0xDE, 0x48, 0x11, 0x51, 0x34, 0x73, 0x26,
                0xFC, 0xEE,
            ]);
            flash[0x1F55..0x1F64].copy_from_slice(b"888620240115461");
        }
        BootloaderProfile::UvK1Stock702
        | BootloaderProfile::MotoUf2
        | BootloaderProfile::ExternalRom => {
            // Version "7.02.02\0" at 0x1F80, 16 B XOR key at 0x1FA0, factory cert ("1-sq") at 0x2700
            if profile == BootloaderProfile::UvK1Stock702 {
                flash[0x1F80..0x1F88].copy_from_slice(b"7.02.02\0");
                let mut xor_key = [0u8; 16];
                qs_bl_obfuscate(&mut xor_key);
                flash[0x1FA0..0x1FB0].copy_from_slice(&xor_key);
            }
            let cert: [u8; 104] = [
                0x2C, 0x40, 0xC8, 0x9B, 0x27, 0x88, 0xF2, 0xDE, 0x48, 0x11, 0x51, 0x34, 0x73, 0x26,
                0xFC, 0xEE, 0x8C, 0xC4, 0xF8, 0xB4, 0x44, 0xB9, 0xAD, 0xA1, 0x8B, 0x1D, 0x6D, 0x34,
                0xBD, 0xC0, 0xBB, 0xC6, 0x32, 0x14, 0x3F, 0x19, 0x81, 0x26, 0x17, 0xFC, 0x4A, 0x33,
                0xF1, 0x49, 0x30, 0x1F, 0xEF, 0x7C, 0x6A, 0xB1, 0xEC, 0x90, 0x45, 0x30, 0xEB, 0x0C,
                0xC2, 0xD3, 0x10, 0x05, 0xF4, 0x56, 0x15, 0x73, 0x02, 0xC7, 0xC6, 0x9B, 0x5F, 0xBC,
                0xFD, 0xAB, 0x40, 0x76, 0x87, 0x9F, 0xFE, 0x24, 0x78, 0x0F, 0x31, 0x2D, 0x73, 0x71,
                0x43, 0x31, 0x31, 0x31, 0x35, 0x32, 0x30, 0x32, 0x32, 0x32, 0x39, 0x30, 0x39, 0x31,
                0x36, 0x31, 0x40, 0xA4, 0x38, 0x34,
            ];
            flash[0x2700..0x2700 + cert.len()].copy_from_slice(&cert);
        }
    }
}

/// Load either a 32-bit Little-Endian ARM ELF (`\x7FELF`) or a raw `.bin` image into internal Flash.
/// Returns the vector-table base address (`0x0800_2800` or `0x0800_0000`).
pub(super) fn load_firmware_into_flash(flash: &mut [u8], img: &[u8]) -> std::io::Result<u32> {
    if img.len() >= 52 && &img[0..4] == b"\x7FELF" {
        if img[4] != 1 || img[5] != 1 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Expected 32-bit little-endian ARM ELF",
            ));
        }
        let phoff = u32::from_le_bytes(img[28..32].try_into().unwrap()) as usize;
        let phentsize = u16::from_le_bytes(img[42..44].try_into().unwrap()) as usize;
        let phnum = u16::from_le_bytes(img[44..46].try_into().unwrap()) as usize;
        let mut vtor_cand: Option<u32> = None;

        for i in 0..phnum {
            let off = phoff + i * phentsize;
            if off + 32 > img.len() {
                break;
            }
            let p_type = u32::from_le_bytes(img[off..off + 4].try_into().unwrap());
            if p_type != 1 {
                continue; // PT_LOAD == 1
            }
            let p_offset = u32::from_le_bytes(img[off + 4..off + 8].try_into().unwrap()) as usize;
            let p_paddr = u32::from_le_bytes(img[off + 12..off + 16].try_into().unwrap());
            let p_filesz = u32::from_le_bytes(img[off + 16..off + 20].try_into().unwrap()) as usize;
            if p_filesz == 0 || p_offset + p_filesz > img.len() {
                continue;
            }
            // Skip rust-lld's synthetic PT_LOAD covering the ELF header itself at p_offset == 0
            if p_offset == 0
                && img.starts_with(b"\x7FELF")
                && p_paddr < FLASH_BASE + APP_FLASH_OFFSET as u32
            {
                continue;
            }
            if (FLASH_BASE..FLASH_BASE + FLASH_LEN as u32).contains(&p_paddr) {
                let dst = (p_paddr - FLASH_BASE) as usize;
                let n = p_filesz.min(FLASH_LEN.saturating_sub(dst));
                flash[dst..dst + n].copy_from_slice(&img[p_offset..p_offset + n]);
                if vtor_cand.is_none() && n >= 8 {
                    let sp = u32::from_le_bytes(flash[dst..dst + 4].try_into().unwrap());
                    let rst = u32::from_le_bytes(flash[dst + 4..dst + 8].try_into().unwrap());
                    if (SRAM_BASE..=SRAM_BASE + SRAM_LEN as u32).contains(&sp)
                        && (FLASH_BASE..FLASH_BASE + FLASH_LEN as u32).contains(&(rst & !1))
                        && (rst & 1) == 1
                    {
                        vtor_cand = Some(p_paddr);
                    }
                }
            }
        }
        Ok(vtor_cand.unwrap_or(FLASH_BASE + APP_FLASH_OFFSET as u32))
    } else {
        // Raw firmware.bin linked at 0x0800_2800 (unless full 128 KB dump starting with SP @ 0x2000xxxx and reset @ 0x08000xxx)
        let rst_vec = if img.len() >= 8 {
            u32::from_le_bytes(img[4..8].try_into().unwrap())
        } else {
            0
        };
        let dst_off = if (0x0800_0000..0x0800_2000).contains(&rst_vec) {
            0
        } else if (0x0800_2000..0x0800_2800).contains(&rst_vec) {
            0x2000
        } else {
            APP_FLASH_OFFSET
        };
        let n = img.len().min(FLASH_LEN.saturating_sub(dst_off));
        flash[dst_off..dst_off + n].copy_from_slice(&img[..n]);
        Ok(FLASH_BASE + dst_off as u32)
    }
}

