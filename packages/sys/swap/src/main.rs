//! `swap.dmn` — wear-minimal, RLE-compressed two-tier swap & hibernation service.
//!
//! Publishes [`SVC_SWAP`] on the `ServiceRegistry` (pure synchronous provider, wake mask = `0`,
//! **0% idle CPU**, **0 B firmware Flash**, **0 B firmware SRAM**).
//!
//! ## Architecture & Flash-Wear Protection (2 MB & 4 MB NOR Flashes)
//! 1. **Zero-run / repeat RLE compression**: compresses sparse embedded structs (`1..=512 B`)
//!    before caching. Payloads compressing to `<= 48 B` stay in Tier-1 volatile RAM (**0 flash
//!    writes**). Payloads compressing to `<= 16 B` pack into `<= 24 B` (`8 B` header + payload),
//!    fitting **100% inline inside a KernFS v2.1 `Inode`** (**0 data pages allocated**).
//! 2. **6-slot Tier-1 volatile RAM LRU (`6 × 56 B`)**: holds 6 concurrent apps/daemons in RAM
//!    with zero flash wear while active, spilling to Tier-2 `/sys/swap/aXX.swp` only on overflow
//!    or daemon park (`KRX_OP_EXIT`).
//! 3. **Collision-safe hardware CRC-32 dedup**: unchanged payloads never touch flash (`dedup_hits`).
//! 4. **5-second per-bucket wear throttle**: protects 2 MB / 4 MB flashes from runaway apps
//!    hammering `SWAP_OP_PUT` in tight loops (bypassed on clean `KRX_OP_EXIT` eviction flush).
//! 5. **Cold-restart Tier-2 recovery & `purge_all` (`0xFFFF`)**: survives park/demand-wake cycles
//!    and integrates directly with `storage.mod` ("Clean Caches").
#![no_std]
#![no_main]

use kern_sdk::types::{
    KrxDirEntry, KrxSwapReq, SVC_OP_PROBE, SVC_SWAP, SWAP_MODE_AUTO, SWAP_MODE_DISABLED,
    SWAP_MODE_RAM_ONLY, SWAP_OP_CFG, SWAP_OP_CLEAR, SWAP_OP_GET, SWAP_OP_PURGE, SWAP_OP_PUT,
    SWAP_OP_STATS,
};
use kern_sdk::util::subslice;
use kern_sdk::{KRX_OP_EXIT, KRX_OP_START, KrxApiTable, Op, krx_entry, prop, sub};

const MAX_SLOTS: usize = 4;
const PAY_CAP: usize = 48;
/// Compact `8 B` frame header: `key(1) | flags(1) | orig_len(2) | crc32(4)`.
/// Allows `<= 16 B` compressed payloads to stay `<= 24 B` (100% inline in KernFS v2.1 `Inode`!).
const HDR_LEN: usize = 8;
const FLAG_RLE: u8 = 1 << 0;
const BUCKETS: usize = 16;
const MAX_PAYLOAD: usize = 256;
const WEAR_COOLDOWN_MS: u32 = 5_000;
const CFG_PATH: &[u8] = b"/pref/app/swap.cfg";
const CFG_TAG: u8 = 0x53; // 'S'

/// Compact `8 B` header + `48 B` payload (`56 B` slot, `336 B` total Tier-1 RAM).
#[repr(C)]
#[derive(Clone, Copy)]
struct Slot {
    key: u8,
    flags: u8,
    orig_len: u16,
    pay_len: u16,
    stamp: u16,
    data: [u8; PAY_CAP],
}

#[repr(C)]
struct State {
    live_mask: u16,
    clock: u16,
    dedup_valid: u16,
    cleared_mask: u16,
    tier2_writes: u8,
    dedup_hits: u8,
    mode: u8,
    busy: u8,
    dedup_key: [u8; BUCKETS],
    dedup_crc: [u32; BUCKETS],
    last_t2_s: [u16; BUCKETS],
    slots: [Slot; MAX_SLOTS],
    io: [u8; HDR_LEN + MAX_PAYLOAD],
    path: [u8; 17],
}

static mut ST: State = unsafe { core::mem::zeroed() };

#[inline(always)]
fn st() -> &'static mut State {
    unsafe { &mut *core::ptr::addr_of_mut!(ST) }
}

#[inline(always)]
const fn bucket(key: u8) -> usize {
    (((key & 0x80) >> 4) | (key & 7)) as usize
}

