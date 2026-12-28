//! Block 1 (`page_sky`): High-Detail Avionics Polar Skyplot (32-step dome, phosphor sweep,
//! constellation-coded glyphs, and borderless Farad telemetry).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, COLOR_LIGHT_GRAY, FONT_TOMTHUMB, KrxApiTable,
    krx_entry,
};
use shared::*;

/// Quarter-wave sine table for 32-step compass/skyplot (`0..=8` → `0°..=90°`, scaled by 127).
const SIN_Q: [u8; 9] = [0, 25, 49, 71, 90, 106, 117, 125, 127];

const CX: i16 = 33;
const CY: i16 = 34;
const RY: i16 = 21;

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], a: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, COLOR_FILL, a);
}

#[inline(never)]
fn line(api: &KrxApiTable, x0: i16, y0: i16, x1: i16, y1: i16, c: u8) {
    api.draw_line(x0, y0, x1, y1, c);
}

#[inline(never)]
fn frect(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, c: u8) {
    api.fill_rect(x, y, w, h, c);
}

#[inline(never)]
fn sin32(s: usize) -> i32 {
    let mut q = s & 31;
    let neg = q >= 16;
    if neg {
        q -= 16;
    }
    if q > 8 {
        q = 16 - q;
    }
    let v = unsafe { *SIN_Q.get_unchecked(q) as i32 };
    if neg { -v } else { v }
}

#[inline(never)]
fn pt(sec32: usize, r: i32) -> (i16, i16) {
    let rx = r + (r >> 2);
    (
        CX + ((sin32(sec32) * rx) >> 7) as i16,
        CY - ((sin32(sec32 + 8) * r) >> 7) as i16,
    )
}

