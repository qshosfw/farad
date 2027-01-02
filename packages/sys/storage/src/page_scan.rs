//! P1 v2 Block 0 (`PAGE_SCAN`): Reads KernFS Stats & Recursive Partition Usage.
#![no_std]
#![no_main]

mod shared;

use core::mem::MaybeUninit;
use kern_sdk::{KrxApiTable, KrxDirEntry, KrxFsReq, Op, krx_entry, nth_packed_slice, prop};
use shared::*;

fn record_top(st: &mut StorageState, name: &[u8; 24], sz: u32) {
    // Strip leading directory prefix so filename fits cleanly in 15 chars
    let mut len = 0usize;
    let mut start = 0usize;
    while len < 24 && byte_at(name, len) != 0 {
        if byte_at(name, len) == b'/' {
            start = len + 1;
        }
        len += 1;
    }
    let short = subslice(name, start, len);
    let mut pos = 3usize;
    let mut i = 0usize;
    while i < 3 {
        if sz > unsafe { *st.top_sizes.get_unchecked(i) } {
            pos = i;
            break;
        }
        i += 1;
    }
    if pos < 3 {
        let mut j = 2usize;
        while j > pos {
            unsafe {
                *st.top_sizes.get_unchecked_mut(j) = *st.top_sizes.get_unchecked(j - 1);
                let prev = *st.top_names.get_unchecked(j - 1);
                *st.top_names.get_unchecked_mut(j) = prev;
            }
            j -= 1;
        }
        unsafe { *st.top_sizes.get_unchecked_mut(pos) = sz };
        let dst = unsafe { st.top_names.get_unchecked_mut(pos) };
        fill_bytes(dst, 0);
        let _ = copy_bytes(dst, 0, subslice(short, 0, short.len().min(15)));
    }
}

fn scan_dir_into(
    api: &KrxApiTable,
    st: &mut StorageState,
    dir: &[u8],
    ent: &mut KrxDirEntry,
    out_bytes: &mut u32,
    out_files: &mut u16,
) {
    let mut off = 0u32;
    while api.list_dir_page(dir, off, core::slice::from_mut(ent)) > 0 {
        off += 1;
        if ent.is_dir == 0 {
            *out_bytes = out_bytes.saturating_add(ent.size);
            *out_files = out_files.saturating_add(1);
            record_top(st, &ent.name, ent.size);
        }
    }
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut StorageState) };

    if cmd == 0 {
        st.jedec = api.prop_get32(prop::FLASH_JEDEC);

        // 1. Query KernFS global stats (16 B) — instantaneous
        let mut raw_u = MaybeUninit::<[u8; 16]>::uninit();
        let raw = unsafe { &mut *raw_u.assume_init_mut() };
        let req = KrxFsReq {
            path: core::ptr::null(),
            buf: raw.as_mut_ptr(),
            offset: 0,
            len: 16,
            path_len: 0,
            extra: 0,
        };
        if api.call_op(Op::FsRead, 5, &raw const req as usize, 0) >= 16 {
            let u16_at = |o: usize| (byte_at(raw, o) as u16) | ((byte_at(raw, o + 1) as u16) << 8);
            st.ok = 1;
            st.total_sec = u16_at(0);
            st.used_sec = u16_at(2);
            st.free_sec = u16_at(4);
            st.recl_sec = u16_at(6);
            st.active_files = u16_at(8);
            st.wear = (byte_at(raw, 12) as u32)
                | ((byte_at(raw, 13) as u32) << 8)
                | ((byte_at(raw, 14) as u32) << 16)
                | ((byte_at(raw, 15) as u32) << 24);
        } else {
            st.ok = 0;
            return 0;
        }

        // Reset buckets & top-file leaderboard before incremental directory ticks
        let mut i = 0usize;
        while i < BUCKET_COUNT {
            unsafe {
                *st.dir_bytes.get_unchecked_mut(i) = 0;
                *st.dir_files.get_unchecked_mut(i) = 0;
            }
            i += 1;
        }
        st.total_file_bytes = 0;
        st.scanned_files = 0;
        st.top_sizes = [0; 3];
        fill_bytes(
            unsafe { core::slice::from_raw_parts_mut(st.top_names.as_mut_ptr() as *mut u8, 48) },
            0,
        );
        return 1;
    }

    // Incremental scan: cmd = 1..=17 scans ONE canonical directory per tick so ToneSequencer never stalls
    if st.ok == 0 || cmd > 17 {
        return 0;
    }
    const PATHS: &[u8] = b"/apps\0/user\0/user/media\0/user/splash\0/user/rogers\0/user/jingles\0/user/fonts\0/user/lang\0/user/scripts\0/user/dict\0/pref\0/pref/app\0/sys\0/sys/icons\0/sys/swap\0/log\0/ext\0";
    const BUCKETS: [u8; 17] = [0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 2, 2, 3, 3, 3, 4, 4];

    let p = (cmd - 1) as u8;
    let dir = nth_packed_slice(PATHS, p);
    let b = unsafe { *BUCKETS.get_unchecked(p as usize) } as usize;
    let mut ent_u = MaybeUninit::<KrxDirEntry>::uninit();
    let ent = unsafe { ent_u.assume_init_mut() };
    let mut bytes = 0u32;
    let mut files = 0u16;
    scan_dir_into(api, st, dir, ent, &mut bytes, &mut files);
    unsafe {
        *st.dir_bytes.get_unchecked_mut(b) = (*st.dir_bytes.get_unchecked(b)).saturating_add(bytes);
        *st.dir_files.get_unchecked_mut(b) = (*st.dir_files.get_unchecked(b)).saturating_add(files);
    }
    st.total_file_bytes = st.total_file_bytes.saturating_add(bytes);
    st.scanned_files = st.scanned_files.saturating_add(files);
    1
}

krx_entry!(page_entry);