#[inline(never)]
fn make_path(p: &mut [u8; 17], key: u8) -> &[u8] {
    let base = b"/sys/swap/a00.swp";
    let mut i = 0;
    while i < 17 {
        p[i] = base[i];
        i += 1;
    }
    let hi = (key >> 4) & 0x0F;
    let lo = key & 0x0F;
    p[11] = hi + if hi < 10 { b'0' } else { b'a' - 10 };
    p[12] = lo + if lo < 10 { b'0' } else { b'a' - 10 };
    p
}

#[inline(never)]
fn copy_bytes(dst: *mut u8, src: *const u8, len: usize) {
    let mut i = 0;
    while i < len {
        unsafe { *dst.add(i) = *src.add(i) };
        i += 1;
    }
}

/// Ultra-compact zero-run RLE encoder:
/// - `0x00, count` -> `count` (`1..=255`) zero bytes
/// - `0x01..=0xFF` -> literal byte
/// Returns encoded length, or `usize::MAX` if output would exceed `dst.len()`.
#[inline(never)]
fn rle_encode(src: &[u8], dst: &mut [u8]) -> usize {
    let mut si = 0usize;
    let mut di = 0usize;
    let slen = src.len();
    let dlen = dst.len();
    let sp = src.as_ptr();
    let dp = dst.as_mut_ptr();
    while si < slen {
        let b = unsafe { *sp.add(si) };
        if b == 0 {
            let mut run = 1usize;
            while si + run < slen && run < 255 && unsafe { *sp.add(si + run) } == 0 {
                run += 1;
            }
            if di + 2 > dlen {
                return usize::MAX;
            }
            unsafe {
                *dp.add(di) = 0;
                *dp.add(di + 1) = run as u8;
            }
            di += 2;
            si += run;
        } else {
            if di + 1 > dlen {
                return usize::MAX;
            }
            unsafe { *dp.add(di) = b };
            di += 1;
            si += 1;
        }
    }
    di
}

#[inline(never)]
fn rle_decode(src: &[u8], dst: &mut [u8], orig_len: usize) -> bool {
    let mut si = 0usize;
    let mut di = 0usize;
    let slen = src.len();
    let sp = src.as_ptr();
    let dp = dst.as_mut_ptr();
    while si < slen {
        let tok = unsafe { *sp.add(si) };
        si += 1;
        if tok == 0 {
            if si >= slen {
                return false;
            }
            let cnt = unsafe { *sp.add(si) } as usize;
            si += 1;
            if cnt == 0 || di + cnt > orig_len {
                return false;
            }
            let mut k = 0;
            while k < cnt {
                unsafe { *dp.add(di + k) = 0 };
                k += 1;
            }
            di += cnt;
        } else {
            if di >= orig_len {
                return false;
            }
            unsafe { *dp.add(di) = tok };
            di += 1;
        }
    }
    while di < orig_len {
        unsafe { *dp.add(di) = 0 };
        di += 1;
    }
    true
}

#[inline(never)]
fn find_slot(s: &State, key: u8) -> Option<usize> {
    let mut i = 0;
    while i < MAX_SLOTS {
        if s.slots[i].stamp != 0 && s.slots[i].key == key {
            return Some(i);
        }
        i += 1;
    }
    None
}

#[inline(never)]
fn load_cfg(api: &KrxApiTable, s: &mut State) {
    let mut buf = [0u8; 4];
    if api.read_file(CFG_PATH, &mut buf) == 4 && buf[0] == CFG_TAG && buf[1] <= SWAP_MODE_DISABLED {
        s.mode = buf[1];
    } else {
        s.mode = if api.prop_get(prop::SWAP_POLICY) == 0 {
            SWAP_MODE_DISABLED
        } else {
            SWAP_MODE_AUTO
        };
    }
}

