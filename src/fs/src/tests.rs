//! Host Test Suite for KernFS v2 (Power-Cut Fuzz, Wear Leveling, Large Files, Directories, Bad Blocks).

extern crate std;
use std::vec;
use std::vec::Vec;

use crate::device::{BlockDevice, FsError};
use crate::format::BlockHeader;
use crate::fs::KernFS;
use crypto::crc::CrcEngine;

struct SmallFlash {
    data: [u8; 16 * 4096],
    program_ops: usize,
    fail_on_op: Option<usize>,
    fail_erase_block: Option<usize>,
}

impl SmallFlash {
    fn new() -> Self {
        Self {
            data: [0xFF; 16 * 4096],
            program_ops: 0,
            fail_on_op: None,
            fail_erase_block: None,
        }
    }
}

impl BlockDevice for SmallFlash {
    const TOTAL_BLOCKS: usize = 16;
    type BlockTable = [u8; 16];

    fn read(&mut self, offset: usize, buf: &mut [u8]) -> Result<(), FsError> {
        if offset + buf.len() > self.data.len() {
            return Err(FsError::IoError);
        }
        buf.copy_from_slice(&self.data[offset..offset + buf.len()]);
        Ok(())
    }

    fn program(&mut self, offset: usize, data: &[u8]) -> Result<(), FsError> {
        if offset + data.len() > self.data.len() {
            return Err(FsError::IoError);
        }
        self.program_ops += 1;
        if let Some(cut) = self.fail_on_op
            && self.program_ops >= cut
        {
            return Err(FsError::IoError);
        }
        for (i, &b) in data.iter().enumerate() {
            self.data[offset + i] &= b;
        }
        Ok(())
    }

    fn erase_sector(&mut self, sector_addr: usize) -> Result<(), FsError> {
        let block = sector_addr / Self::BLOCK_SIZE;
        if self.fail_erase_block == Some(block) {
            return Err(FsError::IoError);
        }
        let start = sector_addr;
        let end = start + Self::BLOCK_SIZE;
        if end > self.data.len() {
            return Err(FsError::IoError);
        }
        self.data[start..end].fill(0xFF);
        Ok(())
    }
}

struct FullFlash {
    data: Vec<u8>,
}

impl FullFlash {
    fn new() -> Self {
        Self {
            data: vec![0xFF; 512 * 4096],
        }
    }
}

impl BlockDevice for FullFlash {
    const TOTAL_BLOCKS: usize = 512;
    type BlockTable = [u8; 512];

    fn read(&mut self, offset: usize, buf: &mut [u8]) -> Result<(), FsError> {
        if offset + buf.len() > self.data.len() {
            return Err(FsError::IoError);
        }
        buf.copy_from_slice(&self.data[offset..offset + buf.len()]);
        Ok(())
    }

    fn program(&mut self, offset: usize, data: &[u8]) -> Result<(), FsError> {
        if offset + data.len() > self.data.len() {
            return Err(FsError::IoError);
        }
        for (i, &b) in data.iter().enumerate() {
            self.data[offset + i] &= b;
        }
        Ok(())
    }

    fn erase_sector(&mut self, sector_addr: usize) -> Result<(), FsError> {
        let start = sector_addr;
        let end = start + Self::BLOCK_SIZE;
        if end > self.data.len() {
            return Err(FsError::IoError);
        }
        self.data[start..end].fill(0xFF);
        Ok(())
    }
}

#[test]
fn test_inline_direct_indirect_and_read_file_at() {
    let mut flash = SmallFlash::new();
    let mut fs = KernFS::new(&mut flash);
    fs.format(None).unwrap();

    // 1. Inline (<= 16 B, 0 data pages)
    fs.write_file("/pref/small.cfg", b"hello_inline").unwrap();
    let mut out = [0u8; 32];
    let n = fs
        .read_file_at("/pref/small.cfg", 6, &mut out[..6])
        .unwrap();
    assert_eq!(&out[..n], b"inline");

    // 2. Direct (256 B) + partial CoW write_at
    let mut big = [0u8; 1024];
    for (i, b) in big.iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(7).wrapping_add(3);
    }
    fs.write_file("/user/channels.ch", &big).unwrap();
    fs.write_at("/user/channels.ch", 300, b"PATCH").unwrap();

    let mut read_back = [0u8; 1024];
    assert_eq!(
        fs.read_file("/user/channels.ch", &mut read_back).unwrap(),
        1024
    );
    assert_eq!(&read_back[300..305], b"PATCH");
    assert_eq!(&read_back[..300], &big[..300]);
    assert_eq!(&read_back[305..], &big[305..]);

    // Remount preserves all files across reboot
    let mut fs2 = KernFS::new(&mut flash);
    fs2.mount().unwrap();
    let mut s_out = [0u8; 16];
    assert_eq!(fs2.read_file("/pref/small.cfg", &mut s_out).unwrap(), 12);
    assert_eq!(&s_out[..12], b"hello_inline");
    assert_eq!(
        fs2.read_file("/user/channels.ch", &mut read_back).unwrap(),
        1024
    );
    assert_eq!(&read_back[300..305], b"PATCH");
}

#[test]
fn test_stat_info_distinguishes_files_and_dirs() {
    let mut flash = SmallFlash::new();
    let mut fs = KernFS::new(&mut flash);
    fs.format(None).unwrap();
    fs.create_dir("/apps").unwrap();
    fs.write_file("/apps/demo.pkg", &[0xA5; 42]).unwrap();

    assert_eq!(fs.stat_info("/apps").unwrap(), (0, true));
    assert_eq!(fs.stat_info("/apps/demo.pkg").unwrap(), (42, false));
    assert_eq!(fs.stat_info("/missing"), Err(FsError::NotFound));
}

#[test]
fn test_directories_metadata_rename_and_remove() {
    let mut flash = SmallFlash::new();
    let mut fs = KernFS::new(&mut flash);
    fs.format(None).unwrap();

    fs.create_dir("/user/vault").unwrap();
    fs.write_file("/user/vault/note.txt", b"secret_note_payload_123456")
        .unwrap();
    fs.set_permission("/user/vault/note.txt", 0x08).unwrap();

    fs.rename("/user/vault/note.txt", "/user/renamed.txt")
        .unwrap();
    assert!(!fs.exists("/user/vault/note.txt"));
    assert_eq!(fs.get_permission("/user/renamed.txt").unwrap(), 0x08);

    let mut items = 0usize;
    fs.list_dir("/user", 0, &mut |_name, _sz, _perm, _dir, _ino| {
        items += 1;
        true
    })
    .unwrap();
    assert_eq!(items, 2); // vault dir + renamed.txt

    // Non-empty dir delete denied; empty dir delete succeeds
    fs.write_file("/user/vault/x", b"1").unwrap();
    assert_eq!(fs.remove("/user/vault"), Err(FsError::AccessDenied));
    fs.remove("/user/vault/x").unwrap();
    fs.remove("/user/vault").unwrap();
}

