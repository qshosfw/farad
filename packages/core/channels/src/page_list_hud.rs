//! P1 v2 Block 9 (`PAGE_LIST_HUD`): Dynamic Filter/Search Status Title, Clean Empty State &
//! Live `.icn` Kit Icon Overlay for Editor/Wizard.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, icon, key, krx_entry,
    nth_packed_slice, util::{draw_key_code_badge, draw_key_code_badge_right},
};
use shared::*;

const FILTER_TITLES: &[u8] =
    b"Memories\0Favorites\0Repeaters\0Simplex\0Scan Active\0VHF Band\0UHF Band\0Airband\0";

#[inline(never)]
fn sync_title(api: &KrxApiTable, st: &ChState) {
    if st.search_len > 0 {
        let mut t = core::mem::MaybeUninit::<[u8; 14]>::uninit();
        let p = t.as_mut_ptr() as *mut u8;
        unsafe { *p = b'?'; *p.add(1) = b' '; }
        let n = (st.search_len as usize).min(12);
        let mut k = 0usize;
        while k < n { unsafe { *p.add(2 + k) = st.search_buf[k]; } k += 1; }
        api.set_status_title(unsafe { core::slice::from_raw_parts(p, 2 + n) });
    } else if st.filter >= FILTER_ZONE_BASE {
        let zi = ((st.filter - FILTER_ZONE_BASE) as usize) & 15;
        let nl = name_len(&st.zone_names[zi]);
        api.set_status_title(if nl > 0 { &st.zone_names[zi][..nl] } else { b"Zone" });
    } else {
        api.set_status_title(nth_packed_slice(FILTER_TITLES, st.filter));
    }
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &*(arg as *const ChState) };
    if cmd as u8 == CMD_KEY {
        sync_title(api, st);
        return 1;
    }
    if cmd as u8 == CMD_SUB_ACTION {
        let (x, y) = if st.op_arg == 0 {
            (2i16, 10i16)
        } else {
            (22i16 + (st.slide_q4 >> 4), 30i16)
        };
        draw_ch_icon_raw(api, x, y, &st.cur, COLOR_FILL);
        return 1;
    }
    api.fill_rect(0, 0, 128, 9, COLOR_CLEAR);
    if st.op_arg == 0 {
        api.draw_rect(10, 12, 108, 38, COLOR_FILL);
        api.clear_corners(10, 12, 108, 38);
        api.draw_icon(60, 16, icon::VFO, COLOR_FILL);
        let msg: &[u8] = if st.search_len > 0 {
            b"No Matches"
        } else if st.filter != FILTER_ALL {
            b"Filter Empty"
        } else {
            b"No Memories"
        };
        api.draw_text(64, 34, msg, FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
        let sub: &[u8] = if st.search_len > 0 || st.filter != FILTER_ALL {
            b"EXIT to Clear"
        } else {
            b"Hold M for Menu"
        };
        api.draw_text(64, 43, sub, FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
        api.fill_rect(0, 55, 128, 9, COLOR_CLEAR);
        draw_key_code_badge(api, 2, 56, key::STAR, b"Filter");
        draw_key_code_badge_right(api, 126, 56, key::MENU, b"New");
    } else {
        api.fill_rect(0, 55, 128, 9, COLOR_CLEAR);
        if st.view_total > 4 {
            let total_px = (st.view_total as u32) * 11;
            if total_px <= 65535 {
                api.draw_scrollbar(125, 10, 44, st.cur_y.max(0) as u16, total_px as u16, 44);
            } else {
                api.draw_scrollbar(125, 10, 44, st.top, st.view_total, 4);
            }
        }
        draw_key_code_badge(api, 2, 56, key::STAR, b"Filter");
        draw_key_code_badge(api, 48, 56, key::HASH, b"Menu");
        draw_key_code_badge_right(api, 126, 56, key::MENU, b"Tune");
    }
    1
}

krx_entry!(entry);
