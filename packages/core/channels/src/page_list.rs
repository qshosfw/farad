//! P1 v2 Block 5 (`PAGE_LIST`): Calm Focus-Expand Channel List with Fast Hold-Scroll Collapse,
//! `.icn` Kit + Dynamic Icons & Smooth `slide_q4` Spring Physics (Full `y=10..52` Canvas).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB, KrxApiTable,
    krx_entry, nth_packed_slice,
};
use shared::*;

fn entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    api.clear();
    if st.view_total == 0 {
        queue_blk(st, PAGE_LIST_HUD, CMD_RENDER, 0);
        return 1;
    }

    let fast = st.hold_dir != 0;
    let max_rows: u16 = if fast { 4 } else { 3 };
    let sx = st.slide_q4 >> 4;
    let mut rec_u: core::mem::MaybeUninit<ChannelRec> = core::mem::MaybeUninit::uninit();
    let mut matched = 0u16;
    let mut phys = 0u16;
    let mut drawn = 0u16;
    let mut cur_y = 10i16;

    let mut sel_y = 0u8;
    while phys < st.ch_total && drawn < max_rows {
        let raw = unsafe { core::slice::from_raw_parts_mut(rec_u.as_mut_ptr() as *mut u8, 64) };
        if api.read_file_at(CH_PATH, 16u32 + ((phys as u32) << 6), raw) == 64 {
            let rec = unsafe { &*rec_u.as_ptr() };
            if rec_matches(api, rec, st) {
                if matched >= st.top {
                    let is_sel = matched == st.sel;
                    let exp = is_sel && !fast;
                    let fg = if is_sel { COLOR_CLEAR } else { COLOR_FILL };
                    let h: u8 = if exp { 20 } else { 11 };

                    if is_sel {
                        api.fill_rect(1 + sx, cur_y, 121, h, COLOR_FILL);
                        api.clear_corners(1 + sx, cur_y, 121, h);
                        let dst = &mut st.cur as *mut ChannelRec as *mut u32;
                        let src = rec_u.as_ptr() as *const u32;
                        let mut w = 0usize;
                        while w < 16 { unsafe { *dst.add(w) = *src.add(w); } w += 1; }
                        if exp { sel_y = cur_y as u8; }
                    }

                    draw_ch_icon(api, 4 + sx, cur_y + if exp { 6 } else { 1 }, rec, fg);

                    let nl = name_len(&rec.name);
                    let mut fb = [b' '; 7];
                    let lbl: &[u8] = if nl > 0 {
                        &rec.name[..nl.min(if exp { 11 } else { 14 })]
                    } else {
                        fmt_freq(api, rec.rx_frequency_hz, &mut fb);
                        &fb
                    };
                    api.draw_text(16 + sx, cur_y + if exp { 9 } else { 7 }, lbl, if exp { FONT_MUMATRIX } else { FONT_TOMTHUMB }, fg, ALIGN_LEFT);
                    api.draw_text(119 + sx, cur_y + 7, nth_packed_slice(MOD_NAMES, rec.modulation), FONT_TOMTHUMB, fg, ALIGN_RIGHT);

                    cur_y += (h as i16) + 1;
                    drawn += 1;
                }
                matched += 1;
            }
        }
        phys += 1;
    }

    api.draw_scrollbar(125, 10, 42, st.top, st.view_total, max_rows);
    queue_blk(st, PAGE_LIST_HUD, CMD_RENDER, if sel_y > 0 { sel_y } else { 1 });
    1
}

krx_entry!(entry);
