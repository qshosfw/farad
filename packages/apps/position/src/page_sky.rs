//! Block 1 (`page_sky`): Garmin GPSMAP Polar Skyplot & Satellite Radar.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    krx_entry, util::draw_key_badge_right,
};
use shared::*;

/// 16-sector Q7 unit vectors (22.5° steps clockwise from North = up).
const SIN16: [i8; 16] = [
    0, 49, 90, 117, 127, 117, 90, 49, 0, -49, -90, -117, -127, -117, -90, -49,
];
const COS16: [i8; 16] = [
    -127, -117, -90, -49, 0, 49, 90, 117, 127, 117, 90, 49, 0, -49, -90, -117,
];

const CX: i16 = 32;
const CY: i16 = 34;
const RY: i16 = 20;

#[inline(never)]
fn px(api: &KrxApiTable, x: i16, y: i16, sz: u8) {
    let o = (sz >> 1) as i16;
    api.fill_rect(x - o, y - o, sz, sz, COLOR_FILL);
}

#[inline(never)]
fn draw_ring(api: &KrxApiTable, r: i16, dashed: bool) {
    let mut x = r;
    let mut y = 0i16;
    let mut err = 1 - r;
    let mut step = 0u8;
    while x >= y {
        if !dashed || (step & 1) == 0 {
            let mut s = 0u8;
            while s < 4 {
                let ox = if (s & 1) != 0 { -x } else { x };
                let oy = if (s & 2) != 0 { -y } else { y };
                let ox2 = if (s & 1) != 0 { -y } else { y };
                let oy2 = if (s & 2) != 0 { -x } else { x };
                // 5:4 horizontal aspect compensation for ST7565 glass
                px(api, CX + ox + (ox >> 2), CY + oy, 1);
                px(api, CX + ox2 + (ox2 >> 2), CY + oy2, 1);
                s += 1;
            }
        }
        step = step.wrapping_add(1);
        y += 1;
        err += (y << 1) + 1;
        if err >= 0 {
            x -= 1;
            err -= x << 1;
        }
    }
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };

    // Outer 0° horizon ring + 45° dashed elevation ring + zenith crosshair
    draw_ring(api, RY, false);
    draw_ring(api, RY >> 1, true);
    api.draw_line(CX - 2, CY, CX + 2, CY, COLOR_FILL);
    api.draw_line(CX, CY - 2, CX, CY + 2, COLOR_FILL);

    // Cardinal N/E/S/W markers
    api.draw_text(
        CX,
        CY - RY - 1,
        b"N",
        FONT_TOMTHUMB,
        COLOR_FILL,
        ALIGN_CENTER,
    );
    api.draw_text(
        CX,
        CY + RY + 6,
        b"S",
        FONT_TOMTHUMB,
        COLOR_FILL,
        ALIGN_CENTER,
    );
    api.draw_text(CX + 27, CY + 2, b"E", FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    api.draw_text(
        CX - 27,
        CY + 2,
        b"W",
        FONT_TOMTHUMB,
        COLOR_FILL,
        ALIGN_RIGHT,
    );

    // Plot each tracked satellite at exact (azimuth, elevation)
    let mut i = 0usize;
    let cnt = (st.sky_cnt as usize).min(12);
    while i < cnt {
        let sat = unsafe { *st.sky.get_unchecked(i) };
        if sat.prn != 0 {
            let r_y = udiv(api, (90 - sat.elev_deg.min(90) as u32) * (RY as u32), 90) as i32;
            let r_x = r_y + (r_y >> 2);
            // azim_2deg in 0..179 -> 16 sectors (* 16 / 180 ≈ * 2 / 22.5)
            let sec = (udiv(api, (sat.azim_2deg as u32) * 16 + 90, 180) & 15) as usize;
            let sx = CX + ((unsafe { *SIN16.get_unchecked(sec) } as i32 * r_x) >> 7) as i16;
            let sy = CY + ((unsafe { *COS16.get_unchecked(sec) } as i32 * r_y) >> 7) as i16;
            if sat.snr_db >= 25 {
                // Solid 3x3 dot = strong lock
                px(api, sx, sy, 3);
            } else {
                // Hollow 3x3 box = weak / acquiring
                api.draw_rect(sx - 1, sy - 1, 3, 3, COLOR_FILL);
                api.fill_rect(sx, sy, 1, 1, COLOR_CLEAR);
            }
        }
        i += 1;
    }

    // Right-hand telemetry panel
    api.draw_text(70, 18, b"SKYPLOT", FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);

    let mut p = put_str(&mut st.fmt_buf, 0, b"IN USE ");
    p = put_u32(api, &mut st.fmt_buf, p, st.fix.sats as u32, 2);
    api.draw_text(
        70,
        27,
        fmt_slice(&st.fmt_buf, p),
        FONT_TOMTHUMB,
        COLOR_FILL,
        ALIGN_LEFT,
    );

    let mut p = put_str(&mut st.fmt_buf, 0, b"TRACK  ");
    p = put_u32(api, &mut st.fmt_buf, p, cnt as u32, 2);
    api.draw_text(
        70,
        35,
        fmt_slice(&st.fmt_buf, p),
        FONT_TOMTHUMB,
        COLOR_FILL,
        ALIGN_LEFT,
    );

    let mut p = put_str(&mut st.fmt_buf, 0, b"PEAK ");
    p = put_u32(api, &mut st.fmt_buf, p, st.fix.peak_cn0_db as u32, 2);
    p = put_str(&mut st.fmt_buf, p, b"dB");
    api.draw_text(
        70,
        43,
        fmt_slice(&st.fmt_buf, p),
        FONT_TOMTHUMB,
        COLOR_FILL,
        ALIGN_LEFT,
    );

    let mut p = put_str(&mut st.fmt_buf, 0, b"HDOP ");
    let hi = udiv(api, st.fix.hdop_e2 as u32, 100);
    let hd = udiv(api, st.fix.hdop_e2 as u32 - hi * 100, 10);
    p = put_u32(api, &mut st.fmt_buf, p, hi.min(99), 1);
    p = put_b(&mut st.fmt_buf, p, b'.');
    p = put_u32(api, &mut st.fmt_buf, p, hd, 1);
    api.draw_text(
        70,
        51,
        fmt_slice(&st.fmt_buf, p),
        FONT_TOMTHUMB,
        COLOR_FILL,
        ALIGN_LEFT,
    );

    draw_key_badge_right(api, 126, 55, b"#", b"SNR");
    1
}

krx_entry!(page_entry);
