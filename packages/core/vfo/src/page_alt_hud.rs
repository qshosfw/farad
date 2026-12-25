//! P1 v2 Block 1 (`PAGE_ALT_HUD`): Polished Alternate Flagship Layouts:
//! - `LAYOUT_TWIN_TRIPLE`: Symmetric Dual / Triple-VFO Deck (`A / B / C`) with rounded pills
//! - `LAYOUT_SPLIT_SCOPE`: Active VFO + Live 64-Bin Bayer-Dithered Bandscope
//! - `LAYOUT_DX_COCKPIT`: `0.1 Hz` Vernier Sub-PLL + Bayer-Dithered AFC Zero-Beat Lock Zone
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB,
    KrxApiTable, div_rem_10, div_rem_10_u16, krx_entry, nth_packed_slice, prop,
};
use shared::*;

#[inline(never)]
fn nth(tbl: &'static [u8], i: u8) -> &'static [u8] {
    nth_packed_slice(tbl, i)
}

#[inline(never)]
fn rect(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, c: u8) {
    api.fill_rect(x, y, w, h, c);
}

#[inline(never)]
fn pill(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8) {
    rect(api, x, y, w, h, COLOR_FILL);
    api.clear_corners(x, y, w, h);
}

#[inline(never)]
fn dither(api: &KrxApiTable, x0: u8, y0: u8, w: u8, h: u8) {
    let fb = api.framebuffer_ptr();
    if fb.is_null() { return; }
    let mut y = y0;
    let y1 = y0 + h;
    let x1 = x0 + w;
    while y < y1 {
        let row = ((y as usize) >> 3) << 7;
        let bit = 1u8 << (y & 7);
        let mut x = x0;
        while x < x1 {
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
fn d3(v: u16, out: &mut [u8], lead: bool) {
    let (q, r) = div_rem_10_u16(v);
    let (a, b) = div_rem_10(q as u8);
    out[0] = if lead && a == 0 { b' ' } else { b'0' + a };
    out[1] = if lead && a == 0 && b == 0 { b' ' } else { b'0' + b };
    out[2] = b'0' + r;
}

#[inline(never)]
fn fmt_freq(api: &KrxApiTable, hz: u32, out: &mut [u8; 10]) {
    let mut rem = 0u32;
    let m = api.udivmod_rem(hz, 1_000_000, &mut rem) as u16;
    let mut r2 = 0u32;
    let k = api.udivmod_rem(rem, 1_000, &mut r2) as u16;
    let t = api.udivmod(r2, 10) as u8;
    d3(m, &mut out[0..3], true);
    out[3] = b'.';
    d3(k, &mut out[4..7], false);
    out[7] = b'.';
    let (t1, t0) = div_rem_10(t);
    out[8] = b'0' + t1;
    out[9] = b'0' + t0;
}

#[inline(never)]
fn mini_sbar(api: &KrxApiTable, x0: i16, y: i16, h: u8, st: &VfoState) {
    let segs = ((st.s_bar_q4 >> 4) as u8).min(12);
    let mut s = 0u8;
    while s < 12 {
        let bx = x0 + (s as i16) * 5;
        if s < segs {
            rect(api, bx, y, 4, h, COLOR_FILL);
            if s >= 9 && h > 2 { rect(api, bx + 1, y + 1, 2, h - 2, COLOR_CLEAR); }
        } else {
            rect(api, bx + 1, y + h as i16 - 1, 2, 1, COLOR_FILL);
        }
        s += 1;
    }
}

#[inline(never)]
fn vfo_badge(api: &KrxApiTable, x: i16, y: i16, slot: u8, filled: bool) {
    let tag = [b'A' + slot.min(2)];
    pill(api, x, y, 11, 9);
    if filled {
        txt(api, x + 3, y + 7, &tag, FONT_MUMATRIX, COLOR_CLEAR, ALIGN_LEFT);
    } else {
        rect(api, x + 1, y + 1, 9, 7, COLOR_CLEAR);
        txt(api, x + 4, y + 6, &tag, FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    }
}

#[inline(never)]
fn render_triple(api: &KrxApiTable, st: &VfoState) {
    let act = st.active_slot.min(2);
    let mut fbuf = [b' '; 10];
    let mut s = 0u8;
    while s < 3 {
        let ry = 9 + (s as i16) * 18;
        let is_act = s == act;
        let ch = &st.channels[s as usize];
        vfo_badge(api, 2, ry + 1, s, is_act);
        fmt_freq(api, ch.rx_frequency_hz, &mut fbuf);
        txt(api, 126, ry + 9, &fbuf, FONT_MUMATRIX, COLOR_FILL, ALIGN_RIGHT);
        txt(api, 14, ry + 15, nth(MOD_NAMES, ch.modulation), FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
        if is_act {
            mini_sbar(api, 66, ry + 11, 4, st);
        } else {
            let sq = [b'S', b'Q', b'0' + ch.squelch_level.min(9)];
            txt(api, 126, ry + 15, &sq, FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);
        }
        if s < 2 { dither(api, 2, (ry + 17) as u8, 124, 1); }
        s += 1;
    }
}

#[inline(never)]
fn render_scope(api: &KrxApiTable, st: &VfoState) {
    let ch = active_ch(st);
    let mut fbuf = [b' '; 10];
    fmt_freq(api, ch.rx_frequency_hz, &mut fbuf);
    vfo_badge(api, 2, 9, st.active_slot, true);
    txt(api, 126, 17, &fbuf, FONT_MUMATRIX, COLOR_FILL, ALIGN_RIGHT);
    mini_sbar(api, 2, 22, 4, st);
    pill(api, 98, 20, 28, 7);
    txt(api, 112, 25, b"SCOPE", FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_CENTER);
    rect(api, 0, 62, 128, 1, COLOR_FILL);
    dither(api, 0, 46, 128, 1);
    rect(api, 64, 30, 1, 32, COLOR_FILL);
    let mut i = 0usize;
    while i < 64 {
        let h = (st.scope_bins[i] >> 3).min(28);
        if h > 0 {
            let top = 62 - h as i16;
            dither(api, (i as u8) << 1, (top + 1) as u8, 2, h - 1);
            rect(api, (i as i16) << 1, top, 2, 1, COLOR_FILL);
        }
        i += 1;
    }
}

#[inline(never)]
fn render_dx(api: &KrxApiTable, st: &VfoState) {
    let ch = active_ch(st);
    let act = st.active_slot.min(2) as usize;
    let mut fbuf = [b' '; 10];
    fmt_freq(api, ch.rx_frequency_hz, &mut fbuf);
    pill(api, 2, 9, 17, 9);
    txt(api, 10, 16, b"DX", FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_CENTER);
    txt(api, 23, 16, nth(MOD_NAMES, ch.modulation), FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    txt(api, 126, 16, b"0.1Hz", FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);
    txt(api, 126, 29, &fbuf, FONT_MUMATRIX, COLOR_FILL, ALIGN_RIGHT);
    let dhz = st.fine_dhz[act];
    let mut vb = [if dhz < 0 { b'-' } else { b'+' }, b'0', b'0', b'.', b'0', b'H', b'z'];
    let mut tmp = [0u8; 3];
    d3(dhz.unsigned_abs().min(999), &mut tmp, false);
    vb[1] = tmp[0]; vb[2] = tmp[1]; vb[4] = tmp[2];
    txt(api, 2, 29, &vb, FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    dither(api, 56, 37, 17, 7);
    rect(api, 20, 40, 88, 1, COLOR_FILL);
    rect(api, 64, 37, 1, 7, COLOR_FILL);
    let afc = (api.prop_get32(prop::RF_AFC) as i16 >> 3).clamp(-42, 42);
    rect(api, 62 + afc, 38, 5, 5, COLOR_FILL);
    txt(api, 2, 42, b"AFC", FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    mini_sbar(api, 24, 52, 5, st);
    txt(api, 2, 57, b"SIG", FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
}

fn entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if !arg.is_null() {
        let st = unsafe { &*(arg as *const VfoState) };
        api.clear();
        if st.cfg.layout_id == LAYOUT_HERO_XL {
            render_triple(api, st);
        } else if st.cfg.layout_id == LAYOUT_DX_COCKPIT {
            render_dx(api, st);
        } else {
            render_scope(api, st);
        }
    }
    1
}

krx_entry!(entry);