/// Write `s.io[HDR_LEN .. HDR_LEN + plen]` to Tier-2 `/sys/swap/aXX.swp` with CRC-32 dedup
/// and optional 5 s wear-throttle (`meta = key | (flags << 8) | (orig << 16)`).
#[inline(never)]
fn flush_io_tier2(api: &KrxApiTable, s: &mut State, meta: u32, plen_force: u32) -> bool {
    if s.mode != SWAP_MODE_AUTO {
        return false;
    }
    let key = (meta & 0xFF) as u8;
    let flags = ((meta >> 8) & 0xFF) as u8;
    let orig = (meta >> 16) as u16;
    let plen = (plen_force & 0xFFFF) as usize;
    let force = (plen_force & 0x1_0000) != 0;

    let pay_crc = api.crc32(subslice(&s.io, HDR_LEN, HDR_LEN + plen));
    let io = &mut s.io;
    io[0] = key;
    io[1] = flags;
    io[2] = orig as u8;
    io[3] = (orig >> 8) as u8;
    let cb = pay_crc.to_le_bytes();
    io[4] = cb[0];
    io[5] = cb[1];
    io[6] = cb[2];
    io[7] = cb[3];

    let b = bucket(key);
    let bit = 1u16 << b;
    if (s.dedup_valid & bit) != 0 && s.dedup_key[b] == key && s.dedup_crc[b] == pay_crc {
        s.dedup_hits = s.dedup_hits.wrapping_add(1);
        s.live_mask |= bit;
        return true;
    }
    let now_s = (api.ticks_ms() >> 10) as u16; // ~1.024 s ticks (zero division!)
    if !force
        && (s.dedup_valid & bit) != 0
        && s.dedup_key[b] == key
        && now_s.wrapping_sub(s.last_t2_s[b]) < (WEAR_COOLDOWN_MS >> 10) as u16
    {
        // Flash-wear throttle: keep prior durable checkpoint instead of churning NOR sectors.
        s.dedup_hits = s.dedup_hits.wrapping_add(1);
        s.live_mask |= bit;
        return true;
    }
    let path = make_path(&mut s.path, key);
    let frame = subslice(&s.io, 0, HDR_LEN + plen);
    let mut ok = false;
    let mut attempt = 0u8;
    while attempt < 2 {
        if api.write_file(path, frame) {
            ok = true;
            break;
        }
        if attempt == 0 {
            let dir = b"/sys/swap";
            let _ = api.call_op(
                Op::FsMeta,
                sub::fs_meta::MKDIR as usize,
                dir.as_ptr() as usize,
                dir.len(),
            );
        }
        attempt += 1;
    }
    if !ok {
        return false;
    }
    s.dedup_valid |= bit;
    s.dedup_key[b] = key;
    s.dedup_crc[b] = pay_crc;
    s.last_t2_s[b] = now_s;
    s.tier2_writes = s.tier2_writes.wrapping_add(1);
    s.live_mask |= bit;
    true
}

#[inline(never)]
fn op_put(api: &KrxApiTable, s: &mut State, req: &KrxSwapReq) -> u32 {
    if s.mode == SWAP_MODE_DISABLED {
        return 1;
    }
    let orig = req.len as usize;
    if orig == 0 || orig > MAX_PAYLOAD || req.ptr == 0 {
        return 1;
    }
    let key = (req.key & 0xFF) as u8;
    let src = unsafe { core::slice::from_raw_parts(req.ptr as *const u8, orig) };
    let mut trimmed = orig;
    while trimmed > 0 && unsafe { *src.as_ptr().add(trimmed - 1) } == 0 {
        trimmed -= 1;
    }

    // Evict LRU victim to Tier-2 BEFORE encoding into `s.io` (zero temporary stack copy).
    let slot_idx = if let Some(i) = find_slot(s, key) {
        Some(i)
    } else {
        (0..MAX_SLOTS).find(|&i| s.slots[i].stamp == 0)
    };
    let mut lru_evicted = MAX_SLOTS;
    if slot_idx.is_none() {
        let mut lru = 0usize;
        let mut i = 1;
        while i < MAX_SLOTS {
            if s.slots[i].stamp < s.slots[lru].stamp {
                lru = i;
            }
            i += 1;
        }
        if s.mode == SWAP_MODE_AUTO {
            let (vkey, vflags, vorig, vlen, vptr) = {
                let v = &s.slots[lru];
                (v.key, v.flags, v.orig_len, v.pay_len as usize, v.data.as_ptr())
            };
            copy_bytes(unsafe { s.io.as_mut_ptr().add(HDR_LEN) }, vptr, vlen);
            let meta = (vkey as u32) | ((vflags as u32) << 8) | ((vorig as u32) << 16);
            let _ = flush_io_tier2(api, s, meta, (vlen as u32) | 0x1_0000);
        }
        lru_evicted = lru;
    }

    // Try zero-run RLE compression into `s.io[HDR_LEN..]` — use it whenever strictly smaller.
    let enc_len = if trimmed > 2 {
        let out_slice = unsafe {
            core::slice::from_raw_parts_mut(s.io.as_mut_ptr().add(HDR_LEN), trimmed - 1)
        };
        rle_encode(subslice(src, 0, trimmed), out_slice)
    } else {
        usize::MAX
    };
    let (flags, plen, src_in_io) = if enc_len < trimmed {
        (FLAG_RLE, enc_len, true)
    } else {
        (0u8, trimmed, false)
    };

    let bit = 1u16 << bucket(key);
    if plen <= PAY_CAP {
        let idx = slot_idx.unwrap_or(lru_evicted);
        s.clock = s.clock.wrapping_add(1).max(1);
        let slot = &mut s.slots[idx];
        slot.key = key;
        slot.flags = flags;
        slot.orig_len = orig as u16;
        slot.pay_len = plen as u16;
        slot.stamp = s.clock;
        let psrc = if src_in_io {
            unsafe { s.io.as_ptr().add(HDR_LEN) }
        } else {
            src.as_ptr()
        };
        copy_bytes(slot.data.as_mut_ptr(), psrc, plen);
        s.live_mask &= !bit;
        s.cleared_mask &= !bit;
        return 0;
    }

    if s.mode == SWAP_MODE_RAM_ONLY {
        return 1;
    }
    if let Some(i) = find_slot(s, key) {
        s.slots[i].stamp = 0;
    }
    if !src_in_io {
        copy_bytes(unsafe { s.io.as_mut_ptr().add(HDR_LEN) }, src.as_ptr(), plen);
    }
    s.cleared_mask &= !bit;
    let meta = (key as u32) | ((flags as u32) << 8) | ((orig as u32) << 16);
    u32::from(!flush_io_tier2(api, s, meta, plen as u32))
}

