//! P1 v2 Block 9 (`PAGE_POPOVER`): Farad-Native Bottom Sheets over Live Hero VFO
//! (Squelch Bar, Band-Aware Repeater Shift, Live Digit Font Picker + Halo, Save Channel).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    KrxTextReq, Op, div_rem_10, icon, krx_entry, nth_packed_slice,
};
use shared::*;

const TEXT_MEASURE: u8 = 1;

const TITLES: &[u8] = b"TONE\0SQUELCH\0TX SHIFT\0FONT\0SAVE CH\0";
const SHIFT_LBLS: &[u8] =
    b"SIMPLEX\0-600 kHz\0+600 kHz\0-5.0 MHz\0+5.0 MHz\0-7.6 MHz\0+7.6 MHz\0REVERSE\0TALKAROUND\0";
const KEY_TXT: &[u8] = b"Type\0Adjust\0Shift\0Halo\0Slot\0";
const SQ_LBLS: &[u8] = b"0 OPEN\01 LOW\02 LOW\03 LOW\04 MID\05 MID\06 MID\07 HI\08 HI\09 MAX\0";
const VFO_LBLS: &[u8] = b"VFO A\0VFO B\0VFO C\0";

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

/// Dynamic upside-down rounded tab anchored directly to the top divider (`y = 34`).
#[inline(never)]
fn hang_tab(api: &KrxApiTable, title: &[u8]) {
    let tw = (measure(api, title) + 8) as u8;
    rect(api, 4, 35, tw, 8, COLOR_FILL);
    dots(api, 4, 3 + tw as i16, 42, tw as i16 - 1, COLOR_CLEAR);
    txt(api, 8, 40, title, COLOR_CLEAR, ALIGN_LEFT);
}

/// Farad-native soft-key badge (matches `gfx::elements::draw_key_badge`).
#[inline(never)]
fn soft_key(api: &KrxApiTable, x: i16, k: &[u8], lbl: &[u8]) {
    let kw = if k.is_empty() { 7u8 } else { (measure(api, k) as u8) + 4 };
    rect(api, x, 56, kw, 7, COLOR_FILL);
    if k.is_empty() {
        for &b in &[0x31u8, 0x22, 0x24, 0x35] {
            let dx = (b >> 4) as i16;
            rect(api, x + dx, 56 + (b & 7) as i16, if dx == 3 { 1 } else { 3 }, 1, COLOR_CLEAR);
        }
    } else {
        txt(api, x + 2, 61, k, COLOR_CLEAR, ALIGN_LEFT);
    }
    txt(api, x + kw as i16 + 2, 61, lbl, COLOR_FILL, ALIGN_LEFT);
}

#[inline(never)]
fn render_sheet(api: &KrxApiTable, st: &VfoState) {
    rect(api, 0, 34, 128, 1, COLOR_FILL);
    rect(api, 0, 35, 128, 29, COLOR_CLEAR);

    let pk = st.pop_kind.min(4);
    hang_tab(api, nth(TITLES, pk));

    if pk == POP_SLIDER {
        let v = st.pop_val.clamp(0, 9) as u8;
        txt(api, 124, 41, nth(SQ_LBLS, v), COLOR_FILL, ALIGN_RIGHT);

        // Sleek rounded capsule graph (zero interior padding gap, spring-animated fill).
        api.draw_rect(4, 45, 120, 7, COLOR_FILL);
        api.clear_corners(4, 45, 120, 7);
        let fill_w = ((st.sel_y_q4 >> 4) as i16).clamp(0, 118) as u8;
        if fill_w > 0 {
            rect(api, 5, 46, fill_w, 5, COLOR_FILL);
        }
        // Live RSSI signal needle on the squelch threshold bar (-127..-49 dBm -> 5..122 px).
        let rssi = st.radio.rssi_dbm;
        if rssi > -130 {
            let r = (rssi as i32 + 127).clamp(0, 78);
            let sx = 5 + ((r * 3) >> 1) as i16;
            let nc = if sx < 5 + fill_w as i16 { COLOR_CLEAR } else { COLOR_FILL };
            rect(api, sx, 46, 1, 5, nc);
        }
        // Scale band ticks directly under the graph (0 / LOW / MID / MAX).
        dots(api, 5, 122, 52, 39, COLOR_FILL);
    } else {
        api.draw_icon(8, 45, icon::ARROW_LEFT, COLOR_FILL);
        api.draw_icon(112, 45, icon::ARROW_RIGHT, COLOR_FILL);
        if pk == POP_FONT {
            let halo: &[u8] = if (st.cfg.flags & CFG_FLAG_HALO) != 0 { b"Halo:ON" } else { b"Halo:OFF" };
            txt(api, 124, 41, halo, COLOR_FILL, ALIGN_RIGHT);
            txt(api, 64, 51, nth(FONT_NAMES, st.cfg.digit_font_id), COLOR_FILL, ALIGN_CENTER);
        } else if pk == POP_SAVE_CH {
            txt(api, 124, 41, nth(VFO_LBLS, (st.active_slot & 3).min(2)), COLOR_FILL, ALIGN_RIGHT);
            let (q, r) = div_rem_10((st.save_slot + 1) as u8);
            let (d2, d1) = div_rem_10(q);
            let sb = [b'C', b'H', b' ', b'0' + d2, b'0' + d1, b'0' + r];
            txt(api, 64, 51, &sb, COLOR_FILL, ALIGN_CENTER);
        } else {
            let si = st.pop_val.clamp(0, 8) as u8;
            txt(api, 64, 51, nth(SHIFT_LBLS, si), COLOR_FILL, ALIGN_CENTER);
        }
    }
    // Farad soft-key bar divider (dotted at y = 54) + real hardware soft keys.
    dots(api, 0, 127, 54, 2, COLOR_FILL);
    let lk: &[u8] = if pk == POP_FONT || pk == POP_TONE { b"*" } else { b"" };
    soft_key(api, 3, lk, nth(KEY_TXT, pk));
    let rlbl: &[u8] = if pk == POP_SAVE_CH { b"Save" } else { b"Done" };
    let rw = measure(api, b"M") + 6 + measure(api, rlbl);
    soft_key(api, 125 - rw, b"M", rlbl);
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
