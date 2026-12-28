//! Block 3 (`page_compass`): Garmin GPSMAP Compass Rose, Dithered Dial & Waypoint Pointer.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, COLOR_LIGHT_GRAY, FONT_TOMTHUMB,
    KrxApiTable, krx_entry,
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
const CY: i16 = 34;
const RY: i16 = 18;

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

    // Outer 16-segment compass ring + 8 dithered inner dial ticks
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
    api.fill_rect(CX - 4, CY - RY - 5, 9, 7, COLOR_FILL);
    api.draw_text(
        CX,
        CY - RY + 1,
        b"N",
        FONT_TOMTHUMB,
        COLOR_CLEAR,
        ALIGN_CENTER,
    );
    txt(api, CX, CY + RY + 6, b"S", ALIGN_CENTER);

    let (ptr_sec, brg_deg) = if st.wp_valid != 0 {
        let s = (st.wp_brg_sec & 15) as usize;
        (s, (s as u32) * 22 + ((s as u32) >> 1))
    } else {
        let d = udiv(api, st.fix.course_cdeg as u32, 100);
        ((udiv(api, d * 16 + 180, 360) & 15) as usize, d)
    };

    // Bold compass pointer + arrowhead + pulsing center hub
    let (tx, ty) = pt(ptr_sec, RY as i32 - 2);
    let (lw, ly) = pt(ptr_sec + 14, 5);
    let (rw, ry) = pt(ptr_sec + 2, 5);
    api.draw_line(CX, CY, tx, ty, COLOR_FILL);
    api.draw_line(lw, ly, tx, ty, COLOR_FILL);
    api.draw_line(rw, ry, tx, ty, COLOR_FILL);
    api.fill_rect(CX - 1, CY - 1, 3, 3, COLOR_FILL);

    // Right rounded Navigation Telemetry Card
    api.draw_rect(66, 11, 60, 41, COLOR_FILL);
    api.clear_corners(66, 11, 60, 41);
    api.fill_rect(67, 12, 58, 9, COLOR_FILL);
    api.draw_text(
        96,
        19,
        if st.wp_valid != 0 {
            b"TO WAYPT"
        } else {
            b"HEADING"
        },
        FONT_TOMTHUMB,
        COLOR_CLEAR,
        ALIGN_CENTER,
    );

    let mut p = put_str(&mut st.fmt_buf, 0, b"BRG ");
    p = put_u32(api, &mut st.fmt_buf, p, brg_deg.min(359), 3);
    p = put_b(&mut st.fmt_buf, p, b'd');
    txt(api, 70, 29, fmt_slice(&st.fmt_buf, p), ALIGN_LEFT);

    let mut p = put_str(&mut st.fmt_buf, 0, b"DST ");
    if st.wp_valid != 0 {
        p = put_u32(api, &mut st.fmt_buf, p, st.wp_dist_m.min(99_999), 1);
        p = put_b(&mut st.fmt_buf, p, b'm');
    } else {
        p = put_str(&mut st.fmt_buf, p, b"--");
    }
    txt(api, 70, 38, fmt_slice(&st.fmt_buf, p), ALIGN_LEFT);

    let kmh = udiv(api, (st.fix.speed_cms as u32) * 36, 1000);
    let mut p = put_str(&mut st.fmt_buf, 0, b"SPD ");
    p = put_u32(api, &mut st.fmt_buf, p, kmh, 1);
    p = put_str(&mut st.fmt_buf, p, b"k/h");
    txt(api, 70, 47, fmt_slice(&st.fmt_buf, p), ALIGN_LEFT);

    draw_key_badge(api, 2, 55, b"M", b"Mark");
    draw_key_badge_right(api, 126, 55, b"#", b"Shl");
    1
}

krx_entry!(page_entry);
