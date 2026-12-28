//! Block 0 (`page_pos`): Flagship Farad / Garmin GPSMAP Position & Trip Computer.
//! Features pulsing lock heartbeat, rounded Maidenhead pill, dithered coordinate card,
//! foxhunt-style animated HDOP/signal quality capsule bar, trip telemetry & page dots.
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
fn card(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8) {
    api.draw_rect(x, y, w, h, COLOR_FILL);
    api.clear_corners(x, y, w, h);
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

    // Top status strip: Fix badge + pulsing heartbeat dot + Maidenhead pill + Sats/HDOP
    let fix_lbl: &[u8] = if st.gnss_avail == 0 {
        b"NO DMN"
    } else if st.fix.valid == 0 {
        b"SEARCH"
    } else if st.fix.fix_quality >= 2 {
        b"SBAS 3D"
    } else {
        b"3D FIX"
    };
    pill(api, 2, 10, 34, fix_lbl);

    // Animated lock heartbeat dot (2px <-> 4px when locked)
    if st.fix.valid != 0 || (st.anim_phase & 4) == 0 {
        let big = st.fix.valid != 0 && (st.anim_phase & 12) == 0;
        let sz = if big { 4 } else { 2 };
        let o = if big { 2 } else { 1 };
        api.fill_rect(40 - o, 14 - o, sz, sz, COLOR_FILL);
    }

    pill(api, 45, 10, 32, &st.grid);

    let mut p = put_str(&mut st.fmt_buf, 0, b"S");
    p = put_u32(api, &mut st.fmt_buf, p, st.fix.sats as u32, 2);
    p = put_str(&mut st.fmt_buf, p, b" H");
    let hi = udiv(api, st.fix.hdop_e2 as u32, 100);
    p = put_u32(api, &mut st.fmt_buf, p, hi.min(99), 1);
    p = put_b(&mut st.fmt_buf, p, b'.');
    p = put_u32(
        api,
        &mut st.fmt_buf,
        p,
        udiv(api, st.fix.hdop_e2 as u32 - hi * 100, 10),
        1,
    );
    txt(api, 126, 17, fmt_slice(&st.fmt_buf, p), ALIGN_RIGHT);

    // Hero rounded Coordinate Card with crisp inverted LAT/LON tags (y = 21..38)
    card(api, 2, 21, 124, 18);
    api.fill_rect(4, 23, 17, 7, COLOR_FILL);
    api.draw_text(6, 29, b"LAT", FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
    api.fill_rect(4, 31, 17, 7, COLOR_FILL);
    api.draw_text(6, 37, b"LON", FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
    if st.fix.valid != 0 {
        let ln = fmt_coord(
            api,
            &mut st.fmt_buf,
            st.fix.lat_e7,
            b'N',
            b'S',
            st.coord_fmt,
        );
        txt(api, 122, 29, fmt_slice(&st.fmt_buf, ln), ALIGN_RIGHT);
        let lo = fmt_coord(
            api,
            &mut st.fmt_buf,
            st.fix.lon_e7,
            b'E',
            b'W',
            st.coord_fmt,
        );
        txt(api, 122, 37, fmt_slice(&st.fmt_buf, lo), ALIGN_RIGHT);
    } else {
        txt(api, 122, 29, b"Acquiring Sky...", ALIGN_RIGHT);
        txt(api, 122, 37, b"Open view needed", ALIGN_RIGHT);
    }

    // Foxhunt-style 5px rounded capsule Signal Quality bar with hardware dithering + gliding glint
    card(api, 2, 41, 124, 5);
    let fill_w = if st.fix.valid != 0 {
        udiv(api, (st.fix.peak_cn0_db.min(48) as u32) * 120, 48).clamp(8, 120) as u8
    } else {
        ((st.anim_phase & 31) * 3 + 12).min(120)
    };
    api.fill_rect(4, 42, fill_w, 3, kern_sdk::COLOR_DARK_GRAY);
    api.fill_rect(4, 43, fill_w, 1, COLOR_FILL);
    let gx = ((st.anim_phase & 31) * 3).min(fill_w - 4) as i16;
    api.fill_rect(4 + gx, 42, 4, 3, COLOR_FILL);

    // Trip strip: Alt + Speed + Course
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
    txt(api, 3, 53, fmt_slice(&st.fmt_buf, p), ALIGN_LEFT);

    let kmh = udiv(api, (st.fix.speed_cms as u32) * 36, 1000);
    let mut p = put_u32(api, &mut st.fmt_buf, 0, kmh, 1);
    p = put_str(&mut st.fmt_buf, p, b"k/h ");
    p = put_u32(
        api,
        &mut st.fmt_buf,
        p,
        udiv(api, st.fix.course_cdeg as u32, 100),
        3,
    );
    p = put_b(&mut st.fmt_buf, p, b'd');
    txt(api, 125, 53, fmt_slice(&st.fmt_buf, p), ALIGN_RIGHT);

    draw_key_badge(api, 2, 55, b"M", b"Fmt");
    draw_key_badge_right(api, 126, 55, b"#", b"Sky");
    1
}

krx_entry!(page_entry);
