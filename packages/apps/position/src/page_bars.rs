//! Block 2 (`page_bars`): Garmin GPSMAP Vertical Satellite C/N0 Bar Chart & Constellation Strip.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry,
    util::draw_key_badge_right,
};
use shared::*;

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };

    // Reference baseline & 25 dB-Hz strong threshold line
    api.draw_line(2, 41, 125, 41, COLOR_FILL);
    let mut x = 2i16;
    while x < 125 {
        api.fill_rect(x, 26, 2, 1, COLOR_FILL);
        x += 4;
    }

    // 12 vertical C/N0 bars (max 50 dB-Hz -> 28 px tall: y = 13..41)
    let cnt = (st.sky_cnt as usize).min(12);
    let mut i = 0usize;
    while i < 12 {
        let bx = 4 + (i as i16) * 10;
        if i < cnt {
            let sat = unsafe { *st.sky.get_unchecked(i) };
            let snr = sat.snr_db.min(50) as u32;
            let h = udiv(api, snr * 28, 50).max(1) as u8;
            let by = 41 - h as i16;
            if sat.snr_db >= 25 {
                api.fill_rect(bx, by, 7, h, COLOR_FILL);
            } else {
                api.draw_rect(bx, by, 7, h, COLOR_FILL);
            }
            // Show compact constellation letter + last 1 digit or PRN mod 100
            let disp = if sat.prn >= 141 && sat.prn <= 192 {
                sat.prn - 140
            } else if sat.prn >= 101 && sat.prn <= 136 {
                sat.prn - 100
            } else if sat.prn >= 65 && sat.prn <= 96 {
                sat.prn - 64
            } else {
                sat.prn
            };
            let disp2 = if disp >= 100 { disp - 100 } else { disp };
            let p = put_u32(api, &mut st.fmt_buf, 0, disp2 as u32, 2);
            api.draw_text(
                bx + 3,
                48,
                fmt_slice(&st.fmt_buf, p),
                FONT_TOMTHUMB,
                COLOR_FILL,
                ALIGN_CENTER,
            );
        }
        i += 1;
    }

    // Bottom constellation summary strip: GPS / BDS / GLO / SBA counts
    let mut p = put_str(&mut st.fmt_buf, 0, b"G:");
    p = put_u32(api, &mut st.fmt_buf, p, st.sats.tracked[0] as u32, 1);
    p = put_str(&mut st.fmt_buf, p, b" B:");
    p = put_u32(api, &mut st.fmt_buf, p, st.sats.tracked[1] as u32, 1);
    p = put_str(&mut st.fmt_buf, p, b" R:");
    p = put_u32(api, &mut st.fmt_buf, p, st.sats.tracked[2] as u32, 1);
    p = put_str(&mut st.fmt_buf, p, b" S:");
    p = put_u32(api, &mut st.fmt_buf, p, st.sats.tracked[5] as u32, 1);
    api.draw_text(
        3,
        61,
        fmt_slice(&st.fmt_buf, p),
        FONT_TOMTHUMB,
        COLOR_FILL,
        ALIGN_LEFT,
    );
    draw_key_badge_right(api, 126, 55, b"#", b"Cmp");
    1
}

krx_entry!(page_entry);