#[test]
fn test_power_cut_fuzz_every_program_op() {
    let mut base = SmallFlash::new();
    {
        let mut fs = KernFS::new(&mut base);
        fs.format(None).unwrap();
        fs.write_file("/pref/a.cfg", b"v1_payload_keep_safe")
            .unwrap();
        fs.write_file("/user/b.dat", &[0xA5; 600]).unwrap();
    }

    // Determine how many program ops an update takes
    let op_count = {
        let mut probe = SmallFlash::new();
        probe.data = base.data;
        {
            let mut fs = KernFS::new(&mut probe);
            fs.mount().unwrap();
            fs.dev.program_ops = 0;
            fs.write_file("/pref/a.cfg", b"v2_new_payload_value!")
                .unwrap();
        }
        probe.program_ops
    };
    assert!(op_count >= 3);

    // Cut power after EVERY possible program op from 1..=op_count and verify volume always mounts with valid v1 OR v2!
    for cut_at in 1..=op_count {
        let mut flash = SmallFlash::new();
        flash.data = base.data;
        flash.fail_on_op = Some(cut_at);
        {
            let mut fs = KernFS::new(&mut flash);
            fs.mount().unwrap();
            let _ = fs.write_file("/pref/a.cfg", b"v2_new_payload_value!");
        }
        flash.fail_on_op = None;
        let mut fs2 = KernFS::new(&mut flash);
        fs2.mount().unwrap();
        let mut out = [0u8; 64];
        let n = fs2.read_file("/pref/a.cfg", &mut out).unwrap();
        let got = &out[..n];
        assert!(
            got == b"v1_payload_keep_safe" || got == b"v2_new_payload_value!",
            "power cut at op {cut_at} corrupted /pref/a.cfg: {:?}",
            got
        );
        // Untouched file must also stay 100% intact
        let mut bout = [0u8; 600];
        assert_eq!(fs2.read_file("/user/b.dat", &mut bout).unwrap(), 600);
        assert!(bout.iter().all(|&b| b == 0xA5));
    }
}

#[test]
fn test_format_resurrection_prevented_by_epoch() {
    let mut flash = SmallFlash::new();
    {
        let mut fs = KernFS::new(&mut flash);
        fs.format(None).unwrap();
        for _ in 0..10 {
            fs.write_file("/user/ghost.txt", b"old_epoch_data").unwrap();
        }
    }
    let mut fs = KernFS::new(&mut flash);
    fs.format(None).unwrap();
    assert!(!fs.exists("/user/ghost.txt"));
    let mut fs2 = KernFS::new(&mut flash);
    fs2.mount().unwrap();
    assert!(!fs2.exists("/user/ghost.txt"));
}

#[test]
fn test_bit_rot_detection_on_data_page() {
    let mut flash = SmallFlash::new();
    {
        let mut fs = KernFS::new(&mut flash);
        fs.format(None).unwrap();
        let payload = [0x5Au8; 300];
        fs.write_file("/user/rot.bin", &payload).unwrap();
    }

    // Flip a bit in a committed data page payload on flash
    let mut corrupted = false;
    for b in 2..16 {
        let base = b * 4096;
        if &flash.data[base..base + 4] == b"K2BL" {
            for s in 1..=15 {
                let tag_off = base + s * 16;
                if flash.data[tag_off + 8] == 0x3F && flash.data[tag_off + 9] == 1 {
                    flash.data[base + s * 256 + 10] ^= 0x01;
                    corrupted = true;
                    break;
                }
            }
        }
        if corrupted {
            break;
        }
    }
    assert!(corrupted);

    let mut fs = KernFS::new(&mut flash);
    fs.mount().unwrap();
    let mut out = [0u8; 300];
    assert_eq!(
        fs.read_file("/user/rot.bin", &mut out),
        Err(FsError::CorruptedData)
    );
}

#[test]
fn test_bad_block_retirement_and_append_ring_log() {
    let mut flash = SmallFlash::new();
    {
        let mut fs = KernFS::new(&mut flash);
        fs.format(None).unwrap();

        // Test append and cyclic ring log
        fs.append_file("/log/events.log", b"ev1:").unwrap();
        fs.append_file("/log/events.log", b"ev2:").unwrap();
        let mut buf = [0u8; 16];
        let n = fs.read_file("/log/events.log", &mut buf).unwrap();
        assert_eq!(&buf[..n], b"ev1:ev2:");

        for i in 0..8u8 {
            fs.write_ring("/log/ring.bin", 300, &[i; 64]).unwrap();
        }
        assert!(fs.file_size("/log/ring.bin").unwrap() <= 300);
    }

    // Inject erase failure on block 5 during GC/writes
    flash.fail_erase_block = Some(5);
    let mut fs = KernFS::new(&mut flash);
    fs.mount().unwrap();
    for i in 0..40u8 {
        let _ = fs.write_file("/user/churn.dat", &[i; 300]);
    }
    // Filesystem remains usable and intact
    fs.write_file("/user/churn.dat", b"survives_bad_block_payload")
        .unwrap();
    let mut check = [0u8; 32];
    let n = fs.read_file("/user/churn.dat", &mut check).unwrap();
    assert_eq!(&check[..n], b"survives_bad_block_payload");
}

#[test]
fn test_wear_leveling_ratio_under_heavy_rewrites() {
    let mut flash = SmallFlash::new();
    let mut fs = KernFS::new(&mut flash);
    fs.format(None).unwrap();

    for i in 0..300u32 {
        fs.write_file("/pref/churn.bin", &[i as u8; 512]).unwrap();
    }

    let mut min_ec = u32::MAX;
    let mut max_ec = 0u32;
    for b in 2..16 {
        let hdr = BlockHeader::from_bytes(&flash.data[b * 4096..b * 4096 + 16]);
        min_ec = min_ec.min(hdr.erase_count);
        max_ec = max_ec.max(hdr.erase_count);
    }
    assert!(min_ec >= 1);
    assert!(
        max_ec * 2 <= min_ec * 3 + 3,
        "wear spread too wide: min={min_ec}, max={max_ec}"
    );
}

