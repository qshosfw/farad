//! P1 v2 Block 4 (`PAGE_LIST`): High-Density 3-Row Channel Browser with Dynamic Custom Icons
//! & Real Zone/Favorites Filtering. Chains `PAGE_LIST_HUD` for bottom strip + empty state + commit.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry,
    nth_packed_slice,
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

    let sx = st.slide_q4 >> 4;
    let mut rec_u: core::mem::MaybeUninit<ChannelRec> = core::mem::MaybeUninit::uninit();
    let mut matched = 0u16;
    let mut phys = 0u16;
    let mut drawn = 0u16;

    while phys < st.ch_total && drawn < 3 {
        let raw = unsafe { core::slice::from_raw_parts_mut(rec_u.as_mut_ptr() as *mut u8, 64) };
        if api.read_file_at(CH_PATH, 16u32 + ((phys as u32) << 6), raw) == 64 {
            let rec = unsafe { &*rec_u.as_ptr() };
            if rec_matches(api, rec, st) {
            if matched >= st.top {
                let y = 19 + ((matched - st.top) as i16) * 11;
                let is_sel = matched == st.sel;
                let fg = if is_sel { COLOR_CLEAR } else { COLOR_FILL };
                if is_sel {
                    api.fill_rect(1 + sx, y, 121, 10, COLOR_FILL);
                    api.clear_corners(1 + sx, y, 121, 10);
                    let dst = &mut st.cur as *mut ChannelRec as *mut u32;
                    let src = rec_u.as_ptr() as *const u32;
                    let mut w = 0usize;
                    while w < 16 { unsafe { *dst.add(w) = *src.add(w); } w += 1; }
                }
                let ico = effective_icon(rec) as usize;
                api.draw_bitmap_color(4 + sx, y + 1, 8, 8, &CUSTOM_ICONS[ico & 15], fg);

                let mut lbl = [b' '; 16];
                let mut lp = if rec_is_fav(rec) { lbl[0] = b'*'; 2 } else { d3(matched + 1, &mut lbl[0..3], true); 4 };
                let nl = name_len(&rec.name);
                if st.disp_mode != 1 && nl > 0 {
                    let max_n = if st.disp_mode == 2 { 6usize.min(16 - lp) } else { 16 - lp };
                    let take = if nl > max_n { max_n } else { nl };
                    let mut i = 0usize;
                    while i < take { unsafe { *lbl.get_unchecked_mut(lp + i) = *rec.name.get_unchecked(i); } i += 1; }
                    lp += take;
                    if st.disp_mode == 2 && lp + 8 <= 16 {
                        lp += 1;
                        let mut fb = [b' '; 7];
                        fmt_freq(api, rec.rx_frequency_hz, &mut fb);
                        let mut j = 0usize;
                        while j < 7 { unsafe { *lbl.get_unchecked_mut(lp + j) = *fb.get_unchecked(j); } j += 1; }
                        lp += 7;
                    }
                } else {
                    let mut fb = [b' '; 7];
                    fmt_freq(api, rec.rx_frequency_hz, &mut fb);
                    let mut i = 0usize;
                    while i < 7 { unsafe { *lbl.get_unchecked_mut(lp + i) = *fb.get_unchecked(i); } i += 1; }
                    lp += 7;
                }
                api.draw_text(15 + sx, y + 7, &lbl[..lp], FONT_TOMTHUMB, fg, ALIGN_LEFT);
                api.draw_text(119 + sx, y + 7, nth_packed_slice(MOD_NAMES, rec.modulation), FONT_TOMTHUMB, fg, ALIGN_RIGHT);
                drawn += 1;
            }
            matched += 1;
            }
        }
        phys += 1;
    }
    api.draw_scrollbar(125, 19, 32, st.top, st.view_total, 3);
    queue_blk(st, PAGE_LIST_HUD, CMD_RENDER, 1);
    1
}

krx_entry!(entry);
