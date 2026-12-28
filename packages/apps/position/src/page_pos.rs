//! Block 0 (`page_pos`): Clean, Borderless Farad Position & Trip Computer.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_DARK_GRAY, COLOR_FILL, FONT_TOMTHUMB,
    KrxApiTable, krx_entry, util::draw_key_badge,
};
use shared::*;

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], a: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, COLOR_FILL, a);
}

#[inline(never)]
fn frect(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, c: u8) {
    api.fill_rect(x, y, w, h, c);
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };

    // Top row: Fix pill + animated heartbeat dot + Maidenhead grid + Sats/HDOP (open, airy)
    let fix_lbl: &[u8] = if st.gnss_avail == 0 {
        b"NO DMN"
    } else if st.fix.valid == 0 {
        b"SEARCH"
    } else if st.fix.fix_quality >= 2 {
        b"SBAS 3D"
    } else {
        b"3D FIX"
    };
    frect(api, 3, 11, 34, 8, COLOR_FILL);
    api.clear_corners(3, 11, 34, 8);
    api.draw_text(20, 17, fix_lbl, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_CENTER);

    if st.fix.valid != 0 || (st.anim_phase & 4) == 0 {
        frect(api, 40, 14, 2, 2, COLOR_FILL);
    }

    if st.fix.valid != 0 {
        let lon = (st.fix.lon_e7 + 1_800_000_000) as u32;
        let lat = (st.fix.lat_e7 + 900_000_000) as u32;
        let fl = udiv(api, lon, 200_000_000);
        let fa = udiv(api, lat, 100_000_000);
        let rl = lon - fl * 200_000_000;
        let ra = lat - fa * 100_000_000;
        let sl = udiv(api, rl, 20_000_000);
        let sa = udiv(api, ra, 10_000_000);
        let g = [
            b'A' + fl as u8,
            b'A' + fa as u8,
            b'0' + sl as u8,
            b'0' + sa as u8,
            b'a' + udiv(api, rl - sl * 20_000_000, 833_333) as u8,
            b'a' + udiv(api, ra - sa * 10_000_000, 416_667) as u8,
        ];
        txt(api, 47, 17, &g, ALIGN_LEFT);
    } else {
        txt(api, 47, 17, b"------", ALIGN_LEFT);
    }

    let mut p = put_str(&mut st.fmt_buf, 0, b"S");
    p = put_u32(api, &mut st.fmt_buf, p, st.fix.sats as u32, 2);
    p = put_str(&mut st.fmt_buf, p, b" H");
    let h = st.fix.hdop_e2.min(9999) as u32;
    let hi = udiv(api, h, 100);
    p = put_u32(api, &mut st.fmt_buf, p, hi, 1);
    p = put_b(&mut st.fmt_buf, p, b'.');
    p = put_u32(api, &mut st.fmt_buf, p, udiv(api, h - hi * 100, 10), 1);
    txt(api, 124, 17, fmt_slice(&st.fmt_buf, p), ALIGN_RIGHT);

    // Borderless hero coordinates (clean Farad Swiss typography)
    txt(api, 4, 28, b"LAT", ALIGN_LEFT);
    txt(api, 4, 37, b"LON", ALIGN_LEFT);
    if st.fix.valid != 0 {
        let ln = fmt_coord(
            api,
            &mut st.fmt_buf,
            st.fix.lat_e7,
            b'N',
            b'S',
            st.coord_fmt,
        );
        txt(api, 124, 28, fmt_slice(&st.fmt_buf, ln), ALIGN_RIGHT);
        let lo = fmt_coord(
            api,
            &mut st.fmt_buf,
            st.fix.lon_e7,
            b'E',
            b'W',
            st.coord_fmt,
        );
        txt(api, 124, 37, fmt_slice(&st.fmt_buf, lo), ALIGN_RIGHT);
    } else {
        txt(api, 124, 28, b"Acquiring Sky...", ALIGN_RIGHT);
        txt(api, 124, 37, b"Open view needed", ALIGN_RIGHT);
    }

    // Foxhunt-style 5 px rounded dithered signal quality bar (y = 41..45)
    api.draw_rect(3, 41, 122, 5, COLOR_FILL);
    api.clear_corners(3, 41, 122, 5);
    let fill_w = if st.fix.valid != 0 {
        ((st.fix.peak_cn0_db.min(48) as u32) * 5 >> 1).clamp(8, 118) as u8
    } else {
        ((st.anim_phase & 31) * 3 + 12).min(118)
    };
    frect(api, 5, 42, fill_w, 3, COLOR_DARK_GRAY);
    frect(api, 5, 43, fill_w, 1, COLOR_FILL);
    let gx = ((st.anim_phase & 31) * 3).min(fill_w - 4) as i16;
    frect(api, 5 + gx, 42, 4, 3, COLOR_FILL);

    // Clean trip strip: Alt left, Speed + COG right
    let mut p = put_str(&mut st.fmt_buf, 0, b"Alt ");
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
    txt(api, 4, 53, fmt_slice(&st.fmt_buf, p), ALIGN_LEFT);

    let mut p = put_u32(
        api,
        &mut st.fmt_buf,
        0,
        udiv(api, (st.fix.speed_cms as u32) * 36, 1000),
        1,
    );
    p = put_str(&mut st.fmt_buf, p, b"km/h ");
    p = put_u32(
        api,
        &mut st.fmt_buf,
        p,
        udiv(api, st.fix.course_cdeg as u32, 100),
        3,
    );
    p = put_b(&mut st.fmt_buf, p, b'd');
    txt(api, 124, 53, fmt_slice(&st.fmt_buf, p), ALIGN_RIGHT);

    draw_key_badge(api, 3, 56, b"M", b"Fmt");
    1
}

krx_entry!(page_entry);
