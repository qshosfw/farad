//! Block 2 (`page_bars`): Garmin GPSMAP Vertical C/N0 Histogram with Dithered Gridlines,
//! Solid Locked vs Dithered Acquiring Bars, Peak Caps & Constellation Summary Strip.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, COLOR_CLEAR, COLOR_DARK_GRAY, COLOR_FILL, COLOR_LIGHT_GRAY,
    FONT_TOMTHUMB, KrxApiTable, krx_entry, util::draw_key_badge_right,
};
use shared::*;

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };

    // Dithered reference gridlines at 40 dB (y=18) and 25 dB lock threshold (y=26), solid baseline (y=41)
    api.draw_line(14, 18, 125, 18, COLOR_LIGHT_GRAY);
    api.draw_line(14, 26, 125, 26, COLOR_LIGHT_GRAY);
    api.draw_line(14, 41, 125, 41, COLOR_FILL);
    api.draw_text(2, 20, b"40", FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    api.draw_text(2, 28, b"25", FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    api.draw_text(2, 41, b"0", FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);

    // 11 vertical C/N0 bars (x = 16..126, 10 px pitch, 7 px wide, max 50 dB -> 29 px tall)
    let cnt = (st.sky_cnt as usize).min(11);
    let mut i = 0usize;
    while i < 11 {
        let bx = 16 + (i as i16) * 10;
        if i < cnt {
            let sat = unsafe { *st.sky.get_unchecked(i) };
            let snr = sat.snr_db.min(50) as u32;
            let h = udiv(api, snr * 29, 50).max(2) as u8;
            let by = 41 - h as i16;
            if sat.snr_db >= 25 {
                // Strong lock: crisp solid black bar + 1 px floating peak cap
                api.fill_rect(bx, by, 7, h, COLOR_FILL);
                api.fill_rect(bx, by - 2, 7, 1, COLOR_FILL);
            } else {
                // Weak / acquiring: dithered fill + 1 px outline
                api.fill_rect(bx, by, 7, h, COLOR_DARK_GRAY);
                api.draw_rect(bx, by, 7, h, COLOR_FILL);
            }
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

    // Bottom inverted constellation count strip (left) + page dots + next badge
    let mut p = put_str(&mut st.fmt_buf, 0, b"G");
    p = put_u32(api, &mut st.fmt_buf, p, st.sats.tracked[0] as u32, 1);
    p = put_str(&mut st.fmt_buf, p, b" B");
    p = put_u32(api, &mut st.fmt_buf, p, st.sats.tracked[1] as u32, 1);
    p = put_str(&mut st.fmt_buf, p, b" R");
    p = put_u32(api, &mut st.fmt_buf, p, st.sats.tracked[2] as u32, 1);
    p = put_str(&mut st.fmt_buf, p, b" S");
    p = put_u32(api, &mut st.fmt_buf, p, st.sats.tracked[5] as u32, 1);
    api.fill_rect(2, 54, 44, 9, COLOR_FILL);
    api.clear_corners(2, 54, 44, 9);
    api.draw_text(
        24,
        61,
        fmt_slice(&st.fmt_buf, p),
        FONT_TOMTHUMB,
        COLOR_CLEAR,
        ALIGN_CENTER,
    );

    draw_key_badge_right(api, 126, 55, b"#", b"Cmp");
    1
}

krx_entry!(page_entry);