#[test]
fn test_large_volume_1000_files_and_double_indirect_file() {
    let mut flash = FullFlash::new();
    let mut fs = KernFS::new(&mut flash);
    fs.format(None).unwrap();

    // Write a 96 KB double-indirect file (> 32 KB single indirect limit)
    let mut large = [0u8; 96 * 1024];
    for (i, b) in large.iter_mut().enumerate() {
        *b = (i ^ (i >> 8)) as u8;
    }
    fs.write_file("/apps/waterfall.pkg", &large).unwrap();

    let mut verify = [0u8; 96 * 1024];
    assert_eq!(
        fs.read_file("/apps/waterfall.pkg", &mut verify).unwrap(),
        large.len()
    );
    assert_eq!(CrcEngine::crc32(&verify), CrcEngine::crc32(&large));

    // Create 1,000 files across chained MetaIdx pages
    for i in 0..1000usize {
        let mut path = [0u8; 16];
        path[..7].copy_from_slice(b"/dir/f_");
        path[7] = b'0' + ((i / 100) % 10) as u8;
        path[8] = b'0' + ((i / 10) % 10) as u8;
        path[9] = b'0' + (i % 10) as u8;
        let p = core::str::from_utf8(&path[..10]).unwrap();
        fs.write_file(p, &[(i & 0xFF) as u8; 8]).unwrap();
    }

    let mut listed = 0usize;
    let returned = fs
        .list_dir("/dir", 0, &mut |_, _, _, _, _| {
            listed += 1;
            true
        })
        .unwrap();
    assert_eq!(listed, 1000);
    assert_eq!(returned, 1000);

    // Remount and verify 1000th file + 96 KB double-indirect file
    let mut fs2 = KernFS::new(&mut flash);
    fs2.mount().unwrap();
    let mut tiny = [0u8; 8];
    assert_eq!(fs2.read_file("/dir/f_999", &mut tiny).unwrap(), 8);
    assert_eq!(tiny, [(999usize & 0xFF) as u8; 8]);
    assert_eq!(
        fs2.read_file("/apps/waterfall.pkg", &mut verify).unwrap(),
        large.len()
    );
    assert_eq!(CrcEngine::crc32(&verify), CrcEngine::crc32(&large));
}

#[test]
fn test_list_dir_returns_exact_count_and_nested_dir() {
    let mut flash = SmallFlash::new();
    let mut fs = KernFS::new(&mut flash);
    fs.format(None).unwrap();
    fs.write_file("/user/splash/demo_01.rle", b"RLE1").unwrap();
    fs.write_file("/user/splash/second.img", b"IMG2").unwrap();
    fs.write_file("/user/splash/deleted.rle", b"DEL3").unwrap();
    fs.remove("/user/splash/deleted.rle").unwrap();

    let mut seen = 0usize;
    let count = fs
        .list_dir("/user/splash", 0, &mut |_name, _sz, _perm, is_dir, _ino| {
            assert!(!is_dir);
            seen += 1;
            true
        })
        .unwrap();
    assert_eq!(count, 2);
    assert_eq!(seen, 2);
}

#[test]
fn test_mount_restores_active_files_and_rename_safety() {
    let mut flash = SmallFlash::new();
    let mut fs = KernFS::new(&mut flash);
    fs.format(None).unwrap();
    fs.write_file("/a/one.txt", b"1").unwrap();
    fs.write_file("/a/two.txt", b"22").unwrap();
    fs.write_file("/a/tmp.txt", b"333").unwrap();
    fs.remove("/a/tmp.txt").unwrap();
    assert_eq!(fs.stats().active_files, 2);

    // Remount from flash and verify active_files is restored from live non-dir inodes.
    let mut fs2 = KernFS::new(&mut flash);
    fs2.mount().unwrap();
    assert_eq!(fs2.stats().active_files, 2);

    // Prevent directory self-nesting cycle (/a -> /a/sub).
    assert_eq!(fs2.rename("/a", "/a/sub"), Err(FsError::InvalidPath));

    // Rename must invalidate hot cache so old path resolves NotFound cleanly.
    fs2.rename("/a/one.txt", "/a/moved.txt").unwrap();
    let mut buf = [0u8; 8];
    assert_eq!(
        fs2.read_file("/a/one.txt", &mut buf),
        Err(FsError::NotFound)
    );
    assert_eq!(fs2.read_file("/a/moved.txt", &mut buf).unwrap(), 1);
}

#[test]
fn test_write_at_streaming_large_files_and_gc_promotion() {
    let mut flash = FullFlash::new();
    let mut fs = KernFS::new(&mut flash);
    fs.format(None).unwrap();

    // 1. write_at on missing file at non-zero offset creates zero-filled prefix.
    fs.write_at("/user/sparse.bin", 300, b"TAIL").unwrap();
    assert_eq!(fs.file_size("/user/sparse.bin").unwrap(), 304);
    let mut sparse = vec![0u8; 304];
    assert_eq!(fs.read_file("/user/sparse.bin", &mut sparse).unwrap(), 304);
    assert!(sparse[..300].iter().all(|&b| b == 0));
    assert_eq!(&sparse[300..304], b"TAIL");

    // 2. Stream a 192 KiB file in 96-byte write_at chunks (crosses inline->direct->single_indirect & 6 L1 index pages).
    let big_size = 192 * 1024;
    let payload: Vec<u8> = (0..big_size)
        .map(|i| ((i * 31 + (i >> 8) * 17) & 0xFF) as u8)
        .collect();
    fs.write_file("/apps/huge_app.pkg", &[]).unwrap();
    let mut off = 0usize;
    while off < big_size {
        let end = (off + 96).min(big_size);
        fs.write_at("/apps/huge_app.pkg", off, &payload[off..end])
            .unwrap();
        off = end;
    }
    assert_eq!(fs.file_size("/apps/huge_app.pkg").unwrap(), big_size);
    let mut readback = vec![0u8; big_size];
    let mut r_off = 0usize;
    while r_off < big_size {
        let got = fs
            .read_file_at("/apps/huge_app.pkg", r_off, &mut readback[r_off..])
            .unwrap();
        assert!(got > 0);
        r_off += got;
    }
    assert_eq!(readback, payload);

    // 3. Reject single-indirect ceiling > 384 KiB (12 L1 roots) cleanly without orphan corruption.
    assert_eq!(
        fs.write_at("/apps/huge_app.pkg", 384 * 1024, b"X"),
        Err(FsError::CapacityFull)
    );
    assert_eq!(fs.file_size("/apps/huge_app.pkg").unwrap(), big_size);

    // 4. Verify list_dir reports exact non-zero sizes for huge & small files.
    let mut seen_huge = 0usize;
    fs.list_dir("/apps", 0, &mut |name, sz, _, is_dir, _ino| {
        if name == "huge_app.pkg" {
            assert!(!is_dir);
            seen_huge = sz;
        }
        true
    })
    .unwrap();
    assert_eq!(seen_huge, big_size);

    // 5. Force GC during DEPTH_DIRECT -> DEPTH_SINGLE_INDIRECT promotion.
    let mut sflash = SmallFlash::new();
    let mut sfs = KernFS::new(&mut sflash);
    sfs.format(None).unwrap();
    let init_2k: Vec<u8> = (0..2048).map(|i| (i & 0xFF) as u8).collect();
    sfs.write_file("/user/promo.bin", &init_2k).unwrap();
    // Exhaust free blocks with churn so promoting past 2048 B must trigger GC mid-promotion.
    for round in 0..80u8 {
        sfs.write_file("/user/churn.bin", &[round; 256]).unwrap();
    }
    sfs.write_at("/user/promo.bin", 2048, b"PROMOTED_PAST_2K")
        .unwrap();
    let mut out = vec![0u8; 2064];
    assert_eq!(sfs.read_file("/user/promo.bin", &mut out).unwrap(), 2064);
    assert_eq!(&out[..2048], &init_2k[..]);
    assert_eq!(&out[2048..2064], b"PROMOTED_PAST_2K");
}