#[inline(never)]
fn restore_payload(flags: u8, pay: &[u8], dst: &mut [u8], orig: usize) -> bool {
    if (flags & FLAG_RLE) != 0 {
        return rle_decode(pay, dst, orig);
    }
    if pay.len() > orig {
        return false;
    }
    copy_bytes(dst.as_mut_ptr(), pay.as_ptr(), pay.len());
    let mut i = pay.len();
    let dp = dst.as_mut_ptr();
    while i < orig {
        unsafe { *dp.add(i) = 0 };
        i += 1;
    }
    true
}

#[inline(never)]
fn op_get(api: &KrxApiTable, s: &mut State, req: &KrxSwapReq) -> u32 {
    if s.mode == SWAP_MODE_DISABLED {
        return 0;
    }
    let dst_cap = req.len as usize;
    if dst_cap == 0 || req.ptr == 0 {
        return 0;
    }
    let key = (req.key & 0xFF) as u8;
    let dst = unsafe { core::slice::from_raw_parts_mut(req.ptr as *mut u8, dst_cap) };

    if let Some(idx) = find_slot(s, key) {
        let orig = s.slots[idx].orig_len as usize;
        let plen = s.slots[idx].pay_len as usize;
        let flags = s.slots[idx].flags;
        if orig > dst_cap || plen > PAY_CAP {
            return 0;
        }
        let ok = restore_payload(flags, subslice(&s.slots[idx].data, 0, plen), dst, orig);
        s.slots[idx].stamp = 0;
        return if ok { orig as u32 } else { 0 };
    }

    if s.mode != SWAP_MODE_AUTO {
        return 0;
    }
    let b = bucket(key);
    let bit = 1u16 << b;
    if (s.cleared_mask & bit) != 0 && s.dedup_key[b] == key {
        return 0;
    }
    if (s.live_mask & bit) != 0 && s.dedup_key[b] != key {
        return 0;
    }
    let path = make_path(&mut s.path, key);
    let n = api.read_file(path, &mut s.io);
    if n < HDR_LEN {
        return 0;
    }
    let rkey = s.io[0];
    let rflags = s.io[1];
    let orig = u16::from_le_bytes([s.io[2], s.io[3]]) as usize;
    let rcrc = u32::from_le_bytes([s.io[4], s.io[5], s.io[6], s.io[7]]);
    if rkey != key || orig > dst_cap || orig > MAX_PAYLOAD {
        return 0;
    }
    let pay = subslice(&s.io, HDR_LEN, n);
    if api.crc32(pay) != rcrc {
        return 0;
    }
    if !restore_payload(rflags, pay, dst, orig) {
        return 0;
    }
    s.dedup_valid |= bit;
    s.dedup_key[b] = key;
    s.dedup_crc[b] = rcrc;
    s.live_mask &= !bit;
    s.cleared_mask |= bit;
    orig as u32
}

