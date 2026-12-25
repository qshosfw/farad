//! P1 v2 Block 0 (`PAGE_IO`): Canonical `64 B` `CHAN` & `32 B` `ZONE` Flash I/O Engine
//! ($O(1)$ bit-shift seeking `16 + (idx << 6)`, CRC-16/CCITT-FALSE validation & direct VFO tune).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, KrxFsReq, Op, krx_entry, sub};
use shared::*;

#[inline(never)]
fn scan_tables(api: &KrxApiTable, st: &mut ChState) {
    let mut hdr = [0u8; 16];
    st.ch_total = 0;
    if api.read_file_at(CH_PATH, 0, &mut hdr) == 16
        && hdr[0] == b'C' && hdr[1] == b'H' && hdr[2] == b'A' && hdr[3] == b'N'
    {
        st.ch_total = u16::from_le_bytes([hdr[6], hdr[7]]);
        // Also probe beyond header record_count in case channels were appended in-place
        let mut probe = [0u8; 4];
        while st.ch_total < 2048
            && api.read_file_at(CH_PATH, 16u32 + ((st.ch_total as u32) << 6), &mut probe) == 4
        {
            st.ch_total += 1;
        }
    }
    if st.sel >= st.ch_total && st.ch_total > 0 {
        st.sel = st.ch_total - 1;
    }

    st.zone_count = 0;
    if api.read_file_at(ZONE_PATH, 0, &mut hdr) == 16
        && hdr[0] == b'Z' && hdr[1] == b'O' && hdr[2] == b'N' && hdr[3] == b'E'
    {
        let zc = u16::from_le_bytes([hdr[6], hdr[7]]).min(16) as u8;
        let mut z = 0u8;
        while z < zc {
            let mut zbuf = [0u8; 32];
            if api.read_file_at(ZONE_PATH, 16u32 + ((z as u32) << 5), &mut zbuf) == 32 {
                let mut i = 0usize;
                while i < 12 {
                    st.zone_names[z as usize][i] = zbuf[14 + i];
                    i += 1;
                }
                st.zone_count += 1;
            }
            z += 1;
        }
    }
    api.set_status_title(b"Channels");
}

#[inline(never)]
fn load_cur(api: &KrxApiTable, st: &mut ChState) -> bool {
    if st.sel >= st.ch_total { return false; }
    let raw = unsafe { core::slice::from_raw_parts_mut(&mut st.cur as *mut ChannelRec as *mut u8, 64) };
    api.read_file_at(CH_PATH, 16u32 + ((st.sel as u32) << 6), raw) == 64
}

#[inline(never)]
fn tune_selected(api: &KrxApiTable, st: &mut ChState) {
    if !load_cur(api, st) { return; }
    let a1 = ((st.sel as usize) + 1) << 8; // active slot 0, memory index = sel + 1
    let ptr = &st.cur as *const ChannelRec as usize;
    let _ = api.call_op(Op::RfVfo, sub::rf_vfo::SET_CHANNEL as usize, a1, ptr);
    let _ = api.launch_pkg(VFO_PKG);
}

#[inline(never)]
fn add_from_vfo(api: &KrxApiTable, st: &mut ChState) {
    let mut rec: ChannelRec = unsafe { core::mem::zeroed() };
    let ptr = &mut rec as *mut ChannelRec as usize;
    let _ = api.call_op(Op::RfVfo, sub::rf_vfo::GET_CHANNEL as usize, 0, ptr);
    if rec.rx_frequency_hz < 18_000_000 {
        rec.rx_frequency_hz = 145_500_000;
        rec.tx_frequency_hz = 145_500_000;
    }
    let mut hdr = [0u8; 16];
    let has_hdr = api.read_file_at(CH_PATH, 0, &mut hdr) == 16 && hdr[0] == b'C';
    if !has_hdr {
        hdr = [b'C', b'H', b'A', b'N', 0, 1, 0, 0, 0, 8, 64, 0, 0, 0, 0, 0];
        let c = crc16_ccitt(&hdr[0..14]).to_le_bytes();
        hdr[14] = c[0]; hdr[15] = c[1];
        let _ = api.write_file(CH_PATH, &hdr);
        st.ch_total = 0;
    }
    rec.uid = st.ch_total.saturating_add(1);
    if rec.zone_mask == 0 { rec.zone_mask = 1; }
    let raw = unsafe { core::slice::from_raw_parts_mut(&mut rec as *mut ChannelRec as *mut u8, 64) };
    let rc = crc16_ccitt(&raw[0..62]).to_le_bytes();
    raw[62] = rc[0]; raw[63] = rc[1];
    if api.append_file(CH_PATH, raw) {
        st.ch_total = st.ch_total.saturating_add(1);
        st.sel = st.ch_total - 1;
        api.show_toast(b"Saved to Channels", 900);
    } else {
        api.show_toast(b"Save Failed", 900);
    }
}