#[test]
fn test_file_extents_indirect_physical_walk() {
    let mut sflash = SmallFlash::new();
    let mut fs = KernFS::new(&mut sflash);
    fs.format(None).unwrap();
    fs.create_dir("/boot").unwrap();
    let mut payload = [0u8; 4096];
    for (i, b) in payload.iter_mut().enumerate() {
        *b = ((i * 37) ^ (i >> 4)) as u8;
    }
    fs.write_file("/boot/test.xfw", &payload).unwrap();

    let mut l1 = [0u16; 8];
    let (depth, size) = fs.file_extents("/boot/test.xfw", &mut l1).unwrap();
    assert_eq!(depth, crate::format::DEPTH_SINGLE_INDIRECT);
    assert_eq!(size, 4096);
    assert_ne!(l1[0], 0);

    // Simulate bare-metal SPI2 read directly from raw flash backing store via L1 extents
    let raw = &fs.dev.data;
    for lpage in 0u16..16u16 {
        let idx_page = l1[(lpage >> 7) as usize] as usize;
        let idx_off = (idx_page << 8) + (((lpage & 0x7F) as usize) << 1);
        let phys = u16::from_le_bytes([raw[idx_off], raw[idx_off + 1]]) as usize;
        assert_ne!(phys, 0);
        let page_bytes = &raw[(phys << 8)..(phys << 8) + 256];
        let off = (lpage as usize) << 8;
        assert_eq!(page_bytes, &payload[off..off + 256]);
    }
}

#[test]
fn test_list_dir_ino_reads_match_path_reads() {
    let mut flash = SmallFlash::new();
    let mut fs = KernFS::new(&mut flash);
    fs.format(None).unwrap();
    fs.write_file("/apps/alpha.pkg", b"ALPHA_PAYLOAD").unwrap();
    fs.write_file("/apps/beta.mod", b"BETA").unwrap();
    fs.write_file("/apps/gamma.pkg", b"GAMMA_SECRET").unwrap();
    fs.set_permission("/apps/gamma.pkg", crate::format::ATTR_ENCRYPTED)
        .unwrap();

    let mut inos = [(0u16, [0u8; 20], 0usize); 3];
    let mut n = 0usize;
    fs.list_dir("/apps", 0, &mut |name, _sz, _perm, _dir, ino| {
        inos[n].0 = ino;
        inos[n].1[..name.len()].copy_from_slice(name.as_bytes());
        inos[n].2 = name.len();
        n += 1;
        true
    })
    .unwrap();
    assert_eq!(n, 3);
    // Inode-cursor resume: one entry per call walks the same children in the same order.
    let mut cursor = 0u16;
    for &(ino, _, _) in &inos[..n] {
        let mut got = 0u16;
        fs.list_dir("/apps", cursor, &mut |_, _, _, _, i| {
            got = i;
            false
        })
        .unwrap();
        assert_eq!(got, ino);
        cursor = got + 1;
    }
    assert_eq!(
        fs.list_dir("/apps", cursor, &mut |_, _, _, _, _| true)
            .unwrap(),
        0
    );
    for &(ino, name, len) in &inos[..n] {
        let mut path = [0u8; 32];
        path[..6].copy_from_slice(b"/apps/");
        path[6..6 + len].copy_from_slice(&name[..len]);
        let p = core::str::from_utf8(&path[..6 + len]).unwrap();
        let mut by_ino = [0u8; 16];
        if p == "/apps/gamma.pkg" {
            // Encrypted payloads stay sealed through the inode fast path too.
            assert_eq!(
                fs.read_ino_at(ino, 0, &mut by_ino),
                Err(FsError::EncryptedNoKey)
            );
            continue;
        }
        let mut by_path = [0u8; 16];
        let a = fs.read_ino_at(ino, 0, &mut by_ino).unwrap();
        let b = fs.read_file_at(p, 0, &mut by_path).unwrap();
        assert_eq!(a, b);
        assert_eq!(by_ino[..a], by_path[..b]);
    }
}

#[test]
fn test_read_ino_at_and_page_cache_coherence() {
    let mut sflash = SmallFlash::new();
    let mut fs = KernFS::new(&mut sflash);
    fs.format(None).unwrap();

    // Create a >3 KiB DEPTH_SINGLE_INDIRECT file (like .lng / .fnt packs)
    let mut data = [0u8; 4096];
    for (i, b) in data.iter_mut().enumerate() {
        *b = ((i * 13) ^ (i >> 5)) as u8;
    }
    fs.write_file("/user/ja.lng", &data).unwrap();
    fs.lookup_inode("/user/ja.lng").unwrap();
    let ino = fs.cur_ino();
    assert!(ino >= 2);

    // Repeated 8-byte binary-search-style probes within the same 256B page hit the cache
    let mut probe = [0u8; 8];
    for off in [16usize, 64, 128, 240, 1024, 1040, 1048, 3840, 4088] {
        assert_eq!(fs.read_ino_at(ino, off, &mut probe).unwrap(), 8);
        assert_eq!(&probe, &data[off..off + 8]);
    }

    // Partial write_at updates page and invalidates read cache cleanly
    let patch = *b"PATCHED!";
    fs.write_at("/user/ja.lng", 1040, &patch).unwrap();
    assert_eq!(fs.read_ino_at(ino, 1040, &mut probe).unwrap(), 8);
    assert_eq!(&probe, &patch);

    // Full overwrite preserves inode and reflects new bytes immediately
    let mut data2 = [0xAAu8; 4096];
    data2[1040..1048].copy_from_slice(b"UPDATED!");
    fs.write_file("/user/ja.lng", &data2).unwrap();
    assert_eq!(fs.read_ino_at(ino, 1040, &mut probe).unwrap(), 8);
    assert_eq!(&probe, b"UPDATED!");

    // Deleting file invalidates inode cleanly
    fs.remove("/user/ja.lng").unwrap();
    assert_eq!(fs.read_ino_at(ino, 0, &mut probe), Err(FsError::NotFound));
}

