//! P1 v2 Block 0 (`PAGE_HUD`): Unified Dual-VFO Half Renderer (`cmd == 0`: Top VFO A `y=8..31`,
//! `cmd == 1`: Bottom VFO B `y=40..63`). Matoz/Fagci/DeltaFW-inspired crisp Channel Name + Font
//! layout with customizable digit/text fonts and clean left/right gutters.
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
fn draw_aligned(
    api: &KrxApiTable,
    st: &mut VfoState,
    x0: i16,
    y: i16,
    ptr: *const u8,
    len: u16,
    font: u8,
) {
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
    let tw = call_text(api, req);
    let free = 88 - tw;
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
        let al = ch_align(st.cfg.ch_display_mode);
        if al == CH_ALIGN_CENTER {
            draw_x = x0 + (free >> 1);
        } else if al == CH_ALIGN_RIGHT {
            draw_x = x0 + free;
        }
    }
    req.x = draw_x;
    req.arg = (x0 + 88) - draw_x;
    req.flags = KRX_TEXT_CLIP;
    let _ = call_text(api, req);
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

fn split_freq(api: &KrxApiTable, hz: u32, out: &mut [u8; 8]) {
    let mut rem = 0u32;
    let m = api.udivmod_rem(hz, 1_000_000, &mut rem) as u16;
    let mut r2 = 0u32;
    let k = api.udivmod_rem(rem, 1_000, &mut r2) as u16;
    let t = div_rem_10_u16(r2 as u16).0 as u8;
    split3(m, out.as_mut_ptr());
    split3(k, unsafe { out.as_mut_ptr().add(3) });
    let (t1, t0) = div_rem_10(t);
    out[6] = b'0' + t1;
    out[7] = b'0' + t0;
}

