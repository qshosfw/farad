//! P1 v2 Block 2 (`PAGE_GUIDE`): Quick Presets Drawer & Toggleable 3×3 T9 Keypad Guide.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::textinput::FLAG_DIGITS_ONLY;
use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry,
    nth_packed_slice,
};
use shared::*;

#[inline(never)]
fn push_u8_dec(buf: &mut [u8], mut pos: usize, mut v: u8) -> usize {
    if v >= 100 {
        let mut d = b'0';
        while v >= 100 { v -= 100; d += 1; }
        set_byte(buf, pos, d);
        pos += 1;
        let mut t = b'0';
        while v >= 10 { v -= 10; t += 1; }
        set_byte(buf, pos, t);
        pos += 1;
    } else if v >= 10 {
        let mut t = b'0';
        while v >= 10 { v -= 10; t += 1; }
        set_byte(buf, pos, t);
        pos += 1;
    }
    set_byte(buf, pos, b'0' + v);
    pos + 1
}

#[inline(never)]
fn draw_top_meta(api: &KrxApiTable, st: &TextState) {
    let digits_only = (st.req_flags & FLAG_DIGITS_ONLY) != 0;
    let y = 15i16; // Exact baseline of a 7px badge at y = 10 (1px top + 5px glyph + 1px bottom)

    if st.sel_anchor != 0xFF {
        let _ = draw_key_badge_box(api, 2, 10, b"SEL");
    } else if !digits_only {
        let mstr = nth_packed_slice(b"Abc\0ABC\0abc\0123\0Sym\0", st.mode.min(4));
        api.draw_text(3, y, mstr, FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    }

    if st.tap_key > 0 {
        let chars = key_chars(st.tap_key - 1, st.mode);
        let active_i = if (st.tap_idx as usize) < chars.len() { st.tap_idx as usize } else { 0 };
        let mut cx = 26i16;
        let mut ci = 0usize;
        while ci < chars.len() && cx < 96 {
            let active = ci == active_i;
            let mut ch = byte_at(chars, ci);
            if ch == b' ' { ch = b'_'; } else if ch == b'\n' { ch = b'~'; }
            if st.mode == MODE_UPPER && ch >= b'a' && ch <= b'z' { ch -= 32; }
            if active {
                api.fill_rect(cx - 1, 10, 6, 7, COLOR_FILL);
            }
            let ca = [ch];
            api.draw_text(cx, y, &ca, FONT_TOMTHUMB, if active { COLOR_CLEAR } else { COLOR_FILL }, ALIGN_LEFT);
            cx += 7;
            ci += 1;
        }
    } else if st.sug_len > 0 && (st.sug_len as i16) * 4 <= 62 {
        draw_key_badge(api, 24, 10, b"S2", subslice(&st.sug_buf, 0, st.sug_len as usize));
    }

    let mut cbuf = [0u8; 10];
    let mut cn = push_u8_dec(&mut cbuf, 0, st.len);
    set_byte(&mut cbuf, cn, b'/');
    cn = push_u8_dec(&mut cbuf, cn + 1, st.max_len);
    api.draw_text(126, y, subslice(&cbuf, 0, cn), FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);
}

#[inline(never)]
fn draw_t9_grid(api: &KrxApiTable, st: &TextState) {
    let mut x = 2i16;
    let mut y = 31i16;
    let mut key = 1u8;
    while key <= 9 {
        let active = st.tap_key == key + 1;
        if active {
            api.fill_rect(x, y - 1, 40, 8, COLOR_FILL);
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
            x = 2;
            y += 8;
        } else {
            x += 42;
        }
        key += 1;
    }
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &*(arg as *const TextState) };
    draw_top_meta(api, st);
    if st.show_grid != 0 {
        draw_t9_grid(api, st);
    }
    0
}

krx_entry!(page_entry);