#[test]
fn test_coalesced_direct_dma_reads_and_cur_inode_extents() {
    let mut sflash = SmallFlash::new();
    let mut fs = KernFS::new(&mut sflash);
    fs.format(None).unwrap();

    let mut payload = [0u8; 5120];
    for (i, b) in payload.iter_mut().enumerate() {
        *b = ((i * 29) ^ (i >> 3) ^ 0x5A) as u8;
    }
    fs.write_file("/user/big.pkg", &payload).unwrap();
    fs.lookup_inode("/user/big.pkg").unwrap();

    let mut l1 = [0u16; crate::format::MAX_L1_ROOTS];
    let (ino, depth, size) = fs.cur_inode_extents(&mut l1).expect("extents");
    assert!(ino >= 2);
    assert_eq!(depth, crate::format::DEPTH_SINGLE_INDIRECT);
    assert_eq!(size, 5120);
    assert_ne!(l1[0], 0);

    // Full multi-page read + unaligned cross-page reads
    let mut full = [0u8; 5120];
    assert_eq!(fs.read_ino_at(ino, 0, &mut full).unwrap(), 5120);
    assert_eq!(full, payload);

    let mut unaligned = [0u8; 2777];
    assert_eq!(fs.read_ino_at(ino, 137, &mut unaligned).unwrap(), 2777);
    assert_eq!(&unaligned[..], &payload[137..137 + 2777]);
}

