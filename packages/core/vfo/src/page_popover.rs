//! P1 v2 Block 9 (`PAGE_POPOVER`): Animated Slide-Up Farad Bottom Sheets over Live Hero VFO
//! (Flared Hanging Tabs, Dithered Squelch / Mic Gain / RF AFC Graphs, Animated Chevrons, Soft-Key Bar).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    KrxTextReq, Op, div_rem_10, krx_entry, nth_packed_slice,
};
use shared::*;

const TEXT_MEASURE: u8 = 1;
const TITLES: &[u8] = b"TONE\0SQUELCH\0TX SHIFT\0FONT\0SAVE CH\0MIC GAIN\0RF AFC\0";
const SHIFT_LBLS: &[u8] =
    b"SIMPLEX\0-600 kHz\0+600 kHz\0-5.0 MHz\0+5.0 MHz\0-7.6 MHz\0+7.6 MHz\0REVERSE\0TALKAROUND\0";
const KEY_TXT: &[u8] = b"Set\0Shift\0Font\0Slot\0";
const SQ_LBLS: &[u8] = b"0 OPEN\01 LOW\02 LOW\03 LOW\04 MID\05 MID\06 MID\07 HI\08 HI\09 MAX\0";

#[inline(never)]
fn nth(tbl: &'static [u8], i: u8) -> &'static [u8] {
    nth_packed_slice(tbl, i)
}

#[inline(never)]
fn rect(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, c: u8) {
    api.fill_rect(x, y, w, h, c);
}

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], col: u8, align: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, col, align);
}

#[inline(never)]
fn measure(api: &KrxApiTable, s: &[u8]) -> i16 {
    let req = KrxTextReq {
        text: s.as_ptr(),
        x: 0,
        y: 0,
        len: s.len() as u16,
        arg: 0,
        font: FONT_TOMTHUMB,
        color: COLOR_FILL,
        flags: TEXT_MEASURE,
        _pad: 0,
    };
    api.call_op(Op::GfxText, &raw const req as usize, 0, 0) as i16
}

#[inline(never)]
fn dots(api: &KrxApiTable, mut x: i16, end: i16, y: i16, step: i16, col: u8) {
    while x <= end {
        rect(api, x, y, 1, 1, col);
        x += step;
    }
}

/// Inverted-round ("flared") upside-down hanging tab fused organically into top divider `y0`.
#[inline(never)]
fn hang_tab(api: &KrxApiTable, y0: i16, title: &[u8]) {
    let tw = (measure(api, title) + 5) as i16;
    rect(api, 5, y0 + 1, tw as u8, 8, COLOR_FILL);
    // Concave top fillets fusing tab into y0 divider + convex rounded bottom corners.
    dots(api, 4, 5 + tw, y0 + 1, tw + 1, COLOR_FILL);
    dots(api, 5, 4 + tw, y0 + 8, tw - 1, COLOR_CLEAR);
    txt(api, 8, y0 + 6, title, COLOR_CLEAR, ALIGN_LEFT);
}

/// Crisp 2px-thick animated Farad navigation chevrons `<` / `>`.
#[inline(never)]
fn draw_chevrons(api: &KrxApiTable, y0: i16, ticks: u16) {
    let n = ((ticks >> 4) & 1) as i16;
    let mut i = 0i16;
    while i < 5 {
        let d = if i <= 2 { 2 - i } else { i - 2 };
        rect(api, 9 - n + d, y0 + 12 + i, 2, 1, COLOR_FILL);
        rect(api, 117 + n - d, y0 + 12 + i, 2, 1, COLOR_FILL);
        i += 1;
    }
}

/// Farad-native soft-key badge (exact symmetric 2px left/right border around key glyph).
/// `k == 0` draws `< >` (K1 Left/Right), `k == 1` draws `^ v` (K5 Up/Down), else ASCII glyph.
#[inline(never)]
fn soft_key(api: &KrxApiTable, x: i16, y0: i16, k: u8, lbl: &[u8]) {
    let kw = if k == b'M' { 9u8 } else { 7u8 };
    let by = y0 + 22;
    rect(api, x, by, kw, 7, COLOR_FILL);
    if k <= 1 {
        for &b in &[0x31u8, 0x22, 0x24, 0x35] {
            let a = (b >> 4) as i16;
            let c = (b & 7) as i16;
            let s = if a == 3 { 1u8 } else { 3u8 };
            let (ox, oy, w, h) = if k == 0 { (c, a, 1, s) } else { (a, c, s, 1) };
            rect(api, x + ox, by + oy, w, h, COLOR_CLEAR);
        }
    } else {
        txt(api, x + 2, by + 5, &[k], COLOR_CLEAR, ALIGN_LEFT);
    }
    txt(api, x + kw as i16 + 2, by + 5, lbl, COLOR_FILL, ALIGN_LEFT);
}

