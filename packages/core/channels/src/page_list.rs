//! P1 v2 Block 1 (`PAGE_LIST`): Native Farad $O(1)$ Flash-Streamed Channel List & Zone Picker.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, div_rem_10, div_rem_10_u16, icon, key,
    krx_entry, nth_packed_slice,
};
use shared::*;

const ROW_SELECTED: u8 = 1 << 0;

#[inline(never)]
fn d3(v: u16, out: &mut [u8], lead_zero: bool) {
    let (q, r) = div_rem_10_u16(v);
    let (a, b) = div_rem_10(q as u8);
    out[0] = if !lead_zero && a == 0 { b' ' } else { b'0' + a };
    out[1] = if !lead_zero && a == 0 && b == 0 { b' ' } else { b'0' + b };
    out[2] = b'0' + r;
}

#[inline(never)]
fn fmt_freq(api: &KrxApiTable, hz: u32, out: &mut [u8; 7]) {
    let mut rem = 0u32;
    let m = api.udivmod_rem(hz, 1_000_000, &mut rem) as u16;
    let k = api.udivmod(rem, 1_000) as u16;
    d3(m, &mut out[0..3], false);
    out[3] = b'.';
    d3(k, &mut out[4..7], true);
}

#[inline(never)]
fn render_list(api: &KrxApiTable, st: &ChState) {
    api.clear();
    if st.ch_total == 0 {
        api.draw_text(64, 28, b"No Channels Saved", FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
        api.draw_text(64, 42, b"Press [MENU] to Save VFO", FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
        api.commit();
        return;
    }
    let mut rec: ChannelRec = unsafe { core::mem::zeroed() };
    let mut row = 0u16;
    while row < 4 {
        let idx = st.top + row;
        if idx >= st.ch_total { break; }
        let raw = unsafe { core::slice::from_raw_parts_mut(&mut rec as *mut ChannelRec as *mut u8, 64) };
        let y = 10 + (row as i16) * 13;
        let flags = if idx == st.sel { ROW_SELECTED } else { 0 };
        if api.read_file_at(CH_PATH, 16u32 + ((idx as u32) << 6), raw) == 64 {
            let mut nlen = 0usize;
            while nlen < 16 && rec.name[nlen] != 0 && rec.name[nlen] != b' ' { nlen += 1; }
            let mut fbuf = [b' '; 7];
            fmt_freq(api, rec.rx_frequency_hz, &mut fbuf);
            let mut lbl = [b' '; 16];
            if nlen > 0 {
                let mut i = 0usize;
                while i < 16 && rec.name[i] != 0 { lbl[i] = rec.name[i]; i += 1; }
                let m = nth_packed_slice(MOD_NAMES, rec.modulation);
                api.draw_menu_item(y, &lbl[..i], m, icon::VFO, flags);
            } else {
                d3(idx + 1, &mut lbl[0..3], true);
                lbl[3] = b' ';
                let mut i = 0usize;
                while i < 7 { lbl[4 + i] = fbuf[i]; i += 1; }
                let m = nth_packed_slice(MOD_NAMES, rec.modulation);
                api.draw_menu_item(y, &lbl[..11], m, icon::VFO, flags);
            }
        }
        row += 1;
    }
    api.draw_scrollbar(125, 10, 52, st.top, st.ch_total, 4);
    api.commit();
}

#[inline(never)]
fn on_key(api: &KrxApiTable, st: &mut ChState, packed: u8) -> u32 {
    let k = packed & 0x3F;
    let state = (packed >> 6) as u32;
    if state == key::STATE_HELD {
        if k == key::UP || k == key::DOWN {
            st.hold_dir = if k == key::UP { -1 } else { 1 };
            st.hold_key = k;
            return 1;
        }
        if k == key::MENU && st.view == VIEW_LIST && st.ch_total > 0 {
            st.view = VIEW_EDIT;
            st.edit_sel = 0;
            st.edit_top = 0;
            queue_blk(st, PAGE_IO, CMD_IO_LOAD_CUR, 0);
            api.set_status_title(b"Edit Channel");
            return 1;
        }
        return 1;
    }
    if state != key::STATE_PRESSED { return 0; }
    match k {
        key::UP | key::KEY2 if st.ch_total > 0 => {
            st.sel = if st.sel == 0 { st.ch_total - 1 } else { st.sel - 1 };
        }
        key::DOWN | key::KEY8 if st.ch_total > 0 => {
            st.sel = if st.sel + 1 >= st.ch_total { 0 } else { st.sel + 1 };
        }
        key::MENU => {
            if st.ch_total == 0 {
                queue_blk(st, PAGE_IO, CMD_IO_ADD_VFO, 0);
            } else {
                queue_blk(st, PAGE_IO, CMD_IO_TUNE, 0);
            }
        }
        key::STAR => {
            st.view = VIEW_ZONES;
            st.zone_sel = st.active_zone;
            api.set_status_title(b"Zones");
        }
        key::HASH | key::KEY0 => {
            if st.ch_total > 0 {
                st.view = VIEW_EDIT;
                st.edit_sel = 0;
                st.edit_top = 0;
                queue_blk(st, PAGE_IO, CMD_IO_LOAD_CUR, 0);
                api.set_status_title(b"Edit Channel");
            }
        }
        key::KEY5 => queue_blk(st, PAGE_IO, CMD_IO_ADD_VFO, 0),
        key::EXIT => return 0,
        _ => {}
    }
    if st.sel < st.top { st.top = st.sel; }
    else if st.sel >= st.top + 4 { st.top = st.sel - 3; }
    1
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    match cmd as u8 {
        CMD_RENDER => { render_list(api, st); 1 }
        CMD_KEY => on_key(api, st, st.op_arg),
        _ => 0,
    }
}

krx_entry!(entry);
