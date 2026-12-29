//! P1 v2 Block 24 (`PAGE_MEM_HUD`): Dedicated Dual-VFO Memory Channel Half Renderer
//! (`Name`, `Name+Frq`, `Name+Ch`, `Ch+Frq`) with `Bold`/`Clean`/`Pill`/`Compact` Name Styles,
//! crisp `5x7` frequency sub-line, Center/Left/Right alignment, and smooth ping-pong marquee.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB, KrxApiTable,
    KrxTextReq, Op, div_rem_10, div_rem_10_u16, krx_entry, nth_packed_slice,
    types::{KRX_TEXT_CLIP, KRX_TEXT_MEASURE},
};
use shared::*;

#[inline(never)]
fn rect(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, c: u8) {
    api.fill_rect(x, y, w, h, c);
}

#[inline(never)]
fn call_text(api: &KrxApiTable, req: &KrxTextReq) -> i16 {
    api.call_op(Op::GfxText, req as *const KrxTextReq as usize, 0, 0) as i16
}

#[inline(never)]
fn dtxt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], fca: u8) {
    let req = KrxTextReq {
        text: s.as_ptr(),
        x,
        y,
        len: s.len() as u16,
        arg: (fca >> 4) as i16,
        font: fca & 7,
        color: (fca >> 3) & 1,
        flags: 0,
        _pad: 0,
    };
    let _ = call_text(api, &req);
}

#[inline(always)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], align: i16) {
    dtxt(api, x, y, s, FONT_TOMTHUMB | (COLOR_FILL << 3) | ((align as u8) << 4));
}

#[inline(never)]
fn split3(v: u16, out: *mut u8) {
    let (q, r) = div_rem_10_u16(v);
    let (d2, d1) = div_rem_10(q as u8);
    unsafe {
        *out = b'0' + d2;
        *out.add(1) = b'0' + d1;
        *out.add(2) = b'0' + r;
    }
}