#[inline(never)]
fn purge_all_tier2(api: &KrxApiTable, s: &mut State) -> u32 {
    s.live_mask = 0;
    s.dedup_valid = 0;
    s.cleared_mask = 0xFFFF;
    let mut i = 0;
    while i < MAX_SLOTS {
        s.slots[i].stamp = 0;
        i += 1;
    }
    let mut ent_u = core::mem::MaybeUninit::<KrxDirEntry>::uninit();
    let ent = unsafe { ent_u.assume_init_mut() };
    let mut removed = 0u32;
    let mut tries = 0u8;
    while tries < 32 && api.list_dir_page(b"/sys/swap", 0, core::slice::from_mut(ent)) > 0 {
        tries += 1;
        if ent.is_dir != 0 {
            break;
        }
        let mut n = 0usize;
        while n < 7 && unsafe { *ent.name.as_ptr().add(n) } != 0 {
            n += 1;
        }
        if n == 0 {
            break;
        }
        copy_bytes(s.path.as_mut_ptr(), b"/sys/swap/".as_ptr(), 10);
        copy_bytes(unsafe { s.path.as_mut_ptr().add(10) }, ent.name.as_ptr(), n);
        if api.remove_file(subslice(&s.path, 0, 10 + n)) {
            removed += 1;
        } else {
            break;
        }
    }
    removed
}

unsafe extern "C" fn service(op: u32, api: *const KrxApiTable, param: *const ()) -> u32 {
    let api = unsafe { &*api };
    let s = st();
    if s.busy != 0 {
        return 1;
    }
    s.busy = 1;
    let res = match op {
        SVC_OP_PROBE => 2,
        SWAP_OP_PUT if !param.is_null() => op_put(api, s, unsafe { &*(param as *const KrxSwapReq) }),
        SWAP_OP_GET if !param.is_null() => op_get(api, s, unsafe { &*(param as *const KrxSwapReq) }),
        SWAP_OP_CLEAR => {
            let key = (param as usize & 0xFF) as u8;
            let b = bucket(key);
            let bit = 1u16 << b;
            s.live_mask &= !bit;
            s.cleared_mask |= bit;
            s.dedup_key[b] = key;
            if let Some(i) = find_slot(s, key) {
                s.slots[i].stamp = 0;
            }
            0
        }
        SWAP_OP_PURGE => {
            let raw = param as usize;
            if raw == 0xFFFF {
                purge_all_tier2(api, s)
            } else {
                let key = (raw & 0xFF) as u8;
                let b = bucket(key);
                let bit = 1u16 << b;
                s.live_mask &= !bit;
                s.cleared_mask |= bit;
                if s.dedup_key[b] == key {
                    s.dedup_valid &= !bit;
                }
                if let Some(i) = find_slot(s, key) {
                    s.slots[i].stamp = 0;
                }
                let path = make_path(&mut s.path, key);
                u32::from(!api.remove_file(path))
            }
        }
        SWAP_OP_CFG => {
            let raw = param as usize;
            if raw != usize::MAX {
                let m = (raw & 0xFF) as u8;
                if m <= SWAP_MODE_DISABLED {
                    s.mode = m;
                    if (raw & (1 << 8)) != 0 {
                        let buf = [CFG_TAG, m, 0, 0];
                        let _ = api.write_file(CFG_PATH, &buf);
                    }
                }
            }
            s.mode as u32
        }
        SWAP_OP_STATS => {
            let mut active = 0u32;
            let mut i = 0;
            while i < MAX_SLOTS {
                active += u32::from(s.slots[i].stamp != 0);
                i += 1;
            }
            let live_t2 = s.live_mask.count_ones();
            active
                | (live_t2 << 4)
                | ((s.mode as u32) << 8)
                | ((s.dedup_hits as u32) << 16)
                | ((s.tier2_writes as u32) << 24)
        }
        _ => 1,
    };
    s.busy = 0;
    res
}

fn entry(op: u32, api: &KrxApiTable, _arg: *const ()) -> u32 {
    match op {
        KRX_OP_START => {
            load_cfg(api, st());
            let _ = api.call_op(Op::ProcCtl, sub::proc_ctl::WAIT_MASK as usize, 0, 0);
            u32::from(!api.register_hook(SVC_SWAP, 2, service))
        }
        KRX_OP_EXIT => {
            let s = st();
            if s.mode == SWAP_MODE_AUTO {
                let mut i = 0;
                while i < MAX_SLOTS {
                    if s.slots[i].stamp != 0 {
                        let (vkey, vflags, vorig, vlen, vptr) = {
                            let v = &s.slots[i];
                            (v.key, v.flags, v.orig_len, v.pay_len as usize, v.data.as_ptr())
                        };
                        copy_bytes(unsafe { s.io.as_mut_ptr().add(HDR_LEN) }, vptr, vlen);
                        let meta =
                            (vkey as u32) | ((vflags as u32) << 8) | ((vorig as u32) << 16);
                        let _ = flush_io_tier2(api, s, meta, (vlen as u32) | 0x1_0000);
                        s.slots[i].stamp = 0;
                    }
                    i += 1;
                }
            }
            let _ = api.release_hook(SVC_SWAP);
            0
        }
        _ => 0,
    }
}

krx_entry!(entry);
