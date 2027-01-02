//! P1 v2 Block 0 (`PAGE_IO`): Canonical `64 B` `CHAN` & `32 B` `ZONE` Scanner, Filter Resolver,
//! Load, Jump & VFO Tune Engine.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, KrxFsReq, Op, krx_entry, prop, sub};
use shared::*;

#[inline(never)]
fn read_rec(api: &KrxApiTable, phys: u16, dst: &mut ChannelRec) -> bool {
    let raw = unsafe { core::slice::from_raw_parts_mut(dst as *mut ChannelRec as *mut u8, 64) };
    api.read_file_at(CH_PATH, 16u32 + ((phys as u32) << 6), raw) == 64
}

#[inline(never)]
fn resolve_phys(api: &KrxApiTable, st: &ChState, target_sel: u16) -> Option<u16> {
    if st.filter == FILTER_ALL && st.search_len == 0 {
        return if target_sel < st.ch_total { Some(target_sel) } else { None };
    }
    let mut rec_u: core::mem::MaybeUninit<ChannelRec> = core::mem::MaybeUninit::uninit();
    let mut matched = 0u16;
    let mut i = 0u16;
    while i < st.ch_total {
        let rec = unsafe { &mut *rec_u.as_mut_ptr() };
        if read_rec(api, i, rec) && rec_matches(api, rec, st) {
            if matched == target_sel { return Some(i); }
            matched += 1;
        }
        i += 1;
    }
    None
}

#[inline(never)]
fn scan_tables(api: &KrxApiTable, st: &mut ChState) {
    let mut hdr = [0u8; 16];
    st.ch_total = 0;
    st.fav_count = 0;
    st.view_total = 0;
    let mut z = 0usize;
    while z < 16 { st.zone_counts[z] = 0; z += 1; }
    if api.read_file_at(CH_PATH, 0, &mut hdr) == 16 && &hdr[0..4] == b"CHAN" {
        let hcnt = hdr_count(&hdr);
        let req = KrxFsReq {
            path: CH_PATH.as_ptr(),
            buf: core::ptr::null_mut(),
            offset: 0,
            len: 0,
            path_len: CH_PATH.len() as u8,
            extra: 0,
        };
        let sz = api.call_op(Op::FsMeta, sub::fs_meta::SIZE as usize, &req as *const KrxFsReq as usize, 0);
        let fcnt = if sz >= 16 { ((sz - 16) >> 6).min(2048) as u16 } else { 0 };
        st.ch_total = if fcnt > 0 { fcnt } else { hcnt };

        let mut rec_u: core::mem::MaybeUninit<ChannelRec> = core::mem::MaybeUninit::uninit();
        let mut i = 0u16;
        while i < st.ch_total {
            let rec = unsafe { &mut *rec_u.as_mut_ptr() };
            if read_rec(api, i, rec) {
                if rec_is_fav(rec) { st.fav_count = st.fav_count.saturating_add(1); }
                let mut bit = 0usize;
                while bit < 16 {
                    if (rec.zone_mask & (1u16 << bit)) != 0 {
                        st.zone_counts[bit] = st.zone_counts[bit].saturating_add(1);
                    }
                    bit += 1;
                }
                if rec_matches(api, rec, st) {
                    st.view_total = st.view_total.saturating_add(1);
                }
            }
            i += 1;
        }
    }
    if st.sel >= st.view_total && st.view_total > 0 { st.sel = st.view_total - 1; }
    else if st.view_total == 0 { st.sel = 0; st.top = 0; }
    if st.sel < st.top { st.top = st.sel; }
    else if st.sel >= st.top + 4 && st.view_total > 0 { st.top = st.sel - 3; }

    st.zone_count = 0;
    if api.read_file_at(ZONE_PATH, 0, &mut hdr) == 16 && &hdr[0..4] == b"ZONE" {
        let zc = hdr_count(&hdr).min(16) as u8;
        let mut zi = 0u8;
        while zi < zc {
            let mut zbuf = [0u8; 32];
            if api.read_file_at(ZONE_PATH, 16u32 + ((zi as u32) << 5), &mut zbuf) == 32 {
                let mut j = 0usize;
                while j < 12 { st.zone_names[zi as usize][j] = zbuf[14 + j]; j += 1; }
                st.zone_count += 1;
            }
            zi += 1;
        }
    }
}

#[inline(never)]
fn load_cur(api: &KrxApiTable, st: &mut ChState) -> bool {
    let Some(phys) = resolve_phys(api, st, st.sel) else { return false; };
    st.cur_phys = phys;
    read_rec(api, phys, &mut st.cur)
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    match cmd as u8 {
        CMD_IO_SCAN => scan_tables(api, st),
        CMD_IO_LOAD_CUR => { let _ = load_cur(api, st); }
        CMD_IO_TUNE => {
            if load_cur(api, st) {
                let slot = (api.prop_get32(prop::RF_WATCH_MODE) as usize) & 3;
                let a1 = slot.min(2) | (((st.cur_phys as usize) + 1) << 8);
                let _ = api.call_op(Op::RfVfo, sub::rf_vfo::SET_CHANNEL as usize, a1, &st.cur as *const ChannelRec as usize);
                if st.cur.modulation != 5 || !api.launch_pkg(b"/apps/cw_suite.mod") {
                    let _ = api.launch_pkg(VFO_PKG);
                }
            }
        }
        CMD_IO_JUMP => {
            if st.view_total > 0 {
                let j = (st.modal_val as u16).clamp(1, st.view_total) - 1;
                st.sel = j;
                st.top = if j >= 2 { j - 2 } else { 0 };
            }
        }
        _ => {}
    }
    1
}

krx_entry!(entry);
