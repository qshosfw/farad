//! P1 v2 Block 3 (`PAGE_CHROME`): `modald`-Style Dialog Frame, Header Counter & Bottom Key Badges.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry,
    nth_packed_slice,
};
use shared::*;

/// Draw `modald.dmn`-style slide-up sheet frame with 1 px clear halo, rounded border,
/// and 9 px inverted `FONT_TOMTHUMB` header (title left, `len/max` counter right).
#[inline(never)]
fn draw_dialog_chrome(api: &KrxApiTable, st: &TextState, sheet_y: i16) {
    let sheet_h = st.dialog_sheet_h() as i16;
    let vis_h = (64 - sheet_y).min(sheet_h) as u8;
    if sheet_y > 0 {
        api.fill_rect(0, sheet_y - 1, 128, 1, COLOR_CLEAR);
    }
    api.fill_rect(0, sheet_y, 128, vis_h, COLOR_FILL);
    api.clear_corners(0, sheet_y, 128, vis_h);
    if vis_h > 10 {
        api.fill_rect(1, sheet_y + 9, 126, vis_h - 10, COLOR_CLEAR);
    }
    let tlen = (st.title_len as usize).min(16);
    api.draw_text(
        3,
        sheet_y + 6,
        subslice(&st.title, 0, tlen),
        FONT_TOMTHUMB,
        COLOR_CLEAR,
        ALIGN_LEFT,
    );
    let mut cbuf = [0u8; 10];
    let mut cn = push_u8_dec(&mut cbuf, 0, st.len);
    set_byte(&mut cbuf, cn, b'/');
    cn = push_u8_dec(&mut cbuf, cn + 1, st.max_len);
    api.draw_text(
        125,
        sheet_y + 6,
        subslice(&cbuf, 0, cn),
        FONT_TOMTHUMB,
        COLOR_CLEAR,
        ALIGN_RIGHT,
    );
}

#[inline(never)]
fn draw_badges(api: &KrxApiTable, st: &TextState) {
    let is_dlg = st.is_dialog();
    if is_dlg && st.multiline == 0 && st.show_grid != 0 {
        return;
    }
    let by = if st.show_grid != 0 && !is_dlg { 56i16 } else { 55i16 };
    let lx = if is_dlg { 3i16 } else { 2i16 };
    let rx = if is_dlg { 125i16 } else { 126i16 };
    if (st.req_flags & FLAG_DIGITS_ONLY) == 0 {
        let star_hint = nth_packed_slice(b"123\0123\0123\0Sym\0Abc\0", st.mode.min(4));
        let case_hint = nth_packed_slice(b"ABC\0abc\0Abc\0Abc\0Abc\0", st.mode.min(4));
        draw_key_badge(api, lx, by, b"*", star_hint);
        draw_key_badge(api, 46, by, b"#", case_hint);
    }
    let exit_lbl = nth_packed_slice(
        b"Back\0Del\0Clr\0",
        if st.sel_anchor != 0xFF { 2 } else if st.len > 0 { 1 } else { 0 },
    );
    draw_key_badge_right(api, rx, by, b"EXIT", exit_lbl);
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &*(arg as *const TextState) };
    if st.is_dialog() {
        let sy = st.dialog_sheet_y();
        if sy >= 64 {
            return 0;
        }
        draw_dialog_chrome(api, st, sy);
        if st.dialog_open < 14 {
            return 0;
        }
    }
    draw_badges(api, st);
    1
}

krx_entry!(page_entry);
