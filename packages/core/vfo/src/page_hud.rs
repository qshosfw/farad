//! P1 v2 Block 0 (`PAGE_HUD`): Unified Dual-VFO Half Renderer (`cmd == 0`: Top VFO A `y=8..31`,
//! `cmd == 1`: Bottom VFO B `y=40..63`). A always stays on top, B always stays on bottom —
//! active focus moves dynamically in-place with zero swapping and zero code duplication!
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB,
    KrxApiTable, div_rem_10, div_rem_10_u16, krx_entry, nth_packed_slice,
};
use shared::*;

const TAGS: &[u8] = b"CT\0DN\0DI\0T\0+\0-\0F+\0ENT\0";
// Crisp 5x5 micro-icons (ST7565 native column-major, bit 0 = top row, bit 4 = bottom row):
// 0..2: Power (LOW/MID/HIGH 3-bar), 3: Padlock (TX Inhibit), 4: Key (SCR), 5: Wave (CMP), 6: Shield (BCLO), 7: Reverse
const MICRO_ICONS: [[u8; 5]; 8] = [
    [0x18, 0x00, 0x10, 0x00, 0x10], // 0: LOW  (1 bar)
    [0x18, 0x00, 0x1C, 0x00, 0x10], // 1: MID  (2 bars)
    [0x18, 0x00, 0x1C, 0x00, 0x1F], // 2: HIGH (3 bars)
    [0x1C, 0x1F, 0x15, 0x1F, 0x1C], // 3: Padlock (TX Inhibit)
    [0x06, 0x09, 0x06, 0x04, 0x1C], // 4: Key (Scrambler)
    [0x04, 0x0A, 0x15, 0x0A, 0x15], // 5: Wave (Compander)
    [0x07, 0x0D, 0x15, 0x0D, 0x07], // 6: Shield (Busy Lock)
    [0x0A, 0x0A, 0x1F, 0x0A, 0x0A], // 7: Swap Arrows (Reverse)
];

#[inline(never)]
fn blit_ico5(fb: *mut u8, tx: &mut i16, y: i16, id: u8) {
    if fb.is_null() || *tx > 94 { return; }
    let cols = &MICRO_ICONS[(id & 7) as usize];
    let base = (((y as usize) >> 3) << 7) + (*tx as usize);
    let mut c = 0usize;
    while c < 5 {
        unsafe { *fb.add(base + c) |= cols[c] << 1; }
        c += 1;
    }
    *tx += 8;
}

#[inline(never)]
fn nth(tbl: &'static [u8], i: u8) -> &'static [u8] {
    nth_packed_slice(tbl, i)
}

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
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], align: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, COLOR_FILL, align);
}

#[inline(never)]
fn tag(api: &KrxApiTable, tx: &mut i16, ty: i16, s: &[u8]) {
    if *tx <= 96 {
        txt(api, *tx, ty, s, ALIGN_LEFT);
        *tx += (s.len() as i16) * 4 + 5;
    }
}

