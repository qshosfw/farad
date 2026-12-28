//! Block 3 (`page_compass`): Precision HSI / Watch-Grade Compass Rose & Waypoint Bug.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, COLOR_LIGHT_GRAY, FONT_TOMTHUMB, KrxApiTable,
    krx_entry,
};
use shared::*;

/// Quarter-wave sine table for 32-step compass bezel (`0..=8` → `0°..=90°`, scaled by 127).
const SIN_Q: [u8; 9] = [0, 25, 49, 71, 90, 106, 117, 125, 127];

const CX: i16 = 32;
const CY: i16 = 32;
const RY: i16 = 19;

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

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };

    // 1. 32-step precision bezel with 3-tier graduated ticks (cardinal 3px, intercardinal 2px, minor 1px)
    let mut i = 0usize;
    while i < 32 {
        let a = pt(i, RY as i32);
        let b = pt(i + 1, RY as i32);
        line(api, a.0, a.1, b.0, b.1, COLOR_FILL);
        if (i & 1) == 0 {
            let tlen = if (i & 7) == 0 {
                3
            } else if (i & 3) == 0 {
                2
            } else {
                1
            };
            let t = pt(i, RY as i32 - tlen);
            line(
                api,
                a.0,
                a.1,
                t.0,
                t.1,
                if tlen > 1 {
                    COLOR_FILL
                } else {
                    COLOR_LIGHT_GRAY
                },
            );
        }
        i += 1;
    }

    // 2. Inverted North lubber badge top-left + subtle inner rose & E/W cardinal markers
    frect(api, 2, 10, 7, 7, COLOR_FILL);
    api.clear_corners(2, 10, 7, 7);
    api.draw_text(4, 16, b"N", FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
    txt(api, 59, 34, b"E", ALIGN_LEFT);
    txt(api, 2, 34, b"W", ALIGN_LEFT);
    // Subtle 4-point inner star reticle
    line(api, CX - 6, CY, CX + 6, CY, COLOR_LIGHT_GRAY);
    line(api, CX, CY - 5, CX, CY + 5, COLOR_LIGHT_GRAY);

    // 3. Waypoint distance & 16-sector bearing computation
    if st.wp_valid != 0 && st.fix.valid != 0 {
        let dy = (st.wp_lat_e7 - st.fix.lat_e7).unsigned_abs() >> 7;
        let dx = (st.wp_lon_e7 - st.fix.lon_e7).unsigned_abs() >> 7;
        st.wp_dist_m = dx.max(dy) + (dx.min(dy) >> 1);
        let mut s = if dx * 3 < dy {
            0u8
        } else if dx > dy * 3 {
            4
        } else {
            2
        };
        if st.wp_lat_e7 < st.fix.lat_e7 {
            s = 8 - s;
        }
        if st.wp_lon_e7 < st.fix.lon_e7 {
            s = (16 - s) & 15;
        }
        st.wp_brg_sec = s;
    }

    let (ptr32, brg_deg) = if st.wp_valid != 0 {
        let s = (st.wp_brg_sec & 15) as usize;
        (s << 1, (s as u32) * 22 + ((s as u32) >> 1))
    } else {
        let d = udiv(api, st.fix.course_cdeg as u32, 100);
        ((udiv(api, d * 8 + 45, 90) & 31) as usize, d)
    };

    // 4. Aviation HSI split-tone needle: bold spearhead + dithered counterweight tail + jewel hub
    let (tx, ty) = pt(ptr32, RY as i32 - 2);
    let (lw, ly) = pt(ptr32 + 26, 6);
    let (rw, ry) = pt(ptr32 + 6, 6);
    let (bx, by) = pt(ptr32 + 16, 9);
    line(api, CX, CY, bx, by, COLOR_LIGHT_GRAY);
    line(api, lw, ly, tx, ty, COLOR_FILL);
    line(api, rw, ry, tx, ty, COLOR_FILL);
    line(api, lw, ly, rw, ry, COLOR_FILL);
    line(api, CX, CY, tx, ty, COLOR_FILL);
    frect(api, CX - 1, CY - 2, 3, 5, COLOR_FILL);
    frect(api, CX - 2, CY - 1, 5, 3, COLOR_FILL);
    frect(api, CX, CY, 1, 1, COLOR_CLEAR);

    // 5. Borderless right column: hero pill with live degree + 8-point cardinal ("058d NE")
    const CARDS: [u8; 16] = *b"N NEE SES SWW NW";
    let c8 = (((ptr32 + 2) >> 2) & 7) << 1;
    let mut p = put_u32(api, &mut st.fmt_buf, 0, brg_deg, 3);
    p = put_str(&mut st.fmt_buf, p, b"d ");
    p = put_b(&mut st.fmt_buf, p, unsafe { *CARDS.get_unchecked(c8) });
    p = put_b(&mut st.fmt_buf, p, unsafe { *CARDS.get_unchecked(c8 + 1) });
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

    let mut p = put_str(&mut st.fmt_buf, 0, b"Spd ");
    p = put_u32(
        api,
        &mut st.fmt_buf,
        p,
        udiv(api, (st.fix.speed_cms as u32) * 36, 1000),
        1,
    );
    p = put_str(&mut st.fmt_buf, p, b"k/h");
    txt(api, 124, 28, fmt_slice(&st.fmt_buf, p), ALIGN_RIGHT);

    let mut p = put_str(&mut st.fmt_buf, 0, b"Alt ");
    p = put_u32(
        api,
        &mut st.fmt_buf,
        p,
        udiv(api, st.fix.alt_dm.unsigned_abs(), 10),
        1,
    );
    p = put_b(&mut st.fmt_buf, p, b'm');
    txt(api, 124, 37, fmt_slice(&st.fmt_buf, p), ALIGN_RIGHT);

    let mut p = put_str(&mut st.fmt_buf, 0, b"WP ");
    if st.wp_valid != 0 {
        p = put_u32(api, &mut st.fmt_buf, p, st.wp_dist_m, 1);
        p = put_b(&mut st.fmt_buf, p, b'm');
    } else {
        p = put_str(&mut st.fmt_buf, p, b"--");
    }
    txt(api, 124, 46, fmt_slice(&st.fmt_buf, p), ALIGN_RIGHT);

    frect(api, 3, 56, 9, 7, COLOR_FILL);
    api.draw_text(5, 62, b"M", FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
    txt(api, 14, 62, b"Mark", ALIGN_LEFT);
    1
}

krx_entry!(page_entry);