#[inline(never)]
fn rewrite_channels(api: &KrxApiTable, st: &mut ChState, delete: bool) -> bool {
    let new_count = if delete { st.ch_total.saturating_sub(1) } else { st.ch_total };
    let mut hdr = [b'C', b'H', b'A', b'N', 0, 1, 0, 0, 0, 8, 64, 0, 0, 0, 0, 0];
    let nc = new_count.to_le_bytes();
    hdr[6] = nc[0];
    hdr[7] = nc[1];
    let c = crc16_ccitt(&hdr[0..14]).to_le_bytes();
    hdr[14] = c[0];
    hdr[15] = c[1];
    if !api.write_file(CH_TMP_PATH, &hdr) {
        return false;
    }
    let mut buf = [0u8; 64];
    let mut idx = 0u16;
    while idx < st.ch_total {
        if delete && idx == st.sel {
            idx += 1;
            continue;
        }
        if !delete && idx == st.sel {
            let raw = unsafe {
                core::slice::from_raw_parts_mut(&mut st.cur as *mut ChannelRec as *mut u8, 64)
            };
            let rc = crc16_ccitt(&raw[0..62]).to_le_bytes();
            raw[62] = rc[0];
            raw[63] = rc[1];
            if !api.append_file(CH_TMP_PATH, raw) {
                return false;
            }
        } else if api.read_file_at(CH_PATH, 16u32 + ((idx as u32) << 6), &mut buf) == 64 {
            if !api.append_file(CH_TMP_PATH, &buf) {
                return false;
            }
        }
        idx += 1;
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

#[inline(never)]
fn save_cur(api: &KrxApiTable, st: &mut ChState) {
    let ok = rewrite_channels(api, st, false);
    let raw = unsafe { core::slice::from_raw_parts(&st.cur as *const ChannelRec as *const u8, 64) };
    let a1 = ((st.sel as usize) + 1) << 8;
    let _ = api.call_op(Op::RfVfo, sub::rf_vfo::SET_CHANNEL as usize, a1, raw.as_ptr() as usize);
    st.edit_dirty = 0;
    api.show_toast(if ok { b"Channel Saved" } else { b"Save Failed" }, 800);
}

#[inline(never)]
fn delete_cur(api: &KrxApiTable, st: &mut ChState) {
    if st.ch_total == 0 { return; }
    if rewrite_channels(api, st, true) {
        st.ch_total = st.ch_total.saturating_sub(1);
        if st.sel >= st.ch_total && st.ch_total > 0 {
            st.sel = st.ch_total - 1;
        }
        if st.sel < st.top { st.top = st.sel; }
        st.edit_dirty = 0;
        api.show_toast(b"Channel Deleted", 800);
    } else {
        api.show_toast(b"Delete Failed", 800);
    }
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    match cmd as u8 {
        CMD_IO_SCAN => scan_tables(api, st),
        CMD_IO_LOAD_CUR => { let _ = load_cur(api, st); }
        CMD_IO_TUNE => tune_selected(api, st),
        CMD_IO_ADD_VFO => add_from_vfo(api, st),
        CMD_IO_SAVE_CUR => save_cur(api, st),
        CMD_IO_DELETE => delete_cur(api, st),
        _ => {}
    }
    1
}

krx_entry!(entry);