#[test]
fn fuzz_kernfs_power_cut_gc_and_mount_replay() {
    let scale: usize = std::env::var("KERN_FUZZ_SCALE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1)
        .clamp(1, 200);
    let rounds = 40 * scale;
    let mut rng: u64 = 0x4B46_5332_9988_7766;
    let mut next_u64 = || {
        rng ^= rng >> 12;
        rng ^= rng << 25;
        rng ^= rng >> 27;
        rng.wrapping_mul(0x2545_F491_4F6C_DD1D)
    };

    const PATHS: [&str; 4] = ["/user/a.bin", "/user/b.bin", "/pref/c.cfg", "/user/d.dat"];
    let mut sflash = SmallFlash::new();
    {
        let mut fs = KernFS::new(&mut sflash);
        fs.format(None).unwrap();
    }
    let mut shadow: [Option<Vec<u8>>; 4] = [None, None, None, None];

    for round in 0..rounds {
        let slot = (next_u64() as usize) % PATHS.len();
        let op = next_u64() % 10;
        let len = (next_u64() as usize) % 700;
        let mut payload = vec![0u8; len];
        for b in payload.iter_mut() {
            *b = (next_u64() & 0xFF) as u8;
        }

        // Inject simulated power cut every 7th round and verify crash consistency on remount
        let inject_cut = round % 7 == 6;
        if inject_cut {
            sflash.program_ops = 0;
            sflash.fail_on_op = Some(1 + ((next_u64() as usize) % 4));
        } else {
            sflash.fail_on_op = None;
        }

        let res = {
            let mut fs = KernFS::new(&mut sflash);
            fs.mount().expect("mount must survive all prior power cuts");
            if op < 7 {
                fs.write_file(PATHS[slot], &payload)
            } else {
                fs.remove(PATHS[slot])
            }
        };

        // Clear fault injection and remount to verify atomic all-or-nothing durability
        sflash.fail_on_op = None;
        let mut fs = KernFS::new(&mut sflash);
        fs.mount().expect("remount after power cut must succeed");

        let intended = if op < 7 { Some(payload) } else { None };
        let mut rbuf = [0u8; 768];
        if res.is_ok() {
            shadow[slot] = intended;
        } else {
            // Power cut during write/remove must be strictly atomic: either old state OR new state!
            let on_flash = match fs.read_file(PATHS[slot], &mut rbuf) {
                Ok(n) => Some(rbuf[..n].to_vec()),
                Err(_) => None,
            };
            assert!(
                on_flash == shadow[slot] || on_flash == intended,
                "torn/corrupted file after power cut on {}",
                PATHS[slot]
            );
            shadow[slot] = on_flash;
        }

        // Every file in the filesystem must match its exact committed shadow content.
        for (idx, path) in PATHS.iter().enumerate() {
            match &shadow[idx] {
                Some(expected) => {
                    let n = fs.read_file(path, &mut rbuf).unwrap_or_else(|e| {
                        let st = fs.stats();
                        panic!(
                            "round={round} slot={slot} op={op} inject={inject_cut} res={res:?} path={path} err={e:?} stats={st:?} meta={:?}",
                            fs.meta_pages
                        );
                    });
                    assert_eq!(&rbuf[..n], expected.as_slice());
                }
                None => {
                    assert!(fs.read_file(path, &mut rbuf).is_err());
                }
            }
        }
    }
}

#[test]
fn test_commit_inode_and_gc_never_starve_with_abandoned_partials() {
    use crate::format::{
        BLOCK_KIND_ACTIVE, BLOCK_TBL_ERASED, DATA_PAGES_PER_BLOCK, FIRST_DATA_BLOCK, TAG_KIND_DATA,
        TAG_STATE_COMMITTED,
    };

    let mut flash = SmallFlash::new();
    let mut fs = KernFS::new(&mut flash);
    fs.format(None).unwrap();

    // Write a live indirect file that must stay intact throughout GC.
    let keep: Vec<u8> = (0..4096).map(|i| ((i * 29) ^ 0xA5) as u8).collect();
    fs.write_file("/user/keep.bin", &keep).unwrap();

    // Artificially convert every remaining erased block into an abandoned partial block
    // (1 committed orphan page + 14 tail_free pages, obs = 0) so raw free_pages is huge
    // while erased_block_count() == 0 — the exact condition that previously caused
    // commit_inode_at() and proactive GC to fail with CapacityFull (NO_SPACE).
    for b in FIRST_DATA_BLOCK..SmallFlash::TOTAL_BLOCKS {
        if fs.block_table[b] == BLOCK_TBL_ERASED {
            let hdr_meta = [1u8, 0u8, BLOCK_KIND_ACTIVE, 0xFF];
            fs.dev
                .program(b * SmallFlash::BLOCK_SIZE + 12, &hdr_meta)
                .unwrap();
            let phys = crate::format::make_phys_page(b, 1);
            fs.page_buf.fill(0x55);
            fs.program_page_buf(phys, 999, 0, TAG_KIND_DATA).unwrap();
            fs.block_table[b] = ((DATA_PAGES_PER_BLOCK as u8 - 1) << 4) | 0;
        }
    }
    // Exhaust cur_alloc_block so the very next inode commit must trigger GC.
    fs.cur_alloc_page = (DATA_PAGES_PER_BLOCK + 1) as u8;
    let cur_b = fs.cur_alloc_block as usize;
    if cur_b >= FIRST_DATA_BLOCK {
        fs.block_table[cur_b] &= 0x0F;
    }
    assert_eq!(fs.erased_block_count(), 0);

    // Empty inline file creation (exact call OP_TRANSFER_OPEN makes) must GC & succeed.
    fs.write_file("/apps/fresh.pkg", &[]).unwrap();
    // Streaming a 12 KiB file in 512 B chunks must reclaim abandoned partials & succeed.
    let pkg: Vec<u8> = (0..12 * 1024)
        .map(|i| ((i * 17 + 3) & 0xFF) as u8)
        .collect();
    for (i, chunk) in pkg.chunks(512).enumerate() {
        fs.write_at("/apps/fresh.pkg", i * 512, chunk).unwrap();
    }

    // Verify both the new package and the pre-existing file survived intact after remount.
    let mut fs2 = KernFS::new(&mut flash);
    fs2.mount().unwrap();
    let mut got_pkg = vec![0u8; pkg.len()];
    assert_eq!(
        fs2.read_file("/apps/fresh.pkg", &mut got_pkg).unwrap(),
        pkg.len()
    );
    assert_eq!(got_pkg, pkg);
    let mut got_keep = vec![0u8; keep.len()];
    assert_eq!(
        fs2.read_file("/user/keep.bin", &mut got_keep).unwrap(),
        keep.len()
    );
    assert_eq!(got_keep, keep);
    let _ = TAG_STATE_COMMITTED;
}

#[test]
fn test_scrub_orphans_reclaims_leaked_committed_blocks_after_remount() {
    use crate::format::{
        BLOCK_KIND_ACTIVE, BLOCK_TBL_ERASED, FIRST_DATA_BLOCK, PAGES_PER_BLOCK, TAG_KIND_DATA,
    };

    let mut flash = SmallFlash::new();
    {
        let mut fs = KernFS::new(&mut flash);
        fs.format(None).unwrap();
        let keep: Vec<u8> = (0..2048).map(|i| (i & 0xFF) as u8).collect();
        fs.write_file("/user/keep.bin", &keep).unwrap();

        // Fill EVERY remaining erased block with unreferenced TAG_STATE_COMMITTED orphan pages
        // (ino=999, obs=0, free=0) simulating leaked pages from prior crashes/aborts.
        for b in FIRST_DATA_BLOCK..SmallFlash::TOTAL_BLOCKS {
            if fs.block_table[b] == BLOCK_TBL_ERASED {
                let hdr_meta = [2u8, 0u8, BLOCK_KIND_ACTIVE, 0xFF];
                fs.dev
                    .program(b * SmallFlash::BLOCK_SIZE + 12, &hdr_meta)
                    .unwrap();
                for s in 1..PAGES_PER_BLOCK {
                    let phys = crate::format::make_phys_page(b, s);
                    fs.page_buf.fill(0xAA);
                    fs.program_page_buf(phys, 999, s as u16, TAG_KIND_DATA)
                        .unwrap();
                }
            }
        }
    }

    // Remount: block_table sees 0 erased blocks and 0 obsolete pages in those leaked blocks.
    let mut fs = KernFS::new(&mut flash);
    fs.mount().unwrap();
    assert_eq!(fs.erased_block_count(), 0);

    // Writing a new 16 KiB file must automatically scrub orphans, reclaim blocks, and succeed.
    let payload: Vec<u8> = (0..16 * 1024).map(|i| ((i * 41) ^ 0x5C) as u8).collect();
    assert!(fs.has_space_for(payload.len()));
    fs.write_file("/apps/scrubbed.pkg", &payload).unwrap();

    let mut out = vec![0u8; payload.len()];
    assert_eq!(
        fs.read_file("/apps/scrubbed.pkg", &mut out).unwrap(),
        payload.len()
    );
    assert_eq!(out, payload);

    let mut keep_out = vec![0u8; 2048];
    assert_eq!(fs.read_file("/user/keep.bin", &mut keep_out).unwrap(), 2048);
    assert!(
        keep_out
            .iter()
            .enumerate()
            .all(|(i, &b)| b == (i & 0xFF) as u8)
    );
}

#[test]
fn test_protected_partition_fencing_and_batched_l1_efficiency() {
    use crate::device::{ProtectedRegion, ProtectionReason, guard_write};

    struct PartitionedFlash {
        data: [u8; 16 * 4096],
        page_programs: usize,
    }
    impl PartitionedFlash {
        fn new() -> Self {
            let mut data = [0xFF; 16 * 4096];
            // Seed a protected calibration/raw partition at blocks 6..8 with a sentinel pattern.
            for i in 0..(2 * 4096) {
                data[6 * 4096 + i] = ((i * 13) ^ 0x5A) as u8;
            }
            Self {
                data,
                page_programs: 0,
            }
        }
    }
    impl BlockDevice for PartitionedFlash {
        const TOTAL_BLOCKS: usize = 16;
        type BlockTable = [u8; 16];
        const PROTECTED: &'static [ProtectedRegion] = &[ProtectedRegion {
            start: 6 * 4096,
            end: 8 * 4096,
            reason: ProtectionReason::FactoryCalibration,
            flags: 1,
        }];
        fn read(&mut self, offset: usize, buf: &mut [u8]) -> Result<(), FsError> {
            buf.copy_from_slice(&self.data[offset..offset + buf.len()]);
            Ok(())
        }
        fn program(&mut self, offset: usize, data: &[u8]) -> Result<(), FsError> {
            guard_write(Self::PROTECTED, offset as u32, data.len() as u32)?;
            if data.len() == 256 {
                self.page_programs += 1;
            }
            for (i, &b) in data.iter().enumerate() {
                self.data[offset + i] &= b;
            }
            Ok(())
        }
        fn erase_sector(&mut self, sector_addr: usize) -> Result<(), FsError> {
            guard_write(Self::PROTECTED, sector_addr as u32, Self::BLOCK_SIZE as u32)?;
            self.data[sector_addr..sector_addr + Self::BLOCK_SIZE].fill(0xFF);
            Ok(())
        }
    }

    let mut flash = PartitionedFlash::new();
    let expected_part = flash.data[6 * 4096..8 * 4096].to_vec();
    {
        let mut fs = KernFS::new(&mut flash);
        fs.format(None).unwrap();
        let before = fs.dev.page_programs;
        // Write a 16 KiB indirect file (64 data pages). With 8-page batched L1 commits:
        // 64 data pages + ~8 L1 pages + ~8 meta pages (~80 total, vs ~190 unbatched!).
        let payload: Vec<u8> = (0..16 * 1024)
            .map(|i| ((i * 23) ^ (i >> 6)) as u8)
            .collect();
        fs.write_file("/apps/batched.pkg", &payload).unwrap();
        let written_pages = fs.dev.page_programs - before;
        assert!(
            written_pages <= 100,
            "batched L1 writes should keep write amplification low (got {written_pages} pages for 64 data pages)"
        );

        let mut out = vec![0u8; payload.len()];
        assert_eq!(
            fs.read_file("/apps/batched.pkg", &mut out).unwrap(),
            payload.len()
        );
        assert_eq!(out, payload);
    }

    // Remount and verify both the protected partition and the file are untouched.
    assert_eq!(&flash.data[6 * 4096..8 * 4096], expected_part.as_slice());
    let mut fs2 = KernFS::new(&mut flash);
    fs2.mount().unwrap();
    assert_eq!(fs2.file_size("/apps/batched.pkg").unwrap(), 16 * 1024);
    assert_eq!(&flash.data[6 * 4096..8 * 4096], expected_part.as_slice());
}

