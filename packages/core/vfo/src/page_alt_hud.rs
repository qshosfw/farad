//! P1 v2 Block 1 (`PAGE_ALT_HUD`): Flagship Alternate VFO Layouts
//! (`Triple VFO A/B/C`, `Split Scope`, `DX Cockpit`) with Channel Name support & low stack.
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
    if fb.is_null() {
        return;
    }
    let mut y = y0;
    while y < y0 + h {
        let row = ((y as usize) >> 3) << 7;
        let bit = 1u8 << (y & 7);
        let mut x = x0;
        while x < x0 + w {
            if ((x ^ y) & 1) == 0 {
                unsafe { *fb.add(row + x as usize) |= bit };
            }
            x += 1;
        }
        y += 1;
    }
}

#[inline(never)]
fn tt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], align: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, COLOR_FILL, align);
}

#[inline(never)]
fn d3_into(v: u16, out: &mut [u8]) {
    let (q, r) = div_rem_10_u16(v);
    let (a, b) = div_rem_10(q as u8);
    out[0] = b'0' + a;
    out[1] = b'0' + b;
    out[2] = b'0' + r;
}

#[inline(never)]
fn draw_vfo_line(api: &KrxApiTable, st: &mut VfoState, slot: u8, y: i16, filled: bool) {
    let su = slot.min(2) as usize;
    let tag = [b'A' + slot.min(2)];
    rect(api, 3, y - 7, 11, 9, COLOR_FILL);
    api.clear_corners(3, y - 7, 11, 9);
    if filled {
        api.draw_text(6, y, &tag, FONT_MUMATRIX, COLOR_CLEAR, ALIGN_LEFT);
    } else {
        rect(api, 4, y - 6, 9, 7, COLOR_CLEAR);
        tt(api, 7, y - 1, &tag, ALIGN_LEFT);
    }
    let mod_i = st.channels[su].modulation;
    if st.op_modes[su] != 0 && (st.cfg.ch_display_mode & 3) != 0 && st.channels[su].name[0] != 0 {
        let mut n = 0usize;
        while n < 14 && st.channels[su].name[n] != 0 {
            n += 1;
        }
        api.draw_text(17, y, &st.channels[su].name[..n], FONT_MUMATRIX, COLOR_FILL, ALIGN_LEFT);
    } else {
        let mut rem = 0u32;
        let m = api.udivmod_rem(st.channels[su].rx_frequency_hz, 1_000_000, &mut rem) as u16;
        let mut r2 = 0u32;
        let k = api.udivmod_rem(rem, 1_000, &mut r2) as u16;
        let buf = &mut st.io_buf[..10];
        d3_into(m, &mut buf[0..3]);
        buf[3] = b'.';
        d3_into(k, &mut buf[4..7]);
        d3_into(r2 as u16, &mut buf[7..10]);
        let off = usize::from(buf[0] == b'0');
        api.draw_text(
            102,
            y,
            unsafe { core::slice::from_raw_parts(buf.as_ptr().add(off), 7 - off) },
            FONT_MUMATRIX,
            COLOR_FILL,
            ALIGN_RIGHT,
        );
        tt(api, 113, y, &buf[7..9], ALIGN_RIGHT);
    }
    tt(api, 125, y, nth_packed_slice(MOD_NAMES, mod_i), ALIGN_RIGHT);
}

#[inline(never)]
fn draw_attrs(api: &KrxApiTable, ch: &ChannelRec, y: i16) {
    let p = if ch.power_mw >= 4000 { b'H' } else if ch.power_mw >= 1500 { b'M' } else { b'L' };
    let b = [p, b' ', if (ch.flags & CH_FLAG_WIDE) != 0 { b'W' } else { b'N' }];
    tt(api, 17, y, &b, ALIGN_LEFT);
}

#[inline(never)]
fn capsule_bar(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, fill: u8) {
    rbox(api, x, y, w, h);
    let fw = fill.min(w - 2);
    if fw > 0 {
        rect(api, x + 1, y + 1, fw, h - 2, COLOR_FILL);
    }
}

fn entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 1;
    }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    api.clear();
    if st.cfg.layout_id == LAYOUT_HERO_XL {
        let act = st.active_slot.min(2);
        let rx_live = st.radio.squelch_open != 0 || (st.radio._reserved & 1) != 0;
        let is_tx = st.radio.ptt_active != 0;
        let mut s = 0u8;
        while s < 3 {
            let ry = 9 + (s as i16) * 18;
            let is_act = s == act;
            draw_vfo_line(api, st, s, ry + 8, is_act);
            draw_attrs(api, &st.channels[s as usize], ry + 14);
            if is_act && (rx_live || is_tx) {
                let seg = if is_tx { (st.mic_q4 >> 4) as u8 } else { (st.s_bar_q4 >> 4) as u8 };
                capsule_bar(api, 76, ry + 10, 48, 5, seg.min(12) * 4);
            } else {
                let sq = [b'S', b'Q', b'0' + st.channels[s as usize].squelch_level.min(9)];
                tt(api, 125, ry + 14, &sq, ALIGN_RIGHT);
            }
            if is_act {
                rbox(api, 0, ry, 128, 17);
            } else if s < 2 {
                dither(api, 2, (ry + 17) as u8, 124, 1);
            }
            s += 1;
        }
        return 1;
    }

    let s = st.active_slot.min(2);
    draw_vfo_line(api, st, s, 17, true);
    draw_attrs(api, &st.channels[s as usize], 25);
    if st.cfg.layout_id == LAYOUT_DX_COCKPIT {
        let dhz = st.fine_dhz[s as usize];
        let mut vb = [if dhz < 0 { b'-' } else { b'+' }, 0, 0, 0, b'H', b'z'];
        d3_into(dhz.unsigned_abs().min(999), &mut vb[1..4]);
        tt(api, 3, 25, b"DX", ALIGN_LEFT);
        tt(api, 125, 25, &vb, ALIGN_RIGHT);
        tt(api, 2, 41, b"AFC", ALIGN_LEFT);
        rbox(api, 18, 35, 108, 7);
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
    1
}

krx_entry!(entry);
