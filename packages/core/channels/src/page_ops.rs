//! P1 v2 Block 1 (`PAGE_OPS`): Atomic `CHAN` Record Rewrite + On-Radio Batch Operations
//! (Save, Delete, Duplicate, Toggle Fav/Skip, Reorder, Set Icon, Batch-Apply to Filter/Zone).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, KrxFsReq, Op, krx_entry, nth_packed_slice, sub};
use shared::*;

const TOASTS: &[u8] =
    b"Saved\0Deleted\0Duplicated\0Starred\0Unstarred\0Skip ON\0Skip OFF\0Icon Set\0Moved\0Use ALL\0Save Fail\0Batch Applied\0";

#[inline(never)]
fn seal_rec(rec: &mut ChannelRec) {
    let raw = unsafe { core::slice::from_raw_parts_mut(rec as *mut ChannelRec as *mut u8, 64) };
    let rc = crc16_ccitt(&raw[0..62]).to_le_bytes();
    raw[62] = rc[0];
    raw[63] = rc[1];
}

#[inline(never)]
fn push_out(api: &KrxApiTable, out: &mut [u8; 128], out_n: &mut usize, rec: &mut ChannelRec) -> bool {
    seal_rec(rec);
    let raw = unsafe { core::slice::from_raw_parts(rec as *const ChannelRec as *const u8, 64) };
    let off = *out_n;
    let mut k = 0usize;
    while k < 64 { out[off + k] = raw[k]; k += 1; }
    *out_n = off + 64;
    if *out_n >= 128 {
        let ok = api.append_file(CH_TMP_PATH, out);
        *out_n = 0;
        return ok;
    }
    true
}

#[inline(never)]
fn apply_batch(rec: &mut ChannelRec, op: u8) {
    match op {
        0 => rec.power_mw = 500,          // Low
        1 => rec.power_mw = 2000,         // Mid
        2 => rec.power_mw = 5000,         // High
        3 => rec.flags |= CH_FLAG_SKIP,   // Skip ON
        4 => rec.flags &= !CH_FLAG_SKIP,  // Skip OFF
        5 => rec.flags |= CH_FLAG_WIDE,   // Wide 25k
        6 => rec.flags &= !CH_FLAG_WIDE,  // Narrow 12.5k
        7 => rec.modulation = 0,          // FM
        _ => rec.modulation = 1,          // AM
    }
}

#[inline(never)]
fn rewrite_op(api: &KrxApiTable, st: &mut ChState, mode: u8, arg16: u16) -> bool {
    // mode: 0 = save cur, 1 = delete, 2 = dup, 3 = swap(cur_phys, arg16), 4 = batch(arg16 as u8)
    let new_count = match mode {
        1 => st.ch_total.saturating_sub(1),
        2 => st.ch_total.saturating_add(1),
        _ => st.ch_total,
    };
    let nc = new_count.to_le_bytes();
    let mut hdr = [b'C', b'H', b'A', b'N', 1, 6, 0, 0, nc[0], nc[1], nc[0], nc[1], 0, 0, 0, 0];
    let c = api.crc32(&hdr[0..12]).to_le_bytes();
    hdr[12] = c[0]; hdr[13] = c[1]; hdr[14] = c[2]; hdr[15] = c[3];
    if !api.write_file(CH_TMP_PATH, &hdr) { return false; }

    let mut out_u: core::mem::MaybeUninit<[u8; 128]> = core::mem::MaybeUninit::uninit();
    let out = unsafe { &mut *out_u.as_mut_ptr() };
    let mut out_n = 0usize;
    let mut rec_u: core::mem::MaybeUninit<ChannelRec> = core::mem::MaybeUninit::uninit();
    let mut i = 0u16;
    while i < st.ch_total {
        if mode == 1 && i == st.cur_phys { i += 1; continue; }
        let use_cur = (mode == 0 && i == st.cur_phys) || (mode == 3 && i == arg16);
        if use_cur {
            if !push_out(api, out, &mut out_n, &mut st.cur) { return false; }
        } else {
            let src = if mode == 3 && i == st.cur_phys { arg16 } else { i };
            let raw = unsafe { core::slice::from_raw_parts_mut(rec_u.as_mut_ptr() as *mut u8, 64) };
            if api.read_file_at(CH_PATH, 16u32 + ((src as u32) << 6), raw) == 64 {
                let rec = unsafe { &mut *rec_u.as_mut_ptr() };
                if mode == 4 && rec_matches_filter(rec, st.filter) {
                    apply_batch(rec, arg16 as u8);
                }
                if !push_out(api, out, &mut out_n, rec) { return false; }
            }
        }
        if mode == 2 && i == st.cur_phys {
            st.cur.uid = new_count;
            if !push_out(api, out, &mut out_n, &mut st.cur) { return false; }
        }
        i += 1;
    }
    if out_n > 0 && !api.append_file(CH_TMP_PATH, &out[..out_n]) {
        return false;
    }
    let req = KrxFsReq {
        path: CH_TMP_PATH.as_ptr(),
        path_len: CH_TMP_PATH.len() as u8,
        extra: 0,
        len: CH_PATH.len() as u16,
        buf: CH_PATH.as_ptr() as *mut u8,
        offset: 0,
    };
    api.call_op(Op::FsMeta, sub::fs_meta::RENAME as usize, &req as *const KrxFsReq as usize, 0) == 0
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    let mut mode = 0u8;
    let mut arg16 = 0u16;
    let mut tidx = 0u8;
    let mut rescan = true;

    match cmd as u8 {
        CMD_OPS_SAVE_CUR => st.edit_dirty = 0,
        CMD_OPS_DELETE => { mode = 1; tidx = 1; }
        CMD_OPS_DUP => { mode = 2; tidx = 2; }
        CMD_OPS_TOGGLE_FAV => {
            rec_toggle_fav(&mut st.cur);
            tidx = if rec_is_fav(&st.cur) { 3 } else { 4 };
        }
        CMD_OPS_TOGGLE_SKIP => {
            st.cur.flags ^= CH_FLAG_SKIP;
            tidx = if (st.cur.flags & CH_FLAG_SKIP) != 0 { 5 } else { 6 };
            rescan = false;
        }
        CMD_OPS_SET_ICON => {
            rec_set_icon(&mut st.cur, st.op_arg);
            tidx = 7;
            rescan = false;
        }
        CMD_OPS_MOVE => {
            if st.filter != FILTER_ALL || st.ch_total <= 1 {
                api.show_toast(nth_packed_slice(TOASTS, 9), 700);
                return 1;
            }
            let down = st.op_arg != 0;
            if (!down && st.cur_phys == 0) || (down && st.cur_phys + 1 >= st.ch_total) { return 1; }
            arg16 = if down { st.cur_phys + 1 } else { st.cur_phys - 1 };
            mode = 3;
            tidx = 8;
            rescan = false;
        }
        CMD_OPS_BATCH => {
            if st.ch_total == 0 { return 1; }
            mode = 4;
            arg16 = st.op_arg as u16;
            tidx = 11;
            rescan = false;
        }
        _ => return 0,
    }

    if rewrite_op(api, st, mode, arg16) {
        if mode == 3 {
            st.sel = arg16;
            st.cur_phys = arg16;
            if st.sel < st.top { st.top = st.sel; }
            else if st.sel >= st.top + 3 { st.top = st.sel - 2; }
        }
        if rescan { queue_blk(st, PAGE_IO, CMD_IO_SCAN, 0); }
    } else {
        tidx = 10;
    }
    api.show_toast(nth_packed_slice(TOASTS, tidx), 700);
    1
}

krx_entry!(entry);