#[test]
fn stress_kernfs_oracle_gc_and_remount_torture() {
    use std::collections::BTreeMap;

    const PATHS: [&str; 10] = [
        "/user/a.bin",
        "/user/b.bin",
        "/user/c.bin",
        "/pref/d.cfg",
        "/pref/e.cfg",
        "/apps/f.pkg",
        "/apps/g.pkg",
        "/sys/h.dat",
        "/user/i.vfo",
        "/user/j.hit",
    ];
    let mut flash = SmallFlash::new(); // 64 KiB (16 x 4 KiB sectors) -> forces frequent GC!
    let mut oracle: BTreeMap<&str, Vec<u8>> = BTreeMap::new();
    let mut rng: u32 = 0xF5_7047_01;
    let mut next_u32 = || -> u32 {
        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        rng
    };

    {
        let mut fs = KernFS::new(&mut flash);
        fs.format(None).unwrap();
    }

    for cycle in 0..8usize {
        let mut fs = KernFS::new(&mut flash);
        fs.mount().unwrap();

        // Verify every committed file survived remount byte-for-byte
        for (&path, expected) in &oracle {
            assert_eq!(
                fs.file_size(path).unwrap(),
                expected.len(),
                "remount cycle {cycle}: size mismatch for {path}"
            );
            let mut got = vec![0u8; expected.len()];
            assert_eq!(fs.read_file(path, &mut got).unwrap(), expected.len());
            assert_eq!(
                &got, expected,
                "remount cycle {cycle}: data mismatch for {path}"
            );
        }

        for op in 0..45usize {
            let r = next_u32();
            let path = PATHS[(r as usize) % PATHS.len()];
            match (r >> 8) % 5 {
                0..=2 => {
                    // Mix inline (0..=24 B), direct (25..=2048 B), and indirect (2049..=5000 B) files
                    let len = match (r >> 12) % 3 {
                        0 => ((r >> 16) % 25) as usize,
                        1 => 25 + ((r >> 16) % 1000) as usize,
                        _ => 1024 + ((r >> 16) % 3500) as usize,
                    };
                    let seed = (r >> 24) as u8;
                    let data: Vec<u8> = (0..len)
                        .map(|i| seed.wrapping_add((i.wrapping_mul(31) ^ (i >> 4)) as u8))
                        .collect();
                    if fs.write_file(path, &data).is_ok() {
                        oracle.insert(path, data);
                    }
                }
                3 => {
                    // Random offset read via `read_ino_at`
                    if let Some(expected) = oracle.get(path) {
                        let ino = fs.lookup_ino(path).unwrap();
                        if !expected.is_empty() {
                            let off = ((r >> 16) as usize) % expected.len();
                            let chunk = (((r >> 24) as usize) % 64 + 1).min(expected.len() - off);
                            let mut buf = vec![0u8; chunk];
                            assert_eq!(
                                fs.read_ino_at(ino, off, &mut buf).unwrap(),
                                chunk,
                                "cycle {cycle} op {op}: read_ino_at short read on {path}"
                            );
                            assert_eq!(buf.as_slice(), &expected[off..off + chunk]);
                        }
                    }
                }
                _ => {
                    if oracle.remove(path).is_some() {
                        fs.remove(path).unwrap();
                        assert!(fs.file_size(path).is_err());
                    }
                }
            }
        }
    }
    assert!(!oracle.is_empty());
}

