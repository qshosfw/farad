//! P1 v2 Block 5 (`PAGE_CARDS`): Animated Hero Card Carousel (`LAYOUT_CARDS`) with Elevation
//! Shadows, Peeking Neighbor Cards, Icon Bob & Pagination Dots.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB, KrxApiTable,
    krx_entry, nth_packed_slice,
};
use shared::*;

#[inline(never)]
fn find_nth(api: &KrxApiTable, st: &ChState, target: u16, out: &mut ChannelRec) -> bool {
    let mut matched = 0u16;
    let mut phys = 0u16;
    while phys < st.ch_total {
        let raw = unsafe { core::slice::from_raw_parts_mut(out as *mut ChannelRec as *mut u8, 64) };
        if api.read_file_at(CH_PATH, 16u32 + ((phys as u32) << 6), raw) == 64 && rec_matches(api, out, st) {
            if matched == target { return true; }
            matched += 1;
        }
        phys += 1;
    }
    false
}

#[inline(never)]
fn draw_peek(api: &KrxApiTable, x: i16, ico: usize) {
    api.draw_rect(x, 22, 22, 24, COLOR_FILL);
    api.clear_corners(x, 22, 22, 24);
    api.draw_bitmap_color(x + 7, 30, 8, 8, &CUSTOM_ICONS[ico & 15], COLOR_FILL);
}

fn entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    api.clear();
    if st.view_total == 0 {
        queue_blk(st, PAGE_LIST_HUD, CMD_RENDER, 0);
        return 1;
    }

    let sx = st.slide_q4 >> 4;
    let bob = i16::from(((st.tick_div >> 3) & 1) == 1);
    let mut tmp_u: core::mem::MaybeUninit<ChannelRec> = core::mem::MaybeUninit::uninit();
    let tmp = unsafe { &mut *tmp_u.as_mut_ptr() };

    if st.view_total > 1 {
        let prev = if st.sel == 0 { st.view_total - 1 } else { st.sel - 1 };
        let next = if st.sel + 1 >= st.view_total { 0 } else { st.sel + 1 };
        if find_nth(api, st, prev, tmp) { draw_peek(api, -4 + sx, effective_icon(tmp) as usize); }
        if find_nth(api, st, next, tmp) { draw_peek(api, 110 + sx, effective_icon(tmp) as usize); }
    }

    let cur_ptr = &mut st.cur as *mut ChannelRec;
    if find_nth(api, st, st.sel, unsafe { &mut *cur_ptr }) {
        let cur = &st.cur;
        let hx = 24 + sx;
        let hy = 19i16;
        api.fill_rect(hx + 2, hy + 2, 80, 30, COLOR_FILL);
        api.fill_rect(hx, hy, 80, 30, COLOR_CLEAR);
        api.draw_rect(hx, hy, 80, 30, COLOR_FILL);
        api.clear_corners(hx, hy, 80, 30);

        let ico = effective_icon(cur) as usize & 15;
        api.draw_bitmap_color(hx + 5, hy + 4 - bob, 8, 8, &CUSTOM_ICONS[ico], COLOR_FILL);
        api.draw_text(hx + 75, hy + 9, nth_packed_slice(MOD_NAMES, cur.modulation), FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);

        let nl = name_len(&cur.name);
        let mut fb = [b' '; 7];
        let lbl: &[u8] = if nl > 0 { &cur.name[..nl.min(11)] } else { fmt_freq(api, cur.rx_frequency_hz, &mut fb); &fb };
        api.draw_text(hx + 40, hy + 22, lbl, FONT_MUMATRIX, COLOR_FILL, ALIGN_CENTER);
    }

    let vis = st.view_total.min(7);
    if vis > 1 {
        let first = st.sel.saturating_sub(3).min(st.view_total - vis);
        let mut dx = 64i16 - (((vis as i16 - 1) * 5 + 6) >> 1);
        let mut i = 0u16;
        while i < vis {
            let dw: u8 = if first + i == st.sel { 6 } else { 2 };
            api.fill_rect(dx, 50, dw, 2, COLOR_FILL);
            dx += (dw as i16) + 3;
            i += 1;
        }
    }
    queue_blk(st, PAGE_LIST_HUD, CMD_RENDER, 1);
    1
}

krx_entry!(entry);
