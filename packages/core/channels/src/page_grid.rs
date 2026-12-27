//! P1 v2 Block 6 (`PAGE_GRID`): 3x2 Visual Channel Tile Grid (`LAYOUT_GRID`) with Dynamic Icons.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry};
use shared::*;

fn entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    api.clear();
    if st.view_total == 0 {
        queue_blk(st, PAGE_LIST_HUD, CMD_RENDER, 0);
        return 1;
    }

    let page = api.udivmod(st.sel as u32, 6) as u16;
    let base = page * 6;
    let mut rec_u: core::mem::MaybeUninit<ChannelRec> = core::mem::MaybeUninit::uninit();
    let mut matched = 0u16;
    let mut phys = 0u16;
    let mut drawn = 0u16;

    while phys < st.ch_total && drawn < 6 {
        let raw = unsafe { core::slice::from_raw_parts_mut(rec_u.as_mut_ptr() as *mut u8, 64) };
        if api.read_file_at(CH_PATH, 16u32 + ((phys as u32) << 6), raw) == 64 {
            let rec = unsafe { &*rec_u.as_ptr() };
            if rec_matches(api, rec, st) {
                if matched >= base {
                    let i = matched - base;
                    let col = if i >= 3 { i - 3 } else { i } as i16;
                    let row = if i >= 3 { 1i16 } else { 0i16 };
                    let x = 3 + col * 41;
                    let y = 19 + row * 16;
                    let is_sel = matched == st.sel;
                    let fg = if is_sel {
                        api.fill_rect(x, y, 39, 15, COLOR_FILL);
                        api.clear_corners(x, y, 39, 15);
                        let dst = &mut st.cur as *mut ChannelRec as *mut u32;
                        let src = rec_u.as_ptr() as *const u32;
                        let mut w = 0usize;
                        while w < 16 { unsafe { *dst.add(w) = *src.add(w); } w += 1; }
                        COLOR_CLEAR
                    } else {
                        api.draw_rect(x, y, 39, 15, COLOR_FILL);
                        api.clear_corners(x, y, 39, 15);
                        COLOR_FILL
                    };
                    let ico = effective_icon(rec) as usize & 15;
                    api.draw_bitmap_color(x + 2, y + 3, 8, 8, &CUSTOM_ICONS[ico], fg);
                    let nl = name_len(&rec.name);
                    if nl > 0 {
                        api.draw_text(x + 12, y + 10, &rec.name[..nl.min(6)], FONT_TOMTHUMB, fg, ALIGN_LEFT);
                    } else {
                        let mut mb = [b' '; 3];
                        d3(api.udivmod(rec.rx_frequency_hz, 1_000_000) as u16, &mut mb, false);
                        api.draw_text(x + 12, y + 10, &mb, FONT_TOMTHUMB, fg, ALIGN_LEFT);
                    }
                    drawn += 1;
                }
                matched += 1;
            }
        }
        phys += 1;
    }

    queue_blk(st, PAGE_LIST_HUD, CMD_RENDER, 1);
    1
}

krx_entry!(entry);