#[inline(never)]
fn draw_styled(
    api: &KrxApiTable,
    st: &mut VfoState,
    x0: i16,
    y: i16,
    ptr: *const u8,
    len: u16,
    style: u8, // bits 0..1: font, bit 2: bold, bit 3: pill
) {
    let font = style & 3;
    let req = unsafe { &mut *(st.io_buf.as_mut_ptr() as *mut KrxTextReq) };
    req.text = ptr;
    req.x = x0;
    req.y = y;
    req.len = len;
    req.arg = 0;
    req.font = font;
    req.color = COLOR_FILL;
    req.flags = KRX_TEXT_MEASURE;
    req._pad = 0;
    let tw = call_text(api, req) + i16::from((style & 4) != 0);
    let free = 96 - tw;
    let mut draw_x = x0;
    if free < 0 {
        if st.anim_speed != 0 {
            let span = (-free) as u32;
            let half = span + 16;
            let cyc = half << 1;
            let mut ph = 0u32;
            let _ = api.udivmod_rem(st.marquee_px as u32, cyc, &mut ph);
            let pos = if ph < half { ph } else { cyc - ph };
            draw_x = x0 - pos.saturating_sub(8).min(span) as i16;
        }
    } else {
        let al = (st.cfg.ch_display_mode >> 4) & 3;
        if al == CH_ALIGN_CENTER {
            draw_x = x0 + (free >> 1);
        } else if al == CH_ALIGN_RIGHT {
            draw_x = x0 + free;
        }
    }
    if (style & 8) != 0 {
        let pw = (tw + 4).min(96) as u8;
        let px = (draw_x - 2).max(x0);
        rect(api, px, y - 7, pw, 9, COLOR_FILL);
        api.clear_corners(px, y - 7, pw, 9);
        req.color = COLOR_CLEAR;
    }
    req.x = draw_x;
    req.arg = (x0 + 96) - draw_x;
    req.flags = KRX_TEXT_CLIP;
    let _ = call_text(api, req);
    if (style & 4) != 0 {
        req.x = draw_x + 1;
        req.arg -= 1;
        let _ = call_text(api, req);
    }
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    let slot = (cmd as u8) & 1;
    let su = slot as usize;
    let y0 = if slot == 0 { 8i16 } else { 40i16 };
    let ay = y0 + 21;
    rect(api, 0, y0, 128, 24, COLOR_CLEAR);

    let is_sel = st.active_slot == slot;
    let is_tx = st.radio.ptt_active != 0 && st.radio.active_vfo == slot;
    let ch_rx = st.channels[su].rx_frequency_hz;
    let ch_tx = st.channels[su].tx_frequency_hz;
    let ch_mod = st.channels[su].modulation;
    let ch_sql = st.channels[su].squelch_level;
    let hz = if is_tx && ch_tx >= MIN_FREQ_HZ { ch_tx } else { ch_rx };
    let disp_hz = hz.saturating_sub((st.cfg.lo_offset_khz as u32) * 1_000);

    let dm = st.cfg.ch_display_mode & 7;
    let ns = st.cfg.text_font_id;
    let tfont = if ns == NAME_STYLE_COMPACT { FONT_TOMTHUMB } else { FONT_MUMATRIX };
    let style = tfont
        | (if is_sel && ns == NAME_STYLE_BOLD { 4 } else { 0 })
        | (if is_sel && ns == NAME_STYLE_PILL { 8 } else { 0 });
    let slide = if is_sel && st.cfg.anim_style != ANIM_NONE {
        (st.vfo_slide_q4 >> 4).min(4).max(-4)
    } else {
        0
    };
    let x0 = 16 + slide;
    let ny = if dm == 1 { y0 + 13 } else { y0 + 8 };

    let p = unsafe { st.io_buf.as_mut_ptr().add(32) };
    split3(st.mem_idx[su] + 1, unsafe { p.add(1) });
    if dm == 5 {
        let mut cb = [b'C', b'H', b'-', 0, 0, 0];
        split3(st.mem_idx[su] + 1, unsafe { cb.as_mut_ptr().add(3) });
        draw_styled(api, st, x0, ny, cb.as_ptr(), 6, style);
    } else {
        let rp = st.channels[su].name.as_ptr();
        let mut n = 0usize;
        while n < 16 && unsafe { *rp.add(n) } != 0 {
            n += 1;
        }
        draw_styled(api, st, x0, ny, rp, n as u16, style);
    }

    if dm != 1 {
        let mut rem = 0u32;
        let m = api.udivmod_rem(disp_hz, 1_000_000, &mut rem) as u16;
        let mut r2 = 0u32;
        let k = api.udivmod_rem(rem, 1_000, &mut r2) as u16;
        let t = div_rem_10_u16(r2 as u16).0 as u8;
        let (t1, t0) = div_rem_10(t);
        unsafe {
            *p = b'#';
            *p.add(4) = b' ';
            *p.add(8) = b'.';
            *p.add(12) = b'0' + t1;
            *p.add(13) = b'0' + t0;
        }
        split3(m, unsafe { p.add(5) });
        split3(k, unsafe { p.add(9) });
        let start = if dm == 4 { 0 } else { 5 + usize::from(unsafe { *p.add(5) } == b'0') };
        let ffont = if dm == 4 { FONT_TOMTHUMB } else { FONT_MUMATRIX };
        draw_styled(api, st, x0, y0 + 16, unsafe { p.add(start) }, (14 - start) as u16, ffont);
    }

    // Clear left gutter so marquee never bleeds under [A]/[B] badge
    rect(api, 0, y0, 15, 17, COLOR_CLEAR);
    let vtag = [b'A' + slot];
    rect(api, 2, y0 + 3, 11, 9, COLOR_FILL);
    api.clear_corners(2, y0 + 3, 11, 9);
    if is_sel {
        dtxt(api, 5, y0 + 10, &vtag, FONT_MUMATRIX | (COLOR_CLEAR << 3));
    } else {
        rect(api, 3, y0 + 4, 9, 7, COLOR_CLEAR);
        txt(api, 6, y0 + 9, &vtag, ALIGN_LEFT);
    }
    unsafe { *p = b'M'; }
    txt(api, 2, ay, unsafe { core::slice::from_raw_parts(p, 4) }, ALIGN_LEFT);
    txt(api, 126, y0 + 5, nth_packed_slice(MOD_NAMES, ch_mod), ALIGN_RIGHT);
    let sq = [b'S', b'Q', b'0' + ch_sql.min(9)];
    let right_lbl = if is_sel { nth_packed_slice(STEP_NAMES, st.step_idx[su]) } else { &sq };
    txt(api, 126, ay, right_lbl, ALIGN_RIGHT);
    1
}

krx_entry!(entry);
