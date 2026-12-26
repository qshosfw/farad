//! P1 v2 Block 0 (`PAGE_HUD`): Unified Dual-VFO Half Renderer (`cmd == 0`: Top VFO A `y=8..31`,
//! `cmd == 1`: Bottom VFO B `y=40..63`). A always stays on top, B always stays on bottom —
//! active focus moves dynamically in-place with zero swapping and zero code duplication!
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB,
    KrxApiTable, KrxTextReq, Op, div_rem_10, div_rem_10_u16, krx_entry, nth_packed_slice,
    types::{KRX_TEXT_CLIP, KRX_TEXT_MEASURE},
};
use shared::*;

#[inline(never)]
fn rect(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, c: u8) {
    api.fill_rect(x, y, w, h, c);
}

#[inline(never)]
fn pill_fill(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8) {
    rect(api, x, y, w, h, COLOR_FILL);
    api.clear_corners(x, y, w, h);
}

#[inline(never)]
fn draw_marquee(api: &KrxApiTable, st: &VfoState, x0: i16, y: i16, w_max: i16, raw: &[u8; 16], font: u8) {
    let mut n = 0usize;
    while n < 16 && raw[n] != 0 { n += 1; }
    if n == 16 && (raw[15] & 0x80) != 0 {
        while n > 0 && (raw[n - 1] & 0xC0) == 0x80 { n -= 1; }
        if n > 0 && raw[n - 1] >= 0xC0 { n -= 1; }
    }
    let mut req = KrxTextReq {
        text: raw.as_ptr(), x: x0, y, len: n as u16, arg: 0, font, color: COLOR_FILL,
        flags: KRX_TEXT_MEASURE, _pad: 0,
    };
    let tw = api.call_op(Op::GfxText, &req as *const KrxTextReq as usize, 0, 0) as i16;
    let mut ox = 0i16;
    if tw > w_max && st.anim_speed != 0 {
        let span = (tw - w_max) as u32;
        let half = span + 16;
        let cyc = half << 1;
        let mut ph = 0u32;
        let _ = api.udivmod_rem(st.marquee_px as u32, cyc, &mut ph);
        let pos = if ph < half { ph } else { cyc - ph };
        ox = pos.saturating_sub(8).min(span) as i16;
    }
    req.x = x0 - ox;
    req.arg = (x0 + w_max) - req.x;
    req.flags = KRX_TEXT_CLIP;
    let _ = api.call_op(Op::GfxText, &req as *const KrxTextReq as usize, 0, 0);
}

#[inline(never)]
fn split3(v: u16, out: &mut [u8]) {
    let (q, r) = div_rem_10_u16(v);
    let (d2, d1) = div_rem_10(q as u8);
    out[0] = d2; out[1] = d1; out[2] = r;
}

fn split_freq(api: &KrxApiTable, hz: u32, out: &mut [u8; 8]) {
    let mut rem = 0u32;
    let m = api.udivmod_rem(hz, 1_000_000, &mut rem) as u16;
    let mut r2 = 0u32;
    let k = api.udivmod_rem(rem, 1_000, &mut r2) as u16;
    let t = api.udivmod(r2, 10) as u8;
    split3(m, &mut out[0..3]);
    split3(k, &mut out[3..6]);
    let (t1, t0) = div_rem_10(t);
    out[6] = t1; out[7] = t0;
}