#[inline(never)]
fn render_sheet(api: &KrxApiTable, st: &VfoState) {
    let y0 = 34 + (st.menu_x_q4 >> 4);
    rect(api, 0, y0, 128, 1, COLOR_FILL);
    rect(api, 0, y0 + 1, 128, 30, COLOR_CLEAR);

    let pk = st.pop_kind.min(6);
    hang_tab(api, y0, nth(TITLES, pk));

    let is_slider = pk == POP_SLIDER || pk >= POP_MIC_GAIN;
    if is_slider {
        let v = st.pop_val as u8;
        let (d1, d0) = div_rem_10(v);
        let mb = [b'+', if d1 > 0 { b'0' + d1 } else { b' ' }, b'0' + d0, b'd', b'B'];
        let ab = [b'L', b'V', b' ', b'0' + v];
        let hdr: &[u8] = if pk == POP_SLIDER {
            nth(SQ_LBLS, v)
        } else if pk == POP_MIC_GAIN {
            &mb
        } else if v == 0 {
            b"OFF"
        } else {
            &ab
        };
        txt(api, 124, y0 + 7, hdr, COLOR_FILL, ALIGN_RIGHT);

        // Sleek rounded capsule graph: zero interior padding gap, spring fill + dithered center rail.
        api.draw_rect(4, y0 + 11, 120, 7, COLOR_FILL);
        api.clear_corners(4, y0 + 11, 120, 7);
        let fill_w = ((st.sel_y_q4 >> 4) as i16).clamp(0, 118) as u8;
        if fill_w > 0 {
            rect(api, 5, y0 + 12, fill_w, 5, COLOR_FILL);
        }
        dots(api, (6 + fill_w as i16) | 1, 121, y0 + 14, 2, COLOR_FILL);
        // Live telemetry needle inside bar (RSSI on Squelch, Mic level on Mic Gain).
        let sx_opt: i16 = if pk == POP_SLIDER && st.radio.rssi_dbm > -130 {
            5 + ((((st.radio.rssi_dbm as i32 + 127).clamp(0, 78)) * 3) >> 1) as i16
        } else if pk == POP_MIC_GAIN && st.mic_q4 > 15 {
            5 + ((st.mic_q4 >> 4) as i16).min(117)
        } else {
            -1
        };
        if sx_opt >= 5 {
            rect(api, sx_opt, y0 + 12, 1, 5, if sx_opt < 5 + fill_w as i16 { COLOR_CLEAR } else { COLOR_FILL });
        }
    } else {
        draw_chevrons(api, y0, st.tick_div);
        let (q, r) = div_rem_10((st.save_slot + 1) as u8);
        let (d2, d1) = div_rem_10(q);
        let sb = [b'C', b'H', b' ', b'0' + d2, b'0' + d1, b'0' + r];
        let fb_idx = [b'1' + st.cfg.digit_font_id.min(FONT_COUNT - 1), b'/', b'0' + FONT_COUNT];
        let vb = [b'V', b'F', b'O', b' ', b'A' + (st.active_slot & 3).min(2)];
        let (hdr, val): (&[u8], &[u8]) = if pk == POP_FONT {
            (&fb_idx, nth(FONT_NAMES, st.cfg.digit_font_id))
        } else if pk == POP_SAVE_CH {
            (&vb, &sb)
        } else {
            (b"", nth(SHIFT_LBLS, st.pop_val as u8))
        };
        if !hdr.is_empty() { txt(api, 124, y0 + 7, hdr, COLOR_FILL, ALIGN_RIGHT); }
        txt(api, 64, y0 + 17, val, COLOR_FILL, ALIGN_CENTER);
    }
    // Farad soft-key bar divider (dotted at y0 + 20) + exact hardware soft keys.
    dots(api, 0, 127, y0 + 20, 2, COLOR_FILL);
    let ki: u8 = if pk >= 2 && pk <= 4 { pk - 1 } else { 0 };
    soft_key(api, 3, y0, u8::from(st.nav_layout != 0), nth(KEY_TXT, ki));
    if is_slider {
        soft_key(api, 44, y0, b'*', b"Mode");
    } else if pk == POP_FONT {
        soft_key(api, 46, y0, b'*', b"");
        let by = y0 + 22;
        api.draw_rect(56, by, 7, 7, COLOR_FILL);
        if (st.cfg.flags & CFG_FLAG_HALO) != 0 {
            rect(api, 58, by + 2, 3, 3, COLOR_FILL);
        }
    }
    soft_key(api, 98, y0, b'M', if pk == POP_SAVE_CH { b"Save" } else { b"Done" });
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    if cmd as u8 == CMD_MENU_RENDER {
        render_sheet(api, st);
    }
    1
}

krx_entry!(entry);
