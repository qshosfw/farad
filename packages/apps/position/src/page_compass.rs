//! Block 3 (`page_compass`): Garmin GPSMAP Compass Rose, Waypoint Save, Distance & Bearing.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry,
    util::{draw_key_badge, draw_key_badge_right},
};
use shared::*;

const SIN16: [i8; 16] = [
    0, 49, 90, 117, 127, 117, 90, 49, 0, -49, -90, -117, -127, -117, -90, -49,
];
const COS16: [i8; 16] = [
    -127, -117, -90, -49, 0, 49, 90, 117, 127, 117, 90, 49, 0, -49, -90, -117,
];

const CX: i16 = 32;
const CY: i16 = 33;
const RY: i16 = 19;

#[inline(never)]
fn pt(sec: usize, r: i32) -> (i16, i16) {
    let s = sec & 15;
    let rx = r + (r >> 2);
    (
        CX + ((unsafe { *SIN16.get_unchecked(s) } as i32 * rx) >> 7) as i16,
        CY + ((unsafe { *COS16.get_unchecked(s) } as i32 * r) >> 7) as i16,
    )
}

#[inline(never)]
fn draw_circle(api: &KrxApiTable) {
    let mut i = 0usize;
    while i < 16 {
        let a = pt(i, RY as i32);
        let b = pt(i + 1, RY as i32);
        api.draw_line(a.0, a.1, b.0, b.1, COLOR_FILL);
        i += 1;
    }
}

/// Approximate 16-sector bearing (0..=15, 22.5° steps clockwise from North) from `(dx_e, dy_n)`.
#[inline(never)]
fn bearing_sec16(dx: i32, dy: i32) -> usize {
    if dx == 0 && dy == 0 {
        return 0;
    }
    let ax = dx.unsigned_abs();
    let ay = dy.unsigned_abs();
    // Octant index 0..3 inside quadrant using tan(22.5°)=0.414 (~5/12) and tan(67.5°)=2.414 (~12/5)
    let q_idx = if ax * 12 < ay * 5 {
        0
    } else if ax * 5 <= ay * 12 {
        2
    } else {
        4
    };
    let oct = if q_idx == 2 {
        if ax < ay { 1 } else { 3 }
    } else {
        q_idx
    };
    match (dx >= 0, dy >= 0) {
        (true, true) => oct,
        (true, false) => 8 - oct,
        (false, false) => (8 + oct) & 15,
        (false, true) => (16 - oct) & 15,
    }
}

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], a: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, COLOR_FILL, a);
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };

    draw_circle(api);
    txt(api, CX, CY - RY - 1, b"N", ALIGN_CENTER);
    txt(api, CX, CY + RY + 6, b"S", ALIGN_CENTER);

    // Compute waypoint distance & bearing if saved, else show Course Over Ground
    let mut dist_m = 0u32;
    let mut brg_deg = udiv(api, st.fix.course_cdeg as u32, 100);
    let mut ptr_sec = (udiv(api, brg_deg * 16 + 180, 360) & 15) as usize;

    if st.wp_valid != 0 && st.fix.valid != 0 {
        let dlat = st.wp_lat_e7 - st.fix.lat_e7;
        let dlon = st.wp_lon_e7 - st.fix.lon_e7;
        let dy_u = udiv(api, dlat.unsigned_abs(), 90);
        let dx_u = udiv(api, dlon.unsigned_abs(), 110);
        let dy = if dlat < 0 {
            -(dy_u as i32)
        } else {
            dy_u as i32
        };
        let dx = if dlon < 0 {
            -(dx_u as i32)
        } else {
            dx_u as i32
        };
        // Alpha-max + beta-min Euclidean distance (< 4% error, zero sqrt/mul bloat)
        let (hi, lo) = if dx_u > dy_u {
            (dx_u, dy_u)
        } else {
            (dy_u, dx_u)
        };
        dist_m = hi.saturating_add((lo.saturating_mul(3)) >> 3);
        ptr_sec = bearing_sec16(dx, dy);
        brg_deg = (ptr_sec as u32) * 22 + ((ptr_sec as u32) >> 1);
    }

    let (tx, ty) = pt(ptr_sec, RY as i32 - 2);
    api.draw_line(CX, CY, tx, ty, COLOR_FILL);
    api.fill_rect(tx - 1, ty - 1, 3, 3, COLOR_FILL);

    txt(
        api,
        68,
        18,
        if st.wp_valid != 0 {
            b"TO WAYPT"
        } else {
            b"HEADING"
        },
        ALIGN_LEFT,
    );

    let mut p = put_str(&mut st.fmt_buf, 0, b"BRG ");
    p = put_u32(api, &mut st.fmt_buf, p, brg_deg.min(359), 3);
    p = put_b(&mut st.fmt_buf, p, b'd');
    txt(api, 68, 28, fmt_slice(&st.fmt_buf, p), ALIGN_LEFT);

    let mut p = put_str(&mut st.fmt_buf, 0, b"DST ");
    if st.wp_valid != 0 {
        if dist_m >= 1000 {
            let km = udiv(api, dist_m, 1000);
            let hm = udiv(api, dist_m - km * 1000, 100);
            p = put_u32(api, &mut st.fmt_buf, p, km, 1);
            p = put_b(&mut st.fmt_buf, p, b'.');
            p = put_u32(api, &mut st.fmt_buf, p, hm, 1);
            p = put_str(&mut st.fmt_buf, p, b"km");
        } else {
            p = put_u32(api, &mut st.fmt_buf, p, dist_m, 1);
            p = put_b(&mut st.fmt_buf, p, b'm');
        }
    } else {
        p = put_str(&mut st.fmt_buf, p, b"--");
    }
    txt(api, 68, 37, fmt_slice(&st.fmt_buf, p), ALIGN_LEFT);

    let kmh = udiv(api, (st.fix.speed_cms as u32) * 36, 1000);
    let mut p = put_str(&mut st.fmt_buf, 0, b"SPD ");
    p = put_u32(api, &mut st.fmt_buf, p, kmh, 1);
    p = put_str(&mut st.fmt_buf, p, b"k/h");
    txt(api, 68, 46, fmt_slice(&st.fmt_buf, p), ALIGN_LEFT);

    draw_key_badge(api, 2, 55, b"M", b"Mark");
    draw_key_badge_right(api, 126, 55, b"#", b"Shl");
    1
}

krx_entry!(page_entry);
