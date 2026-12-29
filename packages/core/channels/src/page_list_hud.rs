//! P1 v2 Block 7 (`PAGE_LIST_HUD`): Dynamic Filter/Search Status Title, Clean Frameless
//! Empty State, Full-Height Scrollbar & Live `.icn` Kit Icon Overlay.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, COLOR_INVERT, FONT_MUMATRIX,
    FONT_TOMTHUMB, KrxApiTable, icon, krx_entry, nth_packed_slice,
};
use shared::*;

const FILTER_TITLES: &[u8] =
    b"Memories\0Favorites\0Repeaters\0Simplex\0Scan Active\0VHF Band\0UHF Band\0Airband\0";

#[inline(never)]
fn fmt_query(dst: *mut u8, prefix: &[u8], st: &ChState, max_q: usize, close: u8) -> usize {
    let mut p = 0usize;
    let mut i = 0usize;
    while i < prefix.len() {
        unsafe { *dst.add(p) = *prefix.as_ptr().add(i); }
        p += 1;
        i += 1;
    }
    let n = (st.search_len as usize).min(max_q);
    i = 0;
    while i < n {
        unsafe { *dst.add(p) = *st.search_buf.as_ptr().add(i); }
        p += 1;
        i += 1;
    }
    if close != 0 {
        unsafe { *dst.add(p) = close; }
        p += 1;
    }
    p
}

#[inline(never)]
fn sync_title(api: &KrxApiTable, st: &ChState) {
    if st.search_len > 0 {
        let mut t = core::mem::MaybeUninit::<[u8; 16]>::uninit();
        let p = t.as_mut_ptr() as *mut u8;
        let len = fmt_query(p, b"Find \"", st, 9, b'"');
        api.set_status_title(unsafe { core::slice::from_raw_parts(p, len) });
    } else if st.filter >= FILTER_ZONE_BASE {
        let zi = ((st.filter - FILTER_ZONE_BASE) as usize) & 15;
        let nl = name_len(&st.zone_names[zi]);
        api.set_status_title(if nl > 0 {
            unsafe { core::slice::from_raw_parts(st.zone_names[zi].as_ptr(), nl) }
        } else {
            b"Zone"
        });
    } else {
        api.set_status_title(nth_packed_slice(FILTER_TITLES, st.filter));
    }
}

#[inline(never)]
fn draw_code_icon(api: &KrxApiTable, x: i16, y: i16, code: u8, col: u8) {
    if code == 0 {
        api.draw_icon(x, y, icon::CH, col);
        return;
    }
    let mut bits_u = core::mem::MaybeUninit::<[u8; 8]>::uninit();
    let bits = unsafe { &mut *bits_u.as_mut_ptr() };
    let bmp: Option<&[u8; 8]> = if (code & 0x80) != 0 {
        if api.read_file_at(KIT_PACK_PATH, 16u32 + (((code & 0x7F) as u32) << 3), bits) == 8 {
            Some(bits)
        } else {
            None
        }
    } else {
        Some(unsafe { CUSTOM_ICONS.get_unchecked((code as usize) & 15) })
    };
    if let Some(b) = bmp {
        api.draw_bitmap_color(x, y, 8, 8, b, col);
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
        let (x, y, col) = if st.op_arg >= 2 {
            let y = (st.op_arg & 0x7F) as i16 + 2;
            let is_sel = (st.op_arg & 0x80) != 0;
            api.fill_rect(5, y, 8, 8, if is_sel { COLOR_FILL } else { COLOR_CLEAR });
            (5i16, y, if is_sel { COLOR_INVERT } else { COLOR_FILL })
        } else {
            let (x, y) = if st.op_arg == 0 { (2i16, 10i16) } else { (22i16, 30i16) };
            (x, y, COLOR_FILL)
        };
        let c = &st.cur;
        let code: u8 = if has_kit_tag(c) {
            0x80 | (c.user_tag[4] & 0x7F)
        } else if has_user_tag(c) && rec_icon_raw(c) != 0 {
            rec_icon_raw(c) & 15
        } else if rec_is_fav(c) {
            5
        } else if c.tx_frequency_hz != 0 && c.tx_frequency_hz != c.rx_frequency_hz {
            1
        } else {
            0
        };
        draw_code_icon(api, x, y, code, col);
        return 1;
    }
    api.fill_rect(0, 0, 128, 9, COLOR_CLEAR);
    let mut qbuf_u = core::mem::MaybeUninit::<[u8; 22]>::uninit();
    let qp = qbuf_u.as_mut_ptr() as *mut u8;
    if st.op_arg == 0 {
        api.draw_icon(60, 18, icon::VFO, COLOR_FILL);
        let msg: &[u8] = if st.search_len > 0 {
            let len = fmt_query(qp, b"No match \"", st, 11, b'"');
            unsafe { core::slice::from_raw_parts(qp, len) }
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
            let (y, is_sel, code) = unsafe {
                let p = st.modal_buf.as_ptr().add(i * 3);
                (*p as i16, *p.add(1) != 0, *p.add(2))
            };
            api.fill_rect(5, y + 2, 8, 8, if is_sel { COLOR_FILL } else { COLOR_CLEAR });
            draw_code_icon(api, 5, y + 2, code, if is_sel { COLOR_INVERT } else { COLOR_FILL });
            i += 1;
        }
        if st.view_total > 4 {
            api.draw_scrollbar(126, 9, 53, st.cur_y.max(0) as u16, st.view_total.saturating_mul(13), 52);
        }
    }
    // Floating Scripts-style live keypad search pill bar at the bottom with block cursor
    if st.search_len > 0 {
        api.fill_rect(1, 51, 126, 13, COLOR_CLEAR);
        api.fill_rect(2, 52, 124, 11, COLOR_FILL);
        api.clear_corners(2, 52, 124, 11);
        let plen = fmt_query(qp, b"/ ", st, 12, 0);
        api.draw_text(
            6,
            60,
            unsafe { core::slice::from_raw_parts(qp, plen) },
            FONT_MUMATRIX,
            COLOR_CLEAR,
            ALIGN_LEFT,
        );
        let cx = 6 + (plen as i16) * 6;
        if cx < 94 {
            api.fill_rect(cx, 54, 4, 7, COLOR_CLEAR);
        }
        api.draw_text(122, 60, b"EXIT:Del", FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_RIGHT);
    }
    1
}

krx_entry!(entry);
