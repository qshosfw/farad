//! P1 v2 Block 21 (`PAGE_MONO_HUD`): Flagship Mono VFO Cockpit — Header & Hero (`y = 8..43`).
//! Chains into `PAGE_MONO_BAR` for the dedicated S-Meter, rich bottom attributes & TX/RX frame.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB,
    KrxApiTable, KrxTextReq, Op, div_rem_10, div_rem_10_u16, krx_entry, nth_packed_slice,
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
fn tt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], align: i16) {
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
        if cx >= 2 && cx < 124 {
            let ucx = cx as usize;
            let raw = unsafe { (*p.add(off + c) as u32) | ((*p.add(off + w + c) as u32) << 8) };
            let sh_raw = (if neg { raw >> dy_u } else { raw << dy_u }) & gmask;
            let bits = sh_raw << base_sh;
            let hi = (bits >> 16) as u8;
            unsafe {
                *fb.add((p0 << 7) + ucx) |= bits as u8;
                *fb.add(((p0 + 1) << 7) + ucx) |= (bits >> 8) as u8;
                if hi != 0 && p0 + 2 < 8 {
                    *fb.add(((p0 + 2) << 7) + ucx) |= hi;
                }
            }
        }
        c += 1;
    }
}

fn entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 1;
    }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    api.clear();
    let slot = st.active_slot.min(2);
    let su = slot as usize;
    let is_mr = st.op_modes[su] != 0;
    let is_tx = st.radio.ptt_active != 0;
    let ent = st.entry_len > 0 && !is_mr;
    let ch_rx = st.channels[su].rx_frequency_hz;
    let ch_tx = st.channels[su].tx_frequency_hz;
    let ch_mod = st.channels[su].modulation;
    let hz = if is_tx && ch_tx >= MIN_FREQ_HZ { ch_tx } else { ch_rx };
    let disp_hz = hz.saturating_sub((st.cfg.lo_offset_khz as u32) * 1_000);

    let mut rem = 0u32;
    let m = api.udivmod_rem(disp_hz, 1_000_000, &mut rem) as u16;
    let mut r2 = 0u32;
    let k = api.udivmod_rem(rem, 1_000, &mut r2) as u16;
    let t = div_rem_10_u16(r2 as u16).0 as u8;
    let (t1, t0) = div_rem_10(t);
    let sb = unsafe { st.io_buf.as_mut_ptr().add(32) };
    unsafe {
        *sb = b'#';
        *sb.add(4) = b' ';
        *sb.add(8) = b'.';
        *sb.add(12) = b'0' + t1;
        *sb.add(13) = b'0' + t0;
    }
    split3(st.mem_idx[su] + 1, unsafe { sb.add(1) });
    split3(m, unsafe { sb.add(5) });
    split3(k, unsafe { sb.add(9) });

    // 1. Top Header Strip (y = 10..18): Dual-VFO badge + M001/VFO + Mod + Step (1 px air below RX border)
    let vtag = [b'A' + slot];
    rect(api, 3, 10, 11, 9, COLOR_FILL);
    api.clear_corners(3, 10, 11, 9);
    dtxt(api, 6, 17, &vtag, FONT_MUMATRIX | (COLOR_CLEAR << 3));
    let mr_ent = is_mr && st.entry_len > 0;
    let left_lbl: &[u8] = if ent {
        b"ENT"
    } else if mr_ent {
        unsafe {
            *sb = b'M';
            let mut k = 0usize;
            while k < 3 {
                *sb.add(1 + k) = if k < st.entry_len as usize { b'0' + st.entry_digits[k] } else { b'_' };
                k += 1;
            }
            core::slice::from_raw_parts(sb, 4)
        }
    } else if is_mr {
        unsafe {
            *sb = b'M';
            core::slice::from_raw_parts(sb, 4)
        }
    } else {
        b"VFO"
    };
    if mr_ent {
        rect(api, 16, 11, 20, 7, COLOR_FILL);
        dtxt(api, 17, 17, left_lbl, FONT_TOMTHUMB | (COLOR_CLEAR << 3));
    } else {
        tt(api, 17, 17, left_lbl, ALIGN_LEFT);
    }
    if is_mr && !ent && st.ch_icon_ok[su] != 0 {
        api.draw_bitmap_color(38, 10, 8, 8, &st.ch_icons[su], COLOR_FILL);
    }
    tt(api, 125, 17, nth_packed_slice(STEP_NAMES, st.step_idx[su]), ALIGN_RIGHT);
    tt(api, 98, 17, nth_packed_slice(MOD_NAMES, ch_mod), ALIGN_RIGHT);

    // 2. Hero Band (y = 19..43): Mono VFO delegates styled Name to PAGE_MEM_HUD (cmd=2)
    let dm = ch_disp(st.cfg.ch_display_mode);
    let slide = if st.cfg.anim_style != ANIM_NONE { (st.vfo_slide_q4 >> 4).min(4).max(-4) } else { 0 };
    let has_name = is_mr && !ent && st.channels[su].name[0] != 0;
    if has_name && dm == 1 {
        return chain_page(PAGE_MEM_HUD, 2, 0);
    }
    let show_top_nm = has_name && (dm == 2 || dm == 4);
    let fb = api.framebuffer_ptr();
    let sw = st.hero_w.max(10) as i16;
    let hh = st.hero_h.max(11) as i16;
    let y = if show_top_nm {
        29
    } else if has_name && dm == 3 {
        20
    } else {
        23 + ((15 - hh) >> 1)
    };
    let big_w = sw * 6 + 4;
    let total_w = big_w + 14;
    let mut x = ((128 - total_w) >> 1) + slide;
    let mut i = 0usize;
    while i < 6 {
        if i == 3 {
            rect(api, x + 1, y + hh - 2, 2, 2, COLOR_FILL);
            x += 4;
        }
        if !ent || i < st.entry_len as usize {
            let d = if ent { st.entry_digits[i] } else { unsafe { *sb.add(5 + i + usize::from(i >= 3)) - b'0' } };
            if !(i == 0 && d == 0 && !ent) {
                blit_big(fb, x, y, st.digit_roll[i], d, st);
            }
        } else {
            rect(api, x + 2, y + (hh >> 1), (sw - 4) as u8, 2, COLOR_FILL);
        }
        x += sw;
        i += 1;
    }
    dtxt(
        api,
        x + 2,
        y + hh,
        unsafe { core::slice::from_raw_parts(sb.add(12), 2) },
        FONT_MUMATRIX | (COLOR_FILL << 3) | ((ALIGN_LEFT as u8) << 4),
    );
    if has_name && dm >= 2 && dm <= 4 {
        chain_page(PAGE_MEM_HUD, 2, 0)
    } else {
        chain_page(PAGE_MONO_BAR, 0, 0)
    }
}

krx_entry!(entry);
