//! P1 v2 Block 7 (`PAGE_LIST_HUD`): Dynamic Filter/Search Status Title, Clean Frameless
//! Empty State, Full-Height Scrollbar & Live `.icn` Kit Icon Overlay.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, COLOR_CLEAR, COLOR_FILL, COLOR_INVERT, FONT_MUMATRIX, FONT_TOMTHUMB, KrxApiTable,
    icon, krx_entry, nth_packed_slice,
};
use shared::*;

const FILTER_TITLES: &[u8] =
    b"Memories\0Favorites\0Repeaters\0Simplex\0Scan Active\0VHF Band\0UHF Band\0Airband\0";

#[inline(never)]
fn sync_title(api: &KrxApiTable, st: &ChState) {
    if st.search_len > 0 {
        let mut t = core::mem::MaybeUninit::<[u8; 16]>::uninit();
        let p = t.as_mut_ptr() as *mut u8;
        unsafe { *p = b'/'; *p.add(1) = b' '; }
        let n = (st.search_len as usize).min(12);
        let mut k = 0usize;
        while k < n { unsafe { *p.add(2 + k) = st.search_buf[k]; } k += 1; }
        unsafe { *p.add(2 + n) = b'_'; }
        api.set_status_title(unsafe { core::slice::from_raw_parts(p, 3 + n) });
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
        if st.op_arg >= 2 {
            let y = (st.op_arg & 0x7F) as i16;
            let is_sel = (st.op_arg & 0x80) != 0;
            api.fill_rect(5, y + 2, 8, 8, if is_sel { COLOR_FILL } else { COLOR_CLEAR });
            draw_ch_icon_raw(api, 5, y + 2, &st.cur, if is_sel { COLOR_INVERT } else { COLOR_FILL });
        } else {
            let (x, y) = if st.op_arg == 0 { (2i16, 10i16) } else { (22i16, 30i16) };
            draw_ch_icon_raw(api, x, y, &st.cur, COLOR_FILL);
        }
        return 1;
    }
    api.fill_rect(0, 0, 128, 9, COLOR_CLEAR);
    if st.op_arg == 0 {
        api.draw_icon(60, 18, icon::VFO, COLOR_FILL);
        let msg: &[u8] = if st.search_len > 0 {
            b"No Matches"
        } else if st.filter != FILTER_ALL {
            b"No Results"
        } else {
            b"No Memories"
        };
        api.draw_text(64, 38, msg, FONT_MUMATRIX, COLOR_FILL, ALIGN_CENTER);
        let sub: &[u8] = if st.search_len > 0 || st.filter != FILTER_ALL {
            b"EXIT to clear"
        } else {
            b"Press M to add"
        };
        api.draw_text(64, 49, sub, FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
    } else {
        let n = (st.modal_len as usize).min(5);
        let mut i = 0usize;
        while i < n {
            let y = st.modal_buf[i * 3] as i16;
            let is_sel = st.modal_buf[i * 3 + 1] != 0;
            let code = st.modal_buf[i * 3 + 2];
            let mut bits_u = core::mem::MaybeUninit::<[u8; 8]>::uninit();
            let bits = unsafe { &mut *bits_u.as_mut_ptr() };
            let bmp: Option<&[u8; 8]> = if (code & 0x80) != 0 {
                if api.read_file_at(KIT_PACK_PATH, 16u32 + (((code & 0x7F) as u32) << 3), bits) == 8 {
                    Some(bits)
                } else {
                    None
                }
            } else {
                Some(&CUSTOM_ICONS[(code as usize) & 15])
            };
            if let Some(b) = bmp {
                api.fill_rect(5, y + 2, 8, 8, if is_sel { COLOR_FILL } else { COLOR_CLEAR });
                api.draw_bitmap_color(5, y + 2, 8, 8, b, if is_sel { COLOR_INVERT } else { COLOR_FILL });
            }
            i += 1;
        }
        if st.view_total > 4 {
            let total_px = (st.view_total as u32) * 13;
            if total_px <= 65535 {
                api.draw_scrollbar(126, 9, 53, st.cur_y.max(0) as u16, total_px as u16, 52);
            } else {
                api.draw_scrollbar(126, 9, 53, st.top, st.view_total, 4);
            }
        }
    }
    1
}

krx_entry!(entry);
