//! P1 v2 Block 1 (`PAGE_ALT_HUD`): Flagship Alternate VFO Layouts
//! (`Triple VFO A/B/C`, `Split Scope`, `DX Cockpit`) matching `Pro Dual` ergonomics & Farad design.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB, KrxApiTable,
    div_rem_10, div_rem_10_u16, krx_entry, nth_packed_slice, prop,
};
use shared::*;

#[inline(never)]
fn rect(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, c: u8) {
    api.fill_rect(x, y, w, h, c);
}

#[inline(never)]
fn rbox(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8) {
    api.draw_rect(x, y, w, h, COLOR_FILL);
    api.clear_corners(x, y, w, h);
}

#[inline(never)]
fn dither(api: &KrxApiTable, x0: u8, y0: u8, w: u8, h: u8) {
    let fb = api.framebuffer_ptr();
    if fb.is_null() { return; }
    let mut y = y0;
    while y < y0 + h {
        let row = ((y as usize) >> 3) << 7;
        let bit = 1u8 << (y & 7);
        let mut x = x0;
        while x < x0 + w {
            if ((x ^ y) & 1) == 0 { unsafe { *fb.add(row + x as usize) |= bit; } }
            x += 1;
        }
        y += 1;
    }
}

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], font: u8, col: u8, align: i16) {
    api.draw_text(x, y, s, font, col, align);
}

#[inline(never)]
fn tt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], align: i16) {
    txt(api, x, y, s, FONT_TOMTHUMB, COLOR_FILL, align);
}

#[inline(never)]
fn d3(v: u16, lead: bool) -> [u8; 3] {
    let (q, r) = div_rem_10_u16(v);
    let (a, b) = div_rem_10(q as u8);
    [
        if lead && a == 0 { b' ' } else { b'0' + a },
        if lead && a == 0 && b == 0 { b' ' } else { b'0' + b },
        b'0' + r,
    ]
}

/// Draw `[A]/[B]/[C]` badge + crisp `433.500` + `00` + `FM` frequency row (zero double dots!).
#[inline(never)]
fn draw_vfo_line(api: &KrxApiTable, ch: &ChannelRec, slot: u8, y: i16, filled: bool) {
    let tag = [b'A' + slot.min(2)];
    rect(api, 3, y - 7, 11, 9, COLOR_FILL);
    api.clear_corners(3, y - 7, 11, 9);
    if filled {
        txt(api, 6, y, &tag, FONT_MUMATRIX, COLOR_CLEAR, ALIGN_LEFT);
    } else {
        rect(api, 4, y - 6, 9, 7, COLOR_CLEAR);
        tt(api, 7, y - 1, &tag, ALIGN_LEFT);
    }
    let mut rem = 0u32;
    let m = d3(api.udivmod_rem(ch.rx_frequency_hz, 1_000_000, &mut rem) as u16, true);
    let mut r2 = 0u32;
    let k = d3(api.udivmod_rem(rem, 1_000, &mut r2) as u16, false);
    let t = d3(r2 as u16, false);
    let f7 = [m[0], m[1], m[2], b'.', k[0], k[1], k[2]];
    txt(api, 102, y, &f7, FONT_MUMATRIX, COLOR_FILL, ALIGN_RIGHT);
    tt(api, 113, y, &t[0..2], ALIGN_RIGHT);
    tt(api, 125, y, nth_packed_slice(MOD_NAMES, ch.modulation), ALIGN_RIGHT);
}

#[inline(never)]
fn draw_attrs(api: &KrxApiTable, ch: &ChannelRec, y: i16) {
    let p = if ch.power_mw >= 4000 { b'H' } else if ch.power_mw >= 1500 { b'M' } else { b'L' };
    let b = [
        p, b' ',
        if (ch.flags & CH_FLAG_WIDE) != 0 { b'W' } else { b'N' }, b' ',
        if ch.scram_mode >= 2 { b'H' } else if ch.scram_mode != 0 { b'S' } else { b' ' },
    ];
    tt(api, 17, y, &b, ALIGN_LEFT);
}

