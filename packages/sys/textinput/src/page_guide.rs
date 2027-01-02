//! P1 v2 Block 2 (`PAGE_GUIDE`): Top Meta Strip, T9 Cycle Strip, Dictionary Pill & 3×3 T9 Guide.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry,
    nth_packed_slice,
};
use shared::*;

#[inline(never)]
fn draw_top_meta(api: &KrxApiTable, st: &TextState, sheet_y: i16) {
    let is_dlg = st.is_dialog();
    if is_dlg && st.show_grid != 0 {
        return;
    }
    let digits_only = (st.req_flags & FLAG_DIGITS_ONLY) != 0;
    let top_y = if is_dlg { sheet_y + 10 } else { 10i16 };
    let y = top_y + 5; // Exact baseline of a 7px badge at top_y

    if st.sel_anchor != 0xFF {
        let _ = draw_key_badge_box(api, if is_dlg { 3 } else { 2 }, top_y, b"SEL");
    } else if !digits_only {
        let mstr = nth_packed_slice(b"Abc\0ABC\0abc\0123\0Sym\0", st.mode.min(4));
        api.draw_text(if is_dlg { 4 } else { 3 }, y, mstr, FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    }

    if st.tap_key > 0 {
        let chars = key_chars(st.tap_key - 1, st.mode);
        let active_i = if (st.tap_idx as usize) < chars.len() { st.tap_idx as usize } else { 0 };
        let mut cx = 26i16;
        let max_cx = if is_dlg { 120i16 } else { 96i16 };
        let mut ci = 0usize;
        while ci < chars.len() && cx < max_cx {
            let active = ci == active_i;
            let mut ch = byte_at(chars, ci);
            if ch == b' ' {
                ch = b'_';
            } else if ch == b'\n' {
                ch = b'~';
            }
            if st.mode == MODE_UPPER && ch >= b'a' && ch <= b'z' {
                ch -= 32;
            }
            if active {
                api.fill_rect(cx - 1, top_y, 6, 7, COLOR_FILL);
            }
            let ca = [ch];
            api.draw_text(
                cx,
                y,
                &ca,
                FONT_TOMTHUMB,
                if active { COLOR_CLEAR } else { COLOR_FILL },
                ALIGN_LEFT,
            );
            cx += 7;
            ci += 1;
        }
    } else if st.sug_len > 0 && (st.sug_len as i16) * 4 <= 62 {
        draw_key_badge(api, 24, top_y, b"S2", subslice(&st.sug_buf, 0, st.sug_len as usize));
    }

    if !is_dlg {
        let mut cbuf = [0u8; 10];
        let mut cn = push_u8_dec(&mut cbuf, 0, st.len);
        set_byte(&mut cbuf, cn, b'/');
        cn = push_u8_dec(&mut cbuf, cn + 1, st.max_len);
        api.draw_text(126, y, subslice(&cbuf, 0, cn), FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);
    }
}

#[inline(never)]
fn draw_t9_grid(api: &KrxApiTable, st: &TextState, sheet_y: i16) {
    let is_dlg = st.is_dialog();
    let start_x = if is_dlg { 3i16 } else { 2i16 };
    let cell_w = if is_dlg { 39u8 } else { 40u8 };
    let stride = if is_dlg { 41i16 } else { 42i16 };
    let mut x = start_x;
    let mut y = if is_dlg {
        sheet_y + if st.multiline != 0 { 19 } else { 20 }
    } else {
        31i16
    };
    let mut key = 1u8;
    while key <= 9 {
        let active = st.tap_key == key + 1;
        if active {
            api.fill_rect(x, y - 1, cell_w, 8, COLOR_FILL);
        } else {
            api.fill_rect(x, y, 7, 6, COLOR_FILL);
        }
        let dch = [b'0' + key];
        api.draw_text(x + 2, y + 5, &dch, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
        let chars = key_chars(key, st.mode);
        let mut lbl = [0u8; 8];
        let mut n = 0usize;
        while n < chars.len() && n < 7 {
            let mut c = byte_at(chars, n);
            if st.mode == MODE_UPPER && c >= b'a' && c <= b'z' {
                c -= 32;
            }
            if c == b'\n' {
                c = b'~';
            }
            set_byte(&mut lbl, n, c);
            n += 1;
        }
        api.draw_text(
            x + 9,
            y + 5,
            subslice(&lbl, 0, n),
            FONT_TOMTHUMB,
            if active { COLOR_CLEAR } else { COLOR_FILL },
            ALIGN_LEFT,
        );
        if key == 3 || key == 6 {
            x = start_x;
            y += 8;
        } else {
            x += stride;
        }
        key += 1;
    }
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &*(arg as *const TextState) };
    let sheet_y = if st.is_dialog() {
        if st.dialog_open < 14 {
            return 0;
        }
        st.dialog_sheet_y()
    } else {
        0
    };
    draw_top_meta(api, st, sheet_y);
    if st.show_grid != 0 {
        draw_t9_grid(api, st, sheet_y);
    }
    0
}

krx_entry!(page_entry);