#[inline(never)]
fn tag_i(api: &KrxApiTable, tx: &mut i16, ty: i16, i: u8) {
    tag(api, tx, ty, nth(TAGS, i));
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
    let clip = 0xFFFFu32 << base_sh;
    let sh = base_sh + (dy as u32);
    let mut c = 0usize;
    while c < w {
        let cx = (x + c as i16) as usize;
        let raw = unsafe { (*p.add(off + c) as u32) | ((*p.add(off + w + c) as u32) << 8) };
        let bits = (raw << sh) & clip;
        unsafe {
            *fb.add((p0 << 7) + cx) |= bits as u8;
            *fb.add(((p0 + 1) << 7) + cx) |= (bits >> 8) as u8;
            *fb.add(((p0 + 2) << 7) + cx) |= (bits >> 16) as u8;
        }
        c += 1;
    }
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

    // Aspect-corrected 11x9 [A]/[B] badge: Filled when selected, Outlined when unselected!
    let vtag = [b'A' + slot];
    pill_fill(api, 2, y0 + 3, 11, 9);
    if is_sel {
        api.draw_text(5, y0 + 10, &vtag, FONT_MUMATRIX, COLOR_CLEAR, ALIGN_LEFT);
    } else {
        rect(api, 3, y0 + 4, 9, 7, COLOR_CLEAR);
        txt(api, 6, y0 + 9, &vtag, ALIGN_LEFT);
    }

    let ent = is_sel && st.entry_len > 0 && st.op_modes[slot as usize] == 0;
    if is_sel && st.f_mod != 0 {
        pill_fill(api, 2, y0 + 15, 11, 7);
        api.draw_text(7, y0 + 20, nth(TAGS, 6), FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_CENTER);
    } else if ent {
        txt(api, 2, ay, nth(TAGS, 7), ALIGN_LEFT);
    } else if st.op_modes[slot as usize] != 0 {
        let mut mb = [b'M', 0, 0, 0];
        split3(st.mem_idx[slot as usize] + 1, &mut mb[1..4]);
        mb[1] += b'0'; mb[2] += b'0'; mb[3] += b'0';
        txt(api, 2, ay, &mb, ALIGN_LEFT);
    }

    let mut digs = [0u8; 8];
    split_freq(api, hz, &mut digs);
    let sw = st.hero_w.max(10) as i16;
    let hh = st.hero_h.max(11) as i16;
    let y = y0 + 1 + ((16 - hh) >> 1);
    let slide = if is_sel && st.cfg.anim_style != ANIM_NONE { st.vfo_slide_q4 >> 4 } else { 0 };
    let mut x = 112 - (sw * 6 + 4) + slide;
    let mut i = 0usize;
    while i < 6 {
        if i == 3 { rect(api, x + 1, y + hh - 4, 2, 2, COLOR_FILL); x += 4; }
        if !ent || i < st.entry_len as usize {
            let d = if ent { st.entry_digits[i] } else { digs[i] };
            if !(i == 0 && d == 0 && !ent) { blit_big(fb, x, y, if is_sel { st.digit_roll[i] } else { 0 }, d, st); }
        } else {
            rect(api, x + 2, y + (hh >> 1), (sw - 4) as u8, 2, COLOR_FILL);
        }
        x += sw;
        i += 1;
    }

    // Align FM to top of big digits and 10Hz/100Hz tail flush with bottom of big digits
    txt(api, 126, y + 5, nth(MOD_NAMES, ch.modulation), ALIGN_RIGHT);
    let tail = [b'0' + digs[6], b'0' + digs[7]];
    api.draw_text(126, y + hh - 1, &tail, FONT_MUMATRIX, COLOR_FILL, ALIGN_RIGHT);

    let mut tx = 26i16;
    let iy = ay - 4;
    let pi = if ch.power_mw >= 4000 { 2 } else if ch.power_mw >= 1500 { 1 } else { 0 };
    blit_ico5(fb, &mut tx, iy, pi);
    tag(api, &mut tx, ay, nth(BW_NAMES, u8::from((ch.flags & CH_FLAG_WIDE) == 0)));
    let sub = if ch.rx_subaudible != 0 { ch.rx_subaudible } else { ch.tx_subaudible };
    if sub != 0 {
        let ti = if (sub & SUBAUDIBLE_DCS_FLAG) == 0 { 0 } else if (sub & SUBAUDIBLE_DCS_INV_FLAG) != 0 { 2 } else { 1 };
        tag_i(api, &mut tx, ay, ti);
    }
    if (ch.flags & CH_FLAG_REVERSE) != 0 { blit_ico5(fb, &mut tx, iy, 7); }
    else if (ch.flags & CH_FLAG_TALKAROUND) != 0 { tag_i(api, &mut tx, ay, 3); }
    else if ch.tx_frequency_hz != 0 && ch.tx_frequency_hz != ch.rx_frequency_hz {
        tag_i(api, &mut tx, ay, if ch.tx_frequency_hz > ch.rx_frequency_hz { 4 } else { 5 });
    }
    if ch.scram_mode != 0 { blit_ico5(fb, &mut tx, iy, 4); }
    if ch.compand != 0 { blit_ico5(fb, &mut tx, iy, 5); }
    if (ch.flags & CH_FLAG_TX_INHIBIT) != 0 { blit_ico5(fb, &mut tx, iy, 3); }
    else if (ch.flags & CH_FLAG_BCLO) != 0 { blit_ico5(fb, &mut tx, iy, 6); }

    let sq = [b'S', b'Q', b'0' + ch.squelch_level.min(9)];
    let right_lbl = if is_sel { nth(STEP_NAMES, st.step_idx[slot as usize]) } else { &sq };
    txt(api, 126, ay, right_lbl, ALIGN_RIGHT);
    1
}

krx_entry!(entry);
