//! P1 v2 Block 1 (`PAGE_ALT_HUD`): Flagship Alternate VFO Layouts
//! (`Triple VFO A/B/C` matching Dual-VFO visual grammar, `Split Scope`, `DX Cockpit`).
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
fn rbox(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8) {
    api.draw_rect(x, y, w, h, COLOR_FILL);
    api.clear_corners(x, y, w, h);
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
fn tt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], align: i16) {
    dtxt(api, x, y, s, FONT_TOMTHUMB | (COLOR_FILL << 3) | ((align as u8) << 4));
}

#[inline(never)]
fn d3_into(v: u16, out: *mut u8) {
    let (q, r) = div_rem_10_u16(v);
    let (a, b) = div_rem_10(q as u8);
    unsafe {
        *out = b'0' + a;
        *out.add(1) = b'0' + b;
        *out.add(2) = b'0' + r;
    }
}

#[inline(never)]
fn fmt_freq(api: &KrxApiTable, hz: u32, out: *mut u8) -> usize {
    let mut rem = 0u32;
    let m = api.udivmod_rem(hz, 1_000_000, &mut rem) as u16;
    let mut r2 = 0u32;
    let k = api.udivmod_rem(rem, 1_000, &mut r2) as u16;
    d3_into(m, out);
    unsafe { *out.add(3) = b'.'; }
    d3_into(k, unsafe { out.add(4) });
    d3_into(r2 as u16, unsafe { out.add(7) });
    usize::from(unsafe { *out } == b'0')
}

#[inline(never)]
fn draw_aligned_name(
    api: &KrxApiTable,
    st: &mut VfoState,
    x0: i16,
    y: i16,
    w_max: i16,
    slot: usize,
    font: u8,
) {
    let rp = st.channels[slot].name.as_ptr();
    let mut n = 0usize;
    while n < 16 && unsafe { *rp.add(n) } != 0 {
        n += 1;
    }
    let req = unsafe { &mut *(st.io_buf.as_mut_ptr() as *mut KrxTextReq) };
    req.text = rp;
    req.x = x0;
    req.y = y;
    req.len = n as u16;
    req.arg = 0;
    req.font = font;
    req.color = COLOR_FILL;
    req.flags = KRX_TEXT_MEASURE;
    req._pad = 0;
    let free = w_max - call_text(api, req);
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
        let half = free >> 1;
        let p = half.min(4);
        draw_x = x0 + match al {
            CH_ALIGN_CENTER => half,
            CH_ALIGN_RIGHT => free - p,
            _ => p,
        };
    }
    req.x = draw_x;
    req.arg = (x0 + w_max) - draw_x;
    req.flags = KRX_TEXT_CLIP;
    let _ = call_text(api, req);
}

#[inline(never)]
fn capsule_bar(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, fill: u8) {
    rbox(api, x, y, w, h);
    let fw = fill.min(w - 2);
    if fw > 0 {
        rect(api, x + 1, y + 1, fw, h - 2, COLOR_FILL);
    }
}