#[inline(never)]
fn draw_sat_glyph(api: &KrxApiTable, sx: i16, sy: i16, prn: u8, snr: u8) {
    if snr < 25 {
        api.draw_rect(sx - 1, sy - 1, 3, 3, COLOR_FILL);
    } else if prn <= 32 {
        // GPS locked: solid 3x3 square (with vertical halo pips when strong >= 38 dB)
        frect(api, sx - 1, sy - 1, 3, 3, COLOR_FILL);
        if snr >= 38 {
            frect(api, sx, sy - 2, 1, 5, COLOR_FILL);
        }
    } else if prn <= 51 {
        // SBAS (WAAS/EGNOS): 5x5 target box + center dot
        api.draw_rect(sx - 2, sy - 2, 5, 5, COLOR_FILL);
        frect(api, sx, sy, 1, 1, COLOR_FILL);
    } else {
        // BeiDou (>=140): 5x5 filled diamond; GLONASS/Galileo: 5x5 crosshair reticle
        frect(api, sx - 2, sy, 5, 1, COLOR_FILL);
        frect(api, sx, sy - 2, 1, 5, COLOR_FILL);
        if prn >= 140 {
            frect(api, sx - 1, sy - 1, 3, 3, COLOR_FILL);
        }
    }
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };

    // 1. Ultra-smooth 32-step horizon ring + 45° elevation dotted ring + 8-point bezel ticks
    let mut i = 0usize;
    while i < 32 {
        let a = pt(i, RY as i32);
        let b = pt(i + 1, RY as i32);
        line(api, a.0, a.1, b.0, b.1, COLOR_FILL);
        if (i & 1) == 0 {
            let m = pt(i, (RY >> 1) as i32);
            frect(api, m.0, m.1, 1, 1, COLOR_FILL);
        }
        if (i & 3) == 0 {
            let tlen = if (i & 7) == 0 { 3 } else { 2 };
            let t = pt(i, RY as i32 - tlen);
            line(api, a.0, a.1, t.0, t.1, COLOR_FILL);
        }
        i += 1;
    }

    // 2. Subtle dithered N-S / E-W zenith axes + zenith center pip
    line(api, CX - 10, CY, CX + 10, CY, COLOR_LIGHT_GRAY);
    line(api, CX, CY - 8, CX, CY + 8, COLOR_LIGHT_GRAY);
    frect(api, CX, CY, 1, 1, COLOR_FILL);

    // 3. Dual-ray animated phosphor radar sweep (leading solid/gray ray + trailing phosphor ray)
    let sw = (st.anim_phase >> 1) as usize;
    let (s0x, s0y) = pt(sw, RY as i32 - 2);
    let (s1x, s1y) = pt(sw.wrapping_sub(1), RY as i32 - 3);
    line(api, CX, CY, s0x, s0y, COLOR_LIGHT_GRAY);
    line(api, CX, CY, s1x, s1y, COLOR_LIGHT_GRAY);

    // 4. Crisp cardinal North badge top-left (properly Y-centered in 8px pill) + E/W rim markers
    frect(api, 2, 10, 7, 8, COLOR_FILL);
    api.clear_corners(2, 10, 7, 8);
    api.draw_text(4, 16, b"N", FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
    txt(api, 61, 36, b"E", ALIGN_LEFT);
    txt(api, 1, 36, b"W", ALIGN_LEFT);

    // 5. Plot up to 12 satellites at 32-step azimuth & exact elevation
    let cnt = (st.sky_cnt as usize).min(12);
    let mut i = 0usize;
    while i < cnt {
        let sat = unsafe { *st.sky.get_unchecked(i) };
        if sat.prn != 0 {
            let r_y = udiv(api, (90 - sat.elev_deg.min(90) as u32) * (RY as u32), 90) as i32;
            let sec = udiv(api, (sat.azim_2deg as u32) * 32 + 90, 180) as usize;
            let (sx, sy) = pt(sec, r_y);
            draw_sat_glyph(api, sx, sy, sat.prn, sat.snr_db);
        }
        i += 1;
    }

    // 6. Borderless Farad right column: hero Lock pill + Peak + HDOP + Constellations + Legend
    let mut p = put_str(&mut st.fmt_buf, 0, b"Lock ");
    p = put_u32(api, &mut st.fmt_buf, p, st.fix.sats as u32, 2);
    p = put_b(&mut st.fmt_buf, p, b'/');
    p = put_u32(api, &mut st.fmt_buf, p, cnt as u32, 2);
    frect(api, 68, 11, 58, 8, COLOR_FILL);
    api.clear_corners(68, 11, 58, 8);
    api.draw_text(
        123,
        17,
        fmt_slice(&st.fmt_buf, p),
        FONT_TOMTHUMB,
        COLOR_CLEAR,
        ALIGN_RIGHT,
    );

    let mut p = put_str(&mut st.fmt_buf, 0, b"Peak ");
    p = put_u32(api, &mut st.fmt_buf, p, st.fix.peak_cn0_db as u32, 2);
    p = put_str(&mut st.fmt_buf, p, b"dB");
    txt(api, 124, 28, fmt_slice(&st.fmt_buf, p), ALIGN_RIGHT);

    let hi = udiv(api, st.fix.hdop_e2 as u32, 100);
    let mut p = put_str(&mut st.fmt_buf, 0, b"HDOP ");
    p = put_u32(api, &mut st.fmt_buf, p, hi, 1);
    p = put_b(&mut st.fmt_buf, p, b'.');
    p = put_u32(
        api,
        &mut st.fmt_buf,
        p,
        udiv(api, st.fix.hdop_e2 as u32 - hi * 100, 10),
        1,
    );
    txt(api, 124, 37, fmt_slice(&st.fmt_buf, p), ALIGN_RIGHT);

    const LABS: [u8; 4] = *b"GBRS";
    const IDXS: [u8; 4] = [0, 1, 2, 5];
    let mut p = 0usize;
    let mut ci = 0usize;
    while ci < 4 {
        if ci > 0 {
            p = put_b(&mut st.fmt_buf, p, b' ');
        }
        p = put_b(&mut st.fmt_buf, p, unsafe { *LABS.get_unchecked(ci) });
        let ti = unsafe { *IDXS.get_unchecked(ci) as usize };
        p = put_u32(
            api,
            &mut st.fmt_buf,
            p,
            unsafe { *st.sats.tracked.get_unchecked(ti) } as u32,
            1,
        );
        ci += 1;
    }
    txt(api, 124, 46, fmt_slice(&st.fmt_buf, p), ALIGN_RIGHT);

    // Compact glyph key at bottom-right (G=square, B=diamond, R=cross, S=target)
    const SAMPLE_PRNS: [u8; 4] = [1, 141, 72, 36];
    let mut li = 0usize;
    while li < 4 {
        let lx = 70 + (li as i16) * 14;
        draw_sat_glyph(api, lx, 53, unsafe { *SAMPLE_PRNS.get_unchecked(li) }, 30);
        let ch = [unsafe { *LABS.get_unchecked(li) }];
        txt(api, lx + 4, 55, &ch, ALIGN_LEFT);
        li += 1;
    }
    1
}

krx_entry!(page_entry);
