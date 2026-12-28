//! Block 3 (`page_compass`): Borderless Farad Compass Rose & Waypoint Bearing (matching foxhunt radar).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, COLOR_LIGHT_GRAY, FONT_TOMTHUMB, KrxApiTable,
    krx_entry, util::draw_key_badge,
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
const RY: i16 = 20;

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

    // Clean compass rose + 8 subtle inner dial dots + "N" top-left outside scope
    let mut i = 0usize;
    while i < 16 {
        let a = pt(i, RY as i32);
        let b = pt(i + 1, RY as i32);
        api.draw_line(a.0, a.1, b.0, b.1, COLOR_FILL);
        if (i & 1) == 0 {
            let d = pt(i, (RY as i32) - 4);
            api.fill_rect(d.0, d.1, 1, 1, COLOR_LIGHT_GRAY);
        }
        i += 1;
    }
    txt(api, 3, 15, b"N", ALIGN_LEFT);

    if st.wp_valid != 0 && st.fix.valid != 0 {
        let dy_u = (st.wp_lat_e7 - st.fix.lat_e7).unsigned_abs() >> 7;
        let dx_u = (st.wp_lon_e7 - st.fix.lon_e7).unsigned_abs() >> 7;
        let (hi, lo) = if dx_u > dy_u {
            (dx_u, dy_u)
        } else {
            (dy_u, dx_u)
        };
        st.wp_dist_m = hi.saturating_add(lo >> 1);
        let oct = if dx_u * 3 < dy_u {
            0u8
        } else if dx_u > dy_u * 3 {
            4
        } else {
            2
        };
        st.wp_brg_sec = match (st.wp_lon_e7 >= st.fix.lon_e7, st.wp_lat_e7 >= st.fix.lat_e7) {
            (true, true) => oct,
            (true, false) => 8 - oct,
            (false, false) => (8 + oct) & 15,
            (false, true) => (16 - oct) & 15,
        };
    }

    let (ptr_sec, brg_deg) = if st.wp_valid != 0 {
        let s = (st.wp_brg_sec & 15) as usize;
        (s, (s as u32) * 22 + ((s as u32) >> 1))
    } else {
        let d = udiv(api, st.fix.course_cdeg as u32, 100);
        ((udiv(api, d * 16 + 180, 360) & 15) as usize, d)
    };

    // Bold pointer arrow + arrowhead + center hub
    let (tx, ty) = pt(ptr_sec, RY as i32 - 2);
    let (lw, ly) = pt(ptr_sec + 14, 5);
    let (rw, ry) = pt(ptr_sec + 2, 5);
    api.draw_line(CX, CY, tx, ty, COLOR_FILL);
    api.draw_line(lw, ly, tx, ty, COLOR_FILL);
    api.draw_line(rw, ry, tx, ty, COLOR_FILL);
    api.fill_rect(CX - 1, CY - 1, 3, 3, COLOR_FILL);

    // Borderless right column: 1 inverted hero header pill + crisp right-aligned telemetry
    api.fill_rect(68, 11, 58, 8, COLOR_FILL);
    api.clear_corners(68, 11, 58, 8);
    api.draw_text(
        123,
        17,
        if st.wp_valid != 0 {
            b"To Waypt"
        } else {
            b"Heading"
        },
        FONT_TOMTHUMB,
        COLOR_CLEAR,
        ALIGN_RIGHT,
    );

    let mut p = put_str(&mut st.fmt_buf, 0, b"Brg ");
    p = put_u32(api, &mut st.fmt_buf, p, brg_deg.min(359), 3);
    p = put_b(&mut st.fmt_buf, p, b'd');
    txt(api, 124, 28, fmt_slice(&st.fmt_buf, p), ALIGN_RIGHT);

    let mut p = put_str(&mut st.fmt_buf, 0, b"Dst ");
    if st.wp_valid != 0 {
        p = put_u32(api, &mut st.fmt_buf, p, st.wp_dist_m.min(99_999), 1);
        p = put_b(&mut st.fmt_buf, p, b'm');
    } else {
        p = put_str(&mut st.fmt_buf, p, b"--");
    }
    txt(api, 124, 37, fmt_slice(&st.fmt_buf, p), ALIGN_RIGHT);

    let kmh = udiv(api, (st.fix.speed_cms as u32) * 36, 1000);
    let mut p = put_str(&mut st.fmt_buf, 0, b"Spd ");
    p = put_u32(api, &mut st.fmt_buf, p, kmh, 1);
    p = put_str(&mut st.fmt_buf, p, b"k/h");
    txt(api, 124, 46, fmt_slice(&st.fmt_buf, p), ALIGN_RIGHT);

    draw_key_badge(api, 3, 56, b"M", b"Mark");
    1
}

krx_entry!(page_entry);
