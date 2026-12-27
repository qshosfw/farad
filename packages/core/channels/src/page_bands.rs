//! P1 v2 Block 10 (`PAGE_BANDS`): Smart Band Presets (`/user/ranges.rng`, 32 B `RFSC` records).
//! Auto-seeds 10 curated factory presets, shows dynamic 8x8 icons + span HUD, recalls directly
//! to VFO (`[MENU]`), or saves current VFO as a new preset (`[5]`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    Op, key, krx_entry, sub,
};
use shared::*;

#[inline(never)]
fn read_rng(api: &KrxApiTable, idx: u8, dst: &mut RangeRec) -> bool {
    let raw = unsafe { core::slice::from_raw_parts_mut(dst as *mut RangeRec as *mut u8, 32) };
    api.read_file_at(RNG_PATH, 16u32 + ((idx as u32) << 5), raw) == 32
}

const B_ICONS: [[u8; 8]; 3] = [
    [0x10, 0x10, 0x38, 0x7C, 0xFE, 0x10, 0x38, 0x00], // Airband
    [0x04, 0x04, 0x3C, 0x24, 0x3C, 0x3C, 0x24, 0x3C], // Handheld
    [0x08, 0x14, 0x22, 0x2A, 0x49, 0x55, 0x80, 0xFF], // Band
];

#[inline(always)]
fn band_icon(r: &RangeRec) -> usize {
    if r.modulation == 1 { 0 }
    else if r.start_freq_hz >= 446_000_000 { 1 }
    else { 2 }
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
        api.draw_text(64, 30, b"Loading...", FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
        queue_blk(st, PAGE_STORE, CMD_STO_SEED_BANDS, 0);
        queue_blk(st, PAGE_LIST_HUD, CMD_SUB_ACTION, 2);
        return;
    }
    if st.band_sel >= st.band_count { st.band_sel = st.band_count - 1; }

    let mut rec_u: core::mem::MaybeUninit<RangeRec> = core::mem::MaybeUninit::uninit();
    let mut sel_start = 0u32;
    let mut sel_end = 0u32;
    let mut row = 0u8;
    while row < 3 {
        let idx = st.band_top + row;
        if idx >= st.band_count { break; }
        let rec = unsafe { &mut *rec_u.as_mut_ptr() };
        if read_rng(api, idx, rec) {
            let y = 19 + (row as i16) * 11;
            let is_sel = idx == st.band_sel;
            let fg = if is_sel { COLOR_CLEAR } else { COLOR_FILL };
            if is_sel {
                api.fill_rect(1, y, 121, 10, COLOR_FILL);
                api.clear_corners(1, y, 121, 10);
                sel_start = rec.start_freq_hz;
                sel_end = rec.end_freq_hz;
            }
            api.draw_bitmap_color(4, y + 1, 8, 8, &B_ICONS[band_icon(rec)], fg);
            let nl = name_len(&rec.name);
            api.draw_text(15, y + 7, &rec.name[..nl.min(14)], FONT_TOMTHUMB, fg, ALIGN_LEFT);
            api.draw_text(119, y + 7, if rec.modulation == 1 { b"AM" } else { b"FM" }, FONT_TOMTHUMB, fg, ALIGN_RIGHT);
        }
        row += 1;
    }

    api.draw_dotted_h(0, 127, 53, 2, COLOR_FILL);
    let mut sb = [b' '; 7];
    d3(api.udivmod(sel_start, 1_000_000) as u16, &mut sb[0..3], false);
    sb[3] = b'-';
    d3(api.udivmod(sel_end, 1_000_000) as u16, &mut sb[4..7], false);
    api.draw_text(2, 61, &sb, FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    kb(api, 48, key::KEY5, b"+VFO");
    kb(api, 94, key::STAR, b"Hits");
    api.draw_scrollbar(125, 19, 32, st.band_top as u16, st.band_count as u16, 3);
    queue_blk(st, PAGE_LIST_HUD, CMD_SUB_ACTION, 2);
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
        key::KEY5 => queue_blk(st, PAGE_STORE, CMD_STO_ADD_BAND_VFO, 0),
        key::STAR => {
            st.view = VIEW_HITS;
            api.set_status_title(b"Scan Hits");
        }
        key::EXIT => {
            st.view = VIEW_LIST;
            st.exit_swallow = 1;
            api.set_status_title(b"Channels");
        }
        _ => {}
    }
    if st.band_sel < st.band_top { st.band_top = st.band_sel; }
    else if st.band_sel >= st.band_top + 3 { st.band_top = st.band_sel - 2; }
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
