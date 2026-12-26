//! P1 v2 Block 3 (`PAGE_TXPA`): 7-Band x 3-Power x 3-Point TX PA Bias Curve & Safety Clamp.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB,
    KrxApiTable, krx_entry, nth_packed_slice,
};
use shared::*;

const BAND_NAMES: &[u8] = b"50-76M\0108-137M\0137-174M\0174-350M\0350-400M\0400-470M\0470-600M\0";
const PWR_NAMES: &[u8] = b"LOW\0MID\0HIGH\0";
const PT_NAMES: &[u8] = b"Low\0Mid\0High\0";

#[inline(always)]
fn pa_offset(band: u8, pwr: u8, pt: u8) -> usize {
    0x0D0 + (band.min(6) as usize) * 16 + (pwr.min(2) as usize) * 3 + (pt.min(2) as usize)
}

fn render(api: &KrxApiTable, st: &mut CalibState) {
    let band = st.band_idx.min(6);
    let pwr = st.pwr_idx.min(2);
    let sel = st.sub_sel.min(2);

    // Top bar: Exact band frequency span + Power tier + Safety ceiling
    let bname = nth_packed_slice(BAND_NAMES, band);
    api.draw_text(4, 16, bname, FONT_MUMATRIX, COLOR_FILL, ALIGN_LEFT);

    let mut pr = copy_bytes(&mut st.fmt_buf, 0, nth_packed_slice(PWR_NAMES, pwr));
    pr = copy_bytes(&mut st.fmt_buf, pr, b" ");
    let vc = udiv32(api, st.batt_mv as u32, 100) as u16;
    pr = push_u16_dec(&mut st.fmt_buf, pr, vc / 10, 1);
    set_byte(&mut st.fmt_buf, pr, b'.');
    pr = push_u16_dec(&mut st.fmt_buf, pr + 1, vc % 10, 1);
    set_byte(&mut st.fmt_buf, pr, b'V');
    api.draw_text(124, 16, subslice(&st.fmt_buf, 0, pr + 1), FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);

    // Graphical 3-point vertical bar chart (Lo / Mid / Hi freq across band)
    let mut i = 0u8;
    while i < 3 {
        let v = byte_at(&st.raw, pa_offset(band, pwr, i));
        let bx = 10 + (i as i16) * 38;
        let is_sel = i == sel;

        // Column value above bar
        let n = push_u16_dec(&mut st.fmt_buf, 0, v as u16, 1);
        let cx = bx + 16;
        if is_sel && st.editing != 0 {
            api.fill_rect(bx, 18, 32, 8, COLOR_FILL);
            api.draw_text(cx, 24, subslice(&st.fmt_buf, 0, n), FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_CENTER);
        } else {
            api.draw_text(cx, 24, subslice(&st.fmt_buf, 0, n), FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
        }

        // Bar frame (height 18 px, scaled to SAFE_PA_MAX = 175)
        let bh = udiv32(api, (v.min(SAFE_PA_MAX) as u32) * 16, SAFE_PA_MAX as u32) as u8;
        api.draw_rect(bx + 6, 27, 20, 18, COLOR_FILL);
        if bh > 0 {
            api.fill_rect(bx + 7, 44 - (bh as i16), 18, bh, COLOR_FILL);
        }

        // Bottom point label: full inverted pill when selected, outlined pill while editing value
        let lbl = nth_packed_slice(PT_NAMES, i);
        if is_sel && st.editing == 0 {
            api.fill_rect(bx + 2, 46, 28, 8, COLOR_FILL);
            api.draw_text(cx, 52, lbl, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_CENTER);
        } else {
            if is_sel {
                api.draw_rect(bx + 2, 46, 28, 8, COLOR_FILL);
            }
            api.draw_text(cx, 52, lbl, FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
        }
        i += 1;
    }

    draw_key_badge(api, 2, 56, b"*", b"Pwr");
    draw_key_badge(api, 40, 56, b"#", b"Fit");
    draw_key_badge_right(api, 126, 56, b"M", if st.editing != 0 { b"Done" } else { b"Edit" });
}

/// Auto-smooth & enforce physical monotonicity (`LOW <= MID <= HIGH <= SAFE_PA_MAX`)
/// and linear Mid-frequency interpolation across the active band.
fn auto_fit_band(api: &KrxApiTable, st: &mut CalibState) {
    let band = st.band_idx.min(6);
    let mut p = 0u8;
    while p < 3 {
        let lo = byte_at(&st.raw, pa_offset(band, p, 0)).clamp(1, SAFE_PA_MAX);
        let hi = byte_at(&st.raw, pa_offset(band, p, 2)).clamp(1, SAFE_PA_MAX);
        let mid = (((lo as u16) + (hi as u16) + 1) >> 1) as u8;
        set_byte(&mut st.raw, pa_offset(band, p, 0), lo);
        set_byte(&mut st.raw, pa_offset(band, p, 1), mid);
        set_byte(&mut st.raw, pa_offset(band, p, 2), hi);
        p += 1;
    }
    let mut pt = 0u8;
    while pt < 3 {
        let l = byte_at(&st.raw, pa_offset(band, 0, pt));
        let m = byte_at(&st.raw, pa_offset(band, 1, pt)).max(l).min(SAFE_PA_MAX);
        let h = byte_at(&st.raw, pa_offset(band, 2, pt)).max(m).min(SAFE_PA_MAX);
        set_byte(&mut st.raw, pa_offset(band, 1, pt), m);
        set_byte(&mut st.raw, pa_offset(band, 2, pt), h);
        pt += 1;
    }
    st.dirty_fac = 1;
    api.show_toast(b"PA Curve Fitted", 1000);
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut CalibState) };
    if cmd == 1 {
        let off = pa_offset(st.band_idx, st.pwr_idx, st.sub_sel);
        let cur = byte_at(&st.raw, off) as i16;
        let next = clamp_i16(cur + st.adj_dir as i16, 1, SAFE_PA_MAX as i16) as u8;
        set_byte(&mut st.raw, off, next);
        st.dirty_fac = 1;
    } else if cmd == 2 {
        auto_fit_band(api, st);
    } else {
        render(api, st);
    }
    0
}

krx_entry!(page_entry);