#[test]
fn test_inline_identical_write_elision_and_4mb_declarative_flash() {
    use crate::format::{make_phys_page, page_flash_offset, split_phys_page};

    // 1. Verify 4 MB (block 1023) and 16 MB (block 4095) physical page addressing never truncates.
    assert_eq!(split_phys_page(make_phys_page(1023, 15)), (1023, 15));
    assert_eq!(
        page_flash_offset(make_phys_page(1023, 15)),
        1023 * 4096 + 15 * 256
    );
    assert_eq!(split_phys_page(make_phys_page(4095, 1)), (4095, 1));

    // 2. Declarative 4 MB BlockDevice (1,024 * 4 KB) mounts, formats, and writes with zero feature flags!
    struct Flash4Mb(Vec<u8>);
    impl BlockDevice for Flash4Mb {
        const TOTAL_BLOCKS: usize = 1024;
        type BlockTable = [u8; 1024];
        fn read(&mut self, offset: usize, buf: &mut [u8]) -> Result<(), FsError> {
            buf.copy_from_slice(&self.0[offset..offset + buf.len()]);
            Ok(())
        }
        fn program(&mut self, offset: usize, data: &[u8]) -> Result<(), FsError> {
            for (d, &s) in self.0[offset..offset + data.len()].iter_mut().zip(data) {
                *d &= s;
            }
            Ok(())
        }
        fn erase_sector(&mut self, sector_addr: usize) -> Result<(), FsError> {
            self.0[sector_addr..sector_addr + Self::BLOCK_SIZE].fill(0xFF);
            Ok(())
        }
    }
    let mut dev4 = Flash4Mb(vec![0xFF; 1024 * 4096]);
    {
        let mut fs4 = KernFS::new(&mut dev4);
        fs4.format(None).unwrap();
        assert_eq!(fs4.stats().total_sectors, 1024);
        fs4.write_file("/sys/swap/a47.swp", b"4mb-inline-ok")
            .unwrap();
        let mut out = [0u8; 24];
        assert_eq!(fs4.read_file("/sys/swap/a47.swp", &mut out).unwrap(), 13);
        assert_eq!(&out[..13], b"4mb-inline-ok");
    }

    // 3. Zero-wear identical inline rewrite elision (<= 24 B): 50 rewrites = 0 program ops!
    let mut dev = SmallFlash::new();
    let mut fs = KernFS::new(&mut dev);
    fs.format(None).unwrap();
    let payload = [
        0x47u8, 0x01, 0x20, 0x00, 0xDE, 0xAD, 0xBE, 0xEF, 0x00, 0x10, 0xAA, 0x55,
    ];
    fs.write_file("/sys/swap/a47.swp", &payload).unwrap();
    let ops_after_first = fs.dev.program_ops;
    let wear_after_first = fs.stats().wear_cycles;
    for _ in 0..50 {
        fs.write_file("/sys/swap/a47.swp", &payload).unwrap();
    }
    assert_eq!(fs.dev.program_ops, ops_after_first);
    assert_eq!(fs.stats().wear_cycles, wear_after_first);

    let mut out = [0u8; 24];
    assert_eq!(
        fs.read_file("/sys/swap/a47.swp", &mut out).unwrap(),
        payload.len()
    );
    assert_eq!(&out[..payload.len()], &payload);
}

#[test]
fn test_streaming_512b_upload_under_fragmented_gc_no_corruption_or_spiral() {
    // Reproduces real RigWire 512 B-staged uploads on a heavily fragmented 512-block (2 MiB)
    // flash where `erased_block_count() <= RESERVE_BLOCKS` and hundreds of blocks hold mixed
    // live DATA + obsolete L1/META pages. Previously this triggered BOTH:
    //   1. A 3x-per-page GC relocation death spiral (241 page programs / 1.6s per 512 B write)
    //   2. Silent data corruption when `commit_cur_inode` triggered GC while `new_l1` was uncommitted.
    struct Flash2Mb {
        buf: Vec<u8>,
        erases: usize,
        page_programs: usize,
    }
    impl BlockDevice for Flash2Mb {
        const TOTAL_BLOCKS: usize = 512;
        type BlockTable = [u8; 512];
        fn read(&mut self, offset: usize, buf: &mut [u8]) -> Result<(), FsError> {
            buf.copy_from_slice(&self.buf[offset..offset + buf.len()]);
            Ok(())
        }
        fn program(&mut self, offset: usize, data: &[u8]) -> Result<(), FsError> {
            if data.len() == 256 {
                self.page_programs += 1;
            }
            for (d, &s) in self.buf[offset..offset + data.len()].iter_mut().zip(data) {
                *d &= s;
            }
            Ok(())
        }
        fn erase_sector(&mut self, sector_addr: usize) -> Result<(), FsError> {
            self.erases += 1;
            self.buf[sector_addr..sector_addr + Self::BLOCK_SIZE].fill(0xFF);
            Ok(())
        }
    }

    let mut dev = Flash2Mb {
        buf: vec![0xFF; 512 * 4096],
        erases: 0,
        page_programs: 0,
    };
    let mut fs = KernFS::new(&mut dev);
    fs.format(None).unwrap();

    // Populate ~45% of flash with streaming-written apps (512 B chunks) and overwrite a few
    // so the erased block pool drops down to RESERVE_BLOCKS with mixed live+obsolete blocks.
    let mut app_buf = vec![0u8; 24 * 1024];
    for idx in 0..24usize {
        for (j, b) in app_buf.iter_mut().enumerate() {
            *b = ((idx * 37 + j * 13) & 0xFF) as u8;
        }
        let path = std::format!("/apps/a{idx:02}.pkg");
        fs.write_file(&path, &[]).unwrap();
        for off in (0..app_buf.len()).step_by(512) {
            fs.write_at(&path, off, &app_buf[off..off + 512]).unwrap();
        }
    }
    // Overwrite 6 apps to fragment blocks further and exhaust pre-erased pool.
    for idx in 0..6usize {
        let path = std::format!("/apps/a{idx:02}.pkg");
        fs.write_file(&path, &[]).unwrap();
        for off in (0..app_buf.len()).step_by(512) {
            fs.write_at(&path, off, &app_buf[off..off + 512]).unwrap();
        }
    }

    // Now stream a 48 KiB file in 512 B chunks (exact RigWire `flush_write_stage` pattern)
    // and assert both bounded per-chunk page programs (no GC death spiral!) and exact readback.
    let upload: Vec<u8> = (0..49_152usize)
        .map(|i| ((i * 37 + 13) & 0xFF) as u8)
        .collect();
    fs.write_file("/user/bench.bin", &[]).unwrap();
    let mut max_prog_per_512b = 0usize;
    let total_prog_before = fs.dev.page_programs;
    for off in (0..upload.len()).step_by(512) {
        let p0 = fs.dev.page_programs;
        fs.write_at("/user/bench.bin", off, &upload[off..off + 512])
            .unwrap();
        let dp = fs.dev.page_programs - p0;
        if dp > max_prog_per_512b {
            max_prog_per_512b = dp;
        }
    }
    let total_prog = fs.dev.page_programs - total_prog_before;
    // Previously `max_prog_per_512b` spiked to 241+ pages; with batched GC it must stay bounded.
    assert!(
        max_prog_per_512b <= 48,
        "GC death spiral detected: max_prog_per_512b={max_prog_per_512b} (total_prog={total_prog})"
    );
    assert!(
        total_prog <= 1200,
        "excessive write amplification across 48 KiB upload: total_prog={total_prog}"
    );

    // Verify every single byte of the 48 KiB file (would fail with CorruptedData under Bug B).
    let mut readback = vec![0u8; upload.len()];
    let fd = fs.open("/user/bench.bin", false).unwrap();
    let mut off = 0usize;
    while off < upload.len() {
        let n = fs.read_fd(fd, off, &mut readback[off..off + 512]).unwrap();
        assert_eq!(n, 512);
        off += n;
    }
    assert_eq!(
        readback, upload,
        "48 KiB streaming upload corrupted under fragmented GC"
    );
}
