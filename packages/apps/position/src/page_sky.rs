//! Block 1 (`page_sky`): Proper Borderless Avionics / Farad Polar Skyplot (matching foxhunt radar).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, COLOR_LIGHT_GRAY, FONT_TOMTHUMB, KrxApiTable,
    krx_entry,
};
use shared::*;

const SIN16: [i8; 16] = [
    0, 49, 90, 117, 127, 117, 90, 49, 0, -49, -90, -117, -127, -117, -90, -49,
];
const COS16: [i8; 16] = [
    -127, -117, -90, -49, 0, 49, 90, 117, 127, 117, 90, 49, 0, -49, -90, -117,
];

const CX: i16 = 31;
const CY: i16 = 34;
const RY: i16 = 21;

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], a: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, COLOR_FILL, a);
}

#[inline(never)]
fn pt(sec: usize, r: i32) -> (i16, i16) {
    let s = sec & 15;
    let rx = r + (r >> 2);
    (
        CX + ((unsafe { *SIN16.get_unchecked(s) } as i32 * rx) >> 7) as i16,
        CY + ((unsafe { *COS16.get_unchecked(s) } as i32 * r) >> 7) as i16,
    )
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };

    // Clean, proper skyplot: 0° horizon ring, 45° dotted elevation dots, subtle N-S / E-W crosshairs
    let mut ri = 0usize;
    while ri < 16 {
        let a = pt(ri, RY as i32);
        let b = pt(ri + 1, RY as i32);
        api.draw_line(a.0, a.1, b.0, b.1, COLOR_FILL);
        let m = pt(ri, (RY >> 1) as i32);
        api.fill_rect(m.0, m.1, 1, 1, COLOR_FILL);
        ri += 1;
    }
    api.draw_line(CX - 3, CY, CX + 3, CY, COLOR_LIGHT_GRAY);
    api.draw_line(CX, CY - 3, CX, CY + 3, COLOR_LIGHT_GRAY);

    // Subtle animated radar acquisition sweep line
    let (sw_x, sw_y) = pt((st.anim_phase >> 1) as usize, RY as i32 - 2);
    api.draw_line(CX, CY, sw_x, sw_y, COLOR_LIGHT_GRAY);

    // Clean "N" top-left outside scope (exact foxhunt/page_radar.rs convention — zero overlap!)
    txt(api, 3, 15, b"N", ALIGN_LEFT);

    // Plot up to 12 satellites at exact (azimuth, elevation)
    let cnt = (st.sky_cnt as usize).min(12);
    let mut i = 0usize;
    while i < cnt {
        let sat = unsafe { *st.sky.get_unchecked(i) };
        if sat.prn != 0 {
            let r_y = udiv(api, (90 - sat.elev_deg.min(90) as u32) * (RY as u32), 90) as i32;
            let sec = udiv(api, (sat.azim_2deg as u32) * 16 + 90, 180) as usize;
            let (sx, sy) = pt(sec, r_y);
            if sat.snr_db >= 25 {
                if sat.prn <= 32 {
                    api.fill_rect(sx - 1, sy - 1, 3, 3, COLOR_FILL); // GPS locked
                } else {
                    api.fill_rect(sx - 1, sy, 3, 1, COLOR_FILL); // BDS/GLO/SBAS locked
                    api.fill_rect(sx, sy - 1, 1, 3, COLOR_FILL);
                }
            } else {
                api.draw_rect(sx - 1, sy - 1, 3, 3, COLOR_FILL); // Acquiring
            }
        }
        i += 1;
    }

    // Borderless Farad right column (exact foxhunt/page_radar.rs layout: 1 hero pill + clean KVs)
    let mut p = put_str(&mut st.fmt_buf, 0, b"Lock ");
    p = put_u32(api, &mut st.fmt_buf, p, st.fix.sats as u32, 2);
    p = put_b(&mut st.fmt_buf, p, b'/');
    p = put_u32(api, &mut st.fmt_buf, p, cnt as u32, 2);
    api.fill_rect(68, 11, 58, 8, COLOR_FILL);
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
    p = put_u32(api, &mut st.fmt_buf, p, hi.min(99), 1);
    p = put_b(&mut st.fmt_buf, p, b'.');
    p = put_u32(
        api,
        &mut st.fmt_buf,
        p,
        udiv(api, st.fix.hdop_e2 as u32 - hi * 100, 10),
        1,
    );
    txt(api, 124, 37, fmt_slice(&st.fmt_buf, p), ALIGN_RIGHT);

    // Clean constellation counts (G/B/R/S) without redundant boxes
    let mut p = put_str(&mut st.fmt_buf, 0, b"G");
    p = put_u32(api, &mut st.fmt_buf, p, st.sats.tracked[0] as u32, 1);
    p = put_str(&mut st.fmt_buf, p, b" B");
    p = put_u32(api, &mut st.fmt_buf, p, st.sats.tracked[1] as u32, 1);
    p = put_str(&mut st.fmt_buf, p, b" R");
    p = put_u32(api, &mut st.fmt_buf, p, st.sats.tracked[2] as u32, 1);
    p = put_str(&mut st.fmt_buf, p, b" S");
    p = put_u32(api, &mut st.fmt_buf, p, st.sats.tracked[5] as u32, 1);
    txt(api, 124, 46, fmt_slice(&st.fmt_buf, p), ALIGN_RIGHT);

    txt(api, 124, 55, &st.grid, ALIGN_RIGHT);
    1
}

krx_entry!(page_entry);
