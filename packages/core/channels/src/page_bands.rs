//! P1 v2 Block 16 (`PAGE_BANDS`): Native Farad 4-Row Smart Band Presets (`/user/ranges.rng`).
//! Auto-seeds 10 curated factory presets, recalls directly to VFO (`MENU`), or saves VFO (`5`/`#`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, Op, icon, key, krx_entry, sub,
};
use shared::*;

const ROW_SELECTED: u8 = 1 << 0;

#[inline(never)]
fn read_rng(api: &KrxApiTable, idx: u8, dst: &mut RangeRec) -> bool {
    let raw = unsafe { core::slice::from_raw_parts_mut(dst as *mut RangeRec as *mut u8, 32) };
    api.read_file_at(RNG_PATH, 16u32 + ((idx as u32) << 5), raw) == 32
}

#[inline(never)]
fn render_bands(api: &KrxApiTable, st: &mut ChState) {
    api.clear();
    let mut hdr = [0u8; 16];
    st.band_count = if api.read_file_at(RNG_PATH, 0, &mut hdr) == 16 && &hdr[0..4] == b"RFSC" {
        u16::from_le_bytes([hdr[6], hdr[7]]).min(24) as u8
    } else {
        0
    };
    if st.band_count == 0 {
        api.draw_text(64, 32, b"Loading...", FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
        queue_blk(st, PAGE_STORE, CMD_STO_SEED_BANDS, 0);
        api.commit();
        return;
    }
    if st.band_sel >= st.band_count { st.band_sel = st.band_count - 1; }

    let mut rec_u: core::mem::MaybeUninit<RangeRec> = core::mem::MaybeUninit::uninit();
    let mut row = 0u8;
    while row < 4 {
        let idx = st.band_top + row;
        if idx >= st.band_count { break; }
        let rec = unsafe { &mut *rec_u.as_mut_ptr() };
        if read_rng(api, idx, rec) {
            let y = 10 + (row as i16) * 13;
            let flags = if idx == st.band_sel { ROW_SELECTED } else { 0 };
            let ico = if rec.modulation == 1 { icon::SPECTRUM } else { icon::SIGNAL };
            let nl = name_len(&rec.name);
            let mut sb = [b' '; 7];
            d3(api.udivmod(rec.start_freq_hz, 1_000_000) as u16, &mut sb[0..3], false);
            sb[3] = b'-';
            d3(api.udivmod(rec.end_freq_hz, 1_000_000) as u16, &mut sb[4..7], false);
            let mut s = 0usize;
            while s < 2 && sb[s] == b' ' { s += 1; }
            api.draw_menu_item(y, &rec.name[..nl.min(12)], &sb[s..7], ico, flags);
        }
        row += 1;
    }

    if st.band_count > 4 {
        api.draw_scrollbar(126, 9, 53, st.band_top as u16, st.band_count as u16, 4);
    }
    api.commit();
}

#[inline(never)]
fn recall_selected(api: &KrxApiTable, st: &mut ChState) {
    let mut rec_u: core::mem::MaybeUninit<RangeRec> = core::mem::MaybeUninit::uninit();
    let rec = unsafe { &mut *rec_u.as_mut_ptr() };
    if !read_rng(api, st.band_sel, rec) { return; }
    let mut ch_u: core::mem::MaybeUninit<ChannelRec> = core::mem::MaybeUninit::uninit();
    let ch = unsafe { &mut *ch_u.as_mut_ptr() };
    let _ = api.call_op(Op::RfVfo, sub::rf_vfo::GET_CHANNEL as usize, 0, ch as *mut ChannelRec as usize);
    ch.rx_frequency_hz = rec.start_freq_hz;
    ch.tx_frequency_hz = rec.start_freq_hz;
    ch.modulation = rec.modulation;
    if rec.step_x10 > 0 { ch.step_hz_x10 = rec.step_x10; }
    let mut i = 0usize;
    while i < 16 { ch.name[i] = if i < 14 { rec.name[i] } else { 0 }; i += 1; }
    let _ = api.call_op(Op::RfVfo, sub::rf_vfo::SET_CHANNEL as usize, 0, ch as *const ChannelRec as usize);
    let _ = api.launch_pkg(VFO_PKG);
}

fn on_key(api: &KrxApiTable, st: &mut ChState, packed: u8) -> u32 {
    let k = packed & 0x3F;
    let state = (packed >> 6) as u32;
    if state != key::STATE_PRESSED { return u32::from(k != key::EXIT); }
    let cnt = st.band_count;
    match k {
        key::UP | key::KEY2 if cnt > 0 => {
            st.band_sel = if st.band_sel == 0 { cnt - 1 } else { st.band_sel - 1 };
        }
        key::DOWN | key::KEY8 if cnt > 0 => {
            st.band_sel = if st.band_sel + 1 >= cnt { 0 } else { st.band_sel + 1 };
        }
        key::MENU if cnt > 0 => recall_selected(api, st),
        key::KEY5 | key::HASH => queue_blk(st, PAGE_STORE, CMD_STO_ADD_BAND_VFO, 0),
        key::EXIT => {
            st.view = VIEW_LIST;
            st.exit_swallow = 1;
            queue_blk(st, PAGE_IO, CMD_IO_SCAN, 0);
        }
        _ => {}
    }
    if st.band_sel < st.band_top { st.band_top = st.band_sel; }
    else if st.band_sel >= st.band_top + 4 { st.band_top = st.band_sel - 3; }
    1
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    match cmd as u8 {
        CMD_RENDER => { render_bands(api, st); 1 }
        CMD_KEY => on_key(api, st, st.op_arg),
        _ => 0,
    }
}

krx_entry!(entry);