#[inline(never)]
fn blit_big(fb: *mut u8, x: i16, y: i16, dy: u8, g: u8, st: &VfoState) {
    if fb.is_null() || g >= 11 || st.hero_w == 0 {
        return;
    }
    let off = (g as usize) * (st.hero_stride as usize);
    let p = st.hero_digits.as_ptr();
    let w = st.hero_w.min(13) as usize;
    let p0 = (y as usize) >> 3;
    let base_sh = (y as u32) & 7;
    let hh = st.hero_h.min(15).max(11) as u32;
    let gmask = (1u32 << hh) - 1;
    let dy_u = (dy as u32).min(hh);
    let neg = st.digit_roll_dir < 0;
    let mut c = 0usize;
    while c < w {
        let cx = x + c as i16;
        if cx >= 18 && cx < 114 {
            let ucx = cx as usize;
            let raw = unsafe { (*p.add(off + c) as u32) | ((*p.add(off + w + c) as u32) << 8) };
            let sh_raw = (if neg { raw >> dy_u } else { raw << dy_u }) & gmask;
            let bits = sh_raw << base_sh;
            let hi = (bits >> 16) as u8;
            unsafe {
                *fb.add((p0 << 7) + ucx) |= bits as u8;
                *fb.add(((p0 + 1) << 7) + ucx) |= (bits >> 8) as u8;
                if hi != 0 {
                    *fb.add(((p0 + 2) << 7) + ucx) |= hi;
                }
            }
        }
        c += 1;
    }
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
    let fb = api.framebuffer_ptr();
    let is_sel = st.active_slot == slot;
    let is_tx = st.radio.ptt_active != 0 && st.radio.active_vfo == slot;
    let ch_rx = st.channels[su].rx_frequency_hz;
    let ch_tx = st.channels[su].tx_frequency_hz;
    let ch_mod = st.channels[su].modulation;
    let ch_sql = st.channels[su].squelch_level;
    let hz = if is_tx && ch_tx >= MIN_FREQ_HZ { ch_tx } else { ch_rx };

    let is_mr = st.op_modes[su] != 0;
    let ent = is_sel && st.entry_len > 0 && !is_mr;
    let mut digs = [0u8; 8];
    let disp_hz = hz.saturating_sub((st.cfg.lo_offset_khz as u32) * 1_000);
    split_freq(api, disp_hz, &mut digs);
    let sw = st.hero_w.max(10) as i16;
    let hh = st.hero_h.max(11) as i16;
    let y = y0 + 1 + ((15 - hh) >> 1);
    let slide = if is_sel && st.cfg.anim_style != ANIM_NONE {
        (st.vfo_slide_q4 >> 4).min(4).max(-4)
    } else {
        0
    };

    // Memory Display Modes: 0=Freq, 1=Name, 2=Name+Frq (default), 3=Frq+Name, 4=Name+Ch
    let dm = ch_disp(st.cfg.ch_display_mode);
    let p = unsafe { st.io_buf.as_mut_ptr().add(32) };
    if is_mr {
        split3(st.mem_idx[su] + 1, unsafe { p.add(1) });
    }
    let show_name_hero = is_mr && !ent && (dm == 1 || dm == 2 || dm == 4) && st.channels[su].name[0] != 0;
    if show_name_hero {
        let tfont = if st.cfg.text_font_id != 0 { FONT_TOMTHUMB } else { FONT_MUMATRIX };
        let ny = if dm == 1 { y0 + 13 } else { y0 + 9 };
        let x0 = 20 + slide;
        let rp = st.channels[su].name.as_ptr();
        let mut n = 0usize;
        while n < 16 && unsafe { *rp.add(n) } != 0 {
            n += 1;
        }
        draw_aligned(api, st, x0, ny, rp, n as u16, tfont);
        if dm == 2 || dm == 4 {
            unsafe {
                *p = b'#';
                *p.add(4) = b' ';
                let mut k = 0usize;
                while k < 8 {
                    *p.add(5 + k + usize::from(k >= 3)) = *digs.as_ptr().add(k);
                    k += 1;
                }
                *p.add(8) = b'.';
            }
            let start = if dm == 4 { 0 } else { 5 + usize::from(digs[0] == b'0') };
            draw_aligned(api, st, x0, y0 + 16, unsafe { p.add(start) }, (14 - start) as u16, FONT_TOMTHUMB);
        }
        rect(api, 0, y0, 18, 17, COLOR_CLEAR);
    } else {
        let mut x = 112 - (sw * 6 + 4) + slide;
        let mut i = 0usize;
        while i < 6 {
            if i == 3 {
                rect(api, x + 1, y + hh - 2, 2, 2, COLOR_FILL);
                x += 4;
            }
            if !ent || i < st.entry_len as usize {
                let d = if ent { st.entry_digits[i] } else { digs[i] - b'0' };
                if !(i == 0 && d == 0 && !ent) {
                    blit_big(fb, x, y, if is_sel { st.digit_roll[i] } else { 0 }, d, st);
                }
            } else {
                rect(api, x + 2, y + (hh >> 1), (sw - 4) as u8, 2, COLOR_FILL);
            }
            x += sw;
            i += 1;
        }
    }

    // Crisp 11x9 [A]/[B] badge drawn last so marquee never bleeds over left gutter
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
    let left_lbl: &[u8] = if ent {
        b"ENT"
    } else if is_mr {
        unsafe { core::slice::from_raw_parts(p, 4) }
    } else {
        b"VFO"
    };
    txt(api, 2, ay, left_lbl, ALIGN_LEFT);

    let tail_y = (y + hh).min(y0 + 15);
    let fm_y = (y + 4).min(tail_y - 8);
    txt(api, 126, fm_y, nth_packed_slice(MOD_NAMES, ch_mod), ALIGN_RIGHT);
    if !show_name_hero {
        dtxt(api, 126, tail_y, &digs[6..8], FONT_MUMATRIX | (COLOR_FILL << 3) | ((ALIGN_RIGHT as u8) << 4));
    }

    let sq = [b'S', b'Q', b'0' + ch_sql.min(9)];
    let right_lbl = if is_sel { nth_packed_slice(STEP_NAMES, st.step_idx[su]) } else { &sq };
    txt(api, 126, ay, right_lbl, ALIGN_RIGHT);
    1
}

krx_entry!(entry);