/// Sleek Farad rounded capsule bar (zero-padding fill + dithered unfilled rail).
#[inline(never)]
fn capsule_bar(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, fill: u8) {
    rbox(api, x, y, w, h);
    let fw = fill.min(w - 2);
    if fw > 0 { rect(api, x + 1, y + 1, fw, h - 2, COLOR_FILL); }
    if fw + 2 < w {
        dither(api, x as u8 + 1 + fw, (y + (h as i16 >> 1)) as u8, w - 2 - fw, 1);
    }
}

#[inline(never)]
fn render_triple(api: &KrxApiTable, st: &VfoState) {
    let act = st.active_slot.min(2);
    let rx_live = st.radio.squelch_open != 0 || (st.radio._reserved & 1) != 0;
    let is_tx = st.radio.ptt_active != 0;
    let mut s = 0u8;
    while s < 3 {
        let ry = 9 + (s as i16) * 18;
        let is_act = s == act;
        let ch = &st.channels[s as usize];
        draw_vfo_line(api, ch, s, ry + 8, is_act);
        draw_attrs(api, ch, ry + 14);
        if is_act && (rx_live || is_tx) {
            let seg = if is_tx { (st.mic_q4 >> 4) as u8 } else { (st.s_bar_q4 >> 4) as u8 };
            capsule_bar(api, 76, ry + 10, 48, 5, (seg.min(12)) * 4);
        } else {
            let sq = [b'S', b'Q', b'0' + ch.squelch_level.min(9)];
            tt(api, 125, ry + 14, &sq, ALIGN_RIGHT);
        }
        if is_act { rbox(api, 0, ry, 128, 17); }
        else if s < 2 { dither(api, 2, (ry + 17) as u8, 124, 1); }
        s += 1;
    }
}

fn entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if !arg.is_null() {
        let st = unsafe { &*(arg as *const VfoState) };
        api.clear();
        if st.cfg.layout_id == LAYOUT_HERO_XL {
            render_triple(api, st);
        } else {
            let s = st.active_slot.min(2);
            let ch = &st.channels[s as usize];
            draw_vfo_line(api, ch, s, 17, true);
            draw_attrs(api, ch, 25);
            if st.cfg.layout_id == LAYOUT_DX_COCKPIT {
                let dhz = st.fine_dhz[s as usize];
                let v3 = d3(dhz.unsigned_abs().min(999), false);
                let vb = [if dhz < 0 { b'-' } else { b'+' }, v3[0], v3[1], v3[2], b'H', b'z'];
                tt(api, 3, 25, b"DX", ALIGN_LEFT);
                tt(api, 125, 25, &vb, ALIGN_RIGHT);
                tt(api, 2, 41, b"AFC", ALIGN_LEFT);
                rbox(api, 18, 35, 108, 7);
                dither(api, 64, 36, 17, 5);
                rect(api, 72, 36, 1, 5, COLOR_FILL);
                let afc = (api.prop_get32(prop::RF_AFC) as i16 >> 3).clamp(-49, 49);
                rect(api, 70 + afc, 36, 5, 5, COLOR_FILL);
                tt(api, 2, 54, b"SIG", ALIGN_LEFT);
                capsule_bar(api, 18, 48, 108, 7, ((st.s_bar_q4 >> 4) as u8).min(12) * 9);
            } else {
                rbox(api, 0, 28, 128, 35);
                dither(api, 2, 45, 124, 1);
                dither(api, 64, 29, 1, 32);
                let mut i = 0usize;
                while i < 62 {
                    let h = (st.scope_bins[i] >> 3).min(30);
                    if h > 0 {
                        let top = 61 - h as i16;
                        let x = 2 + ((i as i16) << 1);
                        dither(api, x as u8, (top + 1) as u8, 2, h - 1);
                        rect(api, x, top, 2, 1, COLOR_FILL);
                    }
                    i += 1;
                }
                tt(api, 3, 35, b"-400k", ALIGN_LEFT);
                tt(api, 125, 35, b"+400k", ALIGN_RIGHT);
            }
        }
    }
    1
}

krx_entry!(entry);
