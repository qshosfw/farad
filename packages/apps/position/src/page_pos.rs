//! Block 0 (`page_pos`): Garmin GPSMAP-style Position & Trip Computer View.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    krx_entry,
    util::{draw_key_badge, draw_key_badge_right},
};
use shared::*;

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], a: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, COLOR_FILL, a);
}

#[inline(never)]
fn pill(api: &KrxApiTable, x: i16, y: i16, w: u8, s: &[u8]) {
    api.fill_rect(x, y, w, 9, COLOR_FILL);
    api.clear_corners(x, y, w, 9);
    api.draw_text(
        x + (w as i16 >> 1),
        y + 7,
        s,
        FONT_TOMTHUMB,
        COLOR_CLEAR,
        ALIGN_CENTER,
    );
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };

    if st.gnss_avail == 0 {
        txt(api, 64, 28, b"GNSS Daemon Not Loaded", ALIGN_CENTER);
        txt(api, 64, 38, b"Install /sys/gnss.dmn", ALIGN_CENTER);
        draw_key_badge_right(api, 126, 55, b"EXIT", b"Back");
        return 1;
    }

    // Top badges: Fix quality + Maidenhead 6-char grid + HDOP
    let fix_lbl: &[u8] = if st.fix.valid == 0 {
        b"NO FIX"
    } else if st.fix.fix_quality >= 2 {
        b"SBAS 3D"
    } else {
        b"3D FIX"
    };
    pill(api, 2, 11, 36, fix_lbl);
    pill(api, 41, 11, 34, &st.grid);

    // HDOP + Sats right-aligned
    let mut p = put_str(&mut st.fmt_buf, 0, b"S");
    p = put_u32(api, &mut st.fmt_buf, p, st.fix.sats as u32, 2);
    p = put_str(&mut st.fmt_buf, p, b" H");
    let h_int = udiv(api, st.fix.hdop_e2 as u32, 100);
    let h_dec = udiv(api, st.fix.hdop_e2 as u32 - h_int * 100, 10);
    p = put_u32(api, &mut st.fmt_buf, p, h_int.min(99), 1);
    p = put_b(&mut st.fmt_buf, p, b'.');
    p = put_u32(api, &mut st.fmt_buf, p, h_dec, 1);
    txt(api, 126, 18, fmt_slice(&st.fmt_buf, p), ALIGN_RIGHT);

    // Coordinates box
    api.draw_rect(2, 22, 124, 19, COLOR_FILL);
    txt(api, 6, 30, b"LAT", ALIGN_LEFT);
    txt(api, 6, 38, b"LON", ALIGN_LEFT);
    if st.fix.valid != 0 {
        let ln = fmt_coord(
            api,
            &mut st.fmt_buf,
            st.fix.lat_e7,
            b'N',
            b'S',
            st.coord_fmt,
        );
        txt(api, 122, 30, fmt_slice(&st.fmt_buf, ln), ALIGN_RIGHT);
        let lo = fmt_coord(
            api,
            &mut st.fmt_buf,
            st.fix.lon_e7,
            b'E',
            b'W',
            st.coord_fmt,
        );
        txt(api, 122, 38, fmt_slice(&st.fmt_buf, lo), ALIGN_RIGHT);
    } else {
        txt(api, 122, 30, b"Searching...", ALIGN_RIGHT);
        txt(api, 122, 38, b"Open sky needed", ALIGN_RIGHT);
    }

    // Telemetry strip: Alt, Speed (km/h), Course, UTC
    let mut p = put_str(&mut st.fmt_buf, 0, b"ALT ");
    if st.fix.alt_dm < 0 {
        p = put_b(&mut st.fmt_buf, p, b'-');
    }
    p = put_u32(
        api,
        &mut st.fmt_buf,
        p,
        udiv(api, st.fix.alt_dm.unsigned_abs(), 10),
        1,
    );
    p = put_b(&mut st.fmt_buf, p, b'm');
    txt(api, 3, 49, fmt_slice(&st.fmt_buf, p), ALIGN_LEFT);

    let kmh = udiv(api, (st.fix.speed_cms as u32) * 36, 1000);
    let mut p = put_u32(api, &mut st.fmt_buf, 0, kmh, 1);
    p = put_str(&mut st.fmt_buf, p, b"km/h ");
    p = put_u32(
        api,
        &mut st.fmt_buf,
        p,
        udiv(api, st.fix.course_cdeg as u32, 100),
        3,
    );
    p = put_b(&mut st.fmt_buf, p, b'd');
    txt(api, 125, 49, fmt_slice(&st.fmt_buf, p), ALIGN_RIGHT);

    draw_key_badge(api, 2, 55, b"M", b"Fmt");
    let t = st.fix.utc_hhmmss;
    let hr = udiv(api, t, 10_000);
    let rt = t - hr * 10_000;
    let mn = udiv(api, rt, 100);
    let mut p = put_u32(api, &mut st.fmt_buf, 0, hr.min(23), 2);
    p = put_b(&mut st.fmt_buf, p, b':');
    p = put_u32(api, &mut st.fmt_buf, p, mn.min(59), 2);
    p = put_b(&mut st.fmt_buf, p, b':');
    p = put_u32(api, &mut st.fmt_buf, p, (rt - mn * 100).min(59), 2);
    txt(api, 64, 62, fmt_slice(&st.fmt_buf, p), ALIGN_CENTER);
    draw_key_badge_right(api, 126, 55, b"#", b"Sky");
    1
}

krx_entry!(page_entry);