#[inline(never)]
fn blit_big(fb: *mut u8, x: i16, y: i16, dy: u8, g: u8, st: &VfoState) {
    if fb.is_null() || g >= 11 || st.hero_w == 0 { return; }
    let off = (g as usize) * (st.hero_stride as usize);
    let p = st.hero_digits.as_ptr();
    let w = st.hero_w.min(13) as usize;
    let p0 = (y as usize) >> 3;
    let base_sh = (y as u32) & 7;
    let hh = st.hero_h.clamp(11, 16) as u32;
    let clip = ((1u32 << hh) - 1) << base_sh;
    let neg = st.digit_roll_dir < 0;
    let mut c = 0usize;
    while c < w {
        let cx = (x + c as i16) as usize;
        let raw = unsafe { (*p.add(off + c) as u32) | ((*p.add(off + w + c) as u32) << 8) };
        let sh_raw = if neg { raw >> (dy as u32) } else { raw << (dy as u32) };
        let bits = (sh_raw << base_sh) & clip;
        unsafe {
            *fb.add((p0 << 7) + cx) |= bits as u8;
            *fb.add(((p0 + 1) << 7) + cx) |= (bits >> 8) as u8;
            *fb.add(((p0 + 2) << 7) + cx) |= (bits >> 16) as u8;
        }
        c += 1;
    }
}

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], align: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, COLOR_FILL, align);
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &*(arg as *const VfoState) };
    let slot = (cmd as u8) & 1;
    let y0 = if slot == 0 { 8i16 } else { 40i16 };
    let ay = y0 + 21;
    rect(api, 0, y0, 128, 24, COLOR_CLEAR);
    let fb = api.framebuffer_ptr();
    let is_sel = st.active_slot == slot;
    let ch = &st.channels[slot as usize];
    let is_tx = st.radio.ptt_active != 0 && st.radio.active_vfo == slot;
    let hz = if is_tx && ch.tx_frequency_hz >= MIN_FREQ_HZ {
        ch.tx_frequency_hz
    } else {
        ch.rx_frequency_hz
    };

    let ent = is_sel && st.entry_len > 0 && st.op_modes[slot as usize] == 0;
    let mut digs = [0u8; 8];
    let disp_hz = hz.saturating_sub((st.cfg.lo_offset_khz as u32) * 1_000);
    split_freq(api, disp_hz, &mut digs);
    let sw = st.hero_w.max(10) as i16;
    let hh = st.hero_h.max(11) as i16;
    let y = y0 + 1 + ((15 - hh) >> 1);
    let slide = if is_sel && st.cfg.anim_style != ANIM_NONE { st.vfo_slide_q4 >> 4 } else { 0 };

    // Memory Channel Display Modes: 0=Freq, 1=UTF-8 Name, 2=Name+Freq, 3=Compact Name+Freq
    let dm = st.cfg.ch_display_mode & 3;
    if st.op_modes[slot as usize] != 0 && !ent && dm != 0 && ch.name[0] != 0 {
        let tfont = if dm == 3 || st.cfg.text_font_id != 0 { FONT_TOMTHUMB } else { FONT_MUMATRIX };
        let ny = if dm == 1 { y0 + 12 } else { y0 + 8 };
        draw_marquee(api, st, 24 + slide, ny, 86, &ch.name, tfont);
        if dm >= 2 {
            let fstr = [b'0' + digs[0], b'0' + digs[1], b'0' + digs[2], b'.', b'0' + digs[3], b'0' + digs[4], b'0' + digs[5]];
            let off = usize::from(fstr[0] == b'0');
            txt(api, 24 + slide, y0 + 15, unsafe { core::slice::from_raw_parts(fstr.as_ptr().add(off), 7 - off) }, ALIGN_LEFT);
        }
        rect(api, 0, y0, 22, 16, COLOR_CLEAR);
    } else {
        let mut x = 112 - (sw * 6 + 4) + slide;
        let mut i = 0usize;
        while i < 6 {
            if i == 3 { rect(api, x + 1, y + hh - 2, 2, 2, COLOR_FILL); x += 4; }
            if !ent || i < st.entry_len as usize {
                let d = if ent { st.entry_digits[i] } else { digs[i] };
                if !(i == 0 && d == 0 && !ent) { blit_big(fb, x, y, if is_sel { st.digit_roll[i] } else { 0 }, d, st); }
            } else {
                rect(api, x + 2, y + (hh >> 1), (sw - 4) as u8, 2, COLOR_FILL);
            }
            x += sw;
            i += 1;
        }
    }

    // Aspect-corrected 11x9 [A]/[B] badge drawn last so marquee never bleeds over left gutter
    let vtag = [b'A' + slot];
    pill_fill(api, 2, y0 + 3, 11, 9);
    if is_sel {
        api.draw_text(5, y0 + 10, &vtag, FONT_MUMATRIX, COLOR_CLEAR, ALIGN_LEFT);
    } else {
        rect(api, 3, y0 + 4, 9, 7, COLOR_CLEAR);
        txt(api, 6, y0 + 9, &vtag, ALIGN_LEFT);
    }
    if ent {
        txt(api, 2, ay, b"ENT", ALIGN_LEFT);
    } else if st.op_modes[slot as usize] != 0 {
        let mut mb = [b'M', 0, 0, 0];
        split3(st.mem_idx[slot as usize] + 1, &mut mb[1..4]);
        mb[1] += b'0'; mb[2] += b'0'; mb[3] += b'0';
        txt(api, 2, ay, &mb, ALIGN_LEFT);
    }

    // Align FM flush with top of big digits and 10Hz/100Hz tail flush with bottom (never colliding)
    let tail_y = (y + hh).min(y0 + 15);
    let fm_y = (y + 4).min(tail_y - 8);
    txt(api, 126, fm_y, nth_packed_slice(MOD_NAMES, ch.modulation), ALIGN_RIGHT);
    let tail = [b'0' + digs[6], b'0' + digs[7]];
    api.draw_text(126, tail_y, &tail, FONT_MUMATRIX, COLOR_FILL, ALIGN_RIGHT);

    let sq = [b'S', b'Q', b'0' + ch.squelch_level.min(9)];
    let right_lbl = if is_sel { nth_packed_slice(STEP_NAMES, st.step_idx[slot as usize]) } else { &sq };
    txt(api, 126, ay, right_lbl, ALIGN_RIGHT);
    1
}

krx_entry!(entry);