#[inline(never)]
fn draw_triple_row(api: &KrxApiTable, st: &mut VfoState, slot: u8, ry: i16, is_act: bool) {
    let su = slot.min(2) as usize;
    let is_mr = st.op_modes[su] != 0;
    let dm = ch_disp(st.cfg.ch_display_mode);
    let al = ch_align(st.cfg.ch_display_mode);
    let show_nm = is_mr && (dm == 1 || dm == 2 || dm == 4) && st.channels[su].name[0] != 0;
    let tfont = FONT_MUMATRIX;
    let fp = unsafe { st.io_buf.as_mut_ptr().add(32) };
    let foff = fmt_freq(api, st.channels[su].rx_frequency_hz, fp);

    // Dual-VFO style center hero (aligned name or frequency) + optional left 8x8 channel icon
    let has_ico = is_mr && st.ch_icon_ok[su] != 0;
    if show_nm {
        draw_aligned_name(api, st, if has_ico { 26 } else { 16 }, ry + 8, if has_ico { 84 } else { 94 }, su, tfont);
        rect(api, 111, ry, 17, 10, COLOR_CLEAR);
    } else {
        dtxt(
            api,
            95,
            ry + 8,
            unsafe { core::slice::from_raw_parts(fp.add(foff), 7 - foff) },
            FONT_MUMATRIX | (COLOR_FILL << 3) | ((ALIGN_RIGHT as u8) << 4),
        );
        tt(api, 105, ry + 8, unsafe { core::slice::from_raw_parts(fp.add(7), 2) }, ALIGN_RIGHT);
    }

    // Left gutter: Dual-VFO [A]/[B]/[C] rounded badge + optional 8x8 .icn icon + M001/VFO micro-tag
    rect(api, 0, ry, if has_ico { 25 } else { 16 }, 10, COLOR_CLEAR);
    if has_ico {
        api.draw_bitmap_color(16, ry + 2, 8, 8, &st.ch_icons[su], COLOR_FILL);
    }
    let tag = [b'A' + slot.min(2)];
    rect(api, 3, ry + 2, 11, 7, COLOR_FILL);
    api.clear_corners(3, ry + 2, 11, 7);
    if is_act {
        dtxt(api, 6, ry + 7, &tag, FONT_TOMTHUMB | (COLOR_CLEAR << 3));
    } else {
        rect(api, 4, ry + 3, 9, 5, COLOR_CLEAR);
        tt(api, 7, ry + 7, &tag, ALIGN_LEFT);
    }
    let mp = unsafe { st.io_buf.as_mut_ptr().add(48) };
    let left_lbl: &[u8] = if is_mr {
        unsafe { *mp = b'M'; }
        d3_into(st.mem_idx[su] + 1, unsafe { mp.add(1) });
        unsafe { core::slice::from_raw_parts(mp, 4) }
    } else {
        b"VFO"
    };
    tt(api, 3, ry + 15, left_lbl, ALIGN_LEFT);

    // Right gutter: Modulation + Step (active) / SQ (inactive) or live S/MIC bar
    tt(api, 125, ry + 7, nth_packed_slice(MOD_NAMES, st.channels[su].modulation), ALIGN_RIGHT);
    let rx_live = st.radio.squelch_open != 0 || (st.radio._reserved & 1) != 0;
    let is_tx = st.radio.ptt_active != 0;
    if is_act && (rx_live || is_tx) {
        let seg = if is_tx { (st.mic_q4 >> 4) as u8 } else { (st.s_bar_q4 >> 4) as u8 };
        capsule_bar(api, 74, ry + 11, 51, 5, seg.min(12) * 4);
        rbox(api, 0, ry, 128, 18);
        return;
    }
    let sq = [b'S', b'Q', b'0' + st.channels[su].squelch_level.min(9)];
    let rlbl = if is_act { nth_packed_slice(STEP_NAMES, st.step_idx[su]) } else { &sq };
    tt(api, 125, ry + 15, rlbl, ALIGN_RIGHT);

    // Sub-line (y = ry + 15): Aligned Frequency, Name (Frq+Name), or Attributes
    if show_nm && (dm == 2 || dm == 4) {
        let (sx, s_al) = if al == CH_ALIGN_CENTER {
            (64, ALIGN_CENTER)
        } else if al == CH_ALIGN_RIGHT {
            (98, ALIGN_RIGHT)
        } else {
            (26, ALIGN_LEFT)
        };
        tt(api, sx, ry + 15, unsafe { core::slice::from_raw_parts(fp.add(foff), 9 - foff) }, s_al);
    } else if is_mr && dm == 3 && st.channels[su].name[0] != 0 {
        draw_aligned_name(api, st, 22, ry + 15, 78, su, FONT_TOMTHUMB);
    } else {
        let ch = &st.channels[su];
        let p = if (ch.flags & CH_FLAG_TX_INHIBIT) != 0 {
            b'X'
        } else if ch.power_mw >= 4000 {
            b'H'
        } else if ch.power_mw >= 1500 {
            b'M'
        } else {
            b'L'
        };
        let bw = nth_packed_slice(BW_NAMES, ch_bw_tier(ch));
        let ab = [
            p,
            b' ',
            bw[0],
            b' ',
            if ch.tx_subaudible != 0 || ch.rx_subaudible != 0 { b'C' } else { b' ' },
            if ch.scram_mode != 0 { b'S' } else { b' ' },
        ];
        tt(api, 24, ry + 15, &ab, ALIGN_LEFT);
    }
}

fn entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 1;
    }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    api.clear();
    let act = st.active_slot.min(2);
    let mut s = 0u8;
    while s < 3 {
        let ry = 8 + (s as i16) * 19;
        draw_triple_row(api, st, s, ry, s == act);
        if s < 2 {
            let mut dx = 2i16;
            while dx <= 125 {
                rect(api, dx, ry + 18, 1, 1, COLOR_FILL);
                dx += 2;
            }
        }
        s += 1;
    }
    1
}

krx_entry!(entry);
