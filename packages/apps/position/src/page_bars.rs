//! Block 2 (`page_bars`): Clean Borderless Garmin C/N0 Histogram with Dithered Gridlines.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_DARK_GRAY, COLOR_FILL, COLOR_LIGHT_GRAY,
    FONT_TOMTHUMB, KrxApiTable, krx_entry,
};
use shared::*;

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };

    api.draw_line(14, 17, 125, 17, COLOR_LIGHT_GRAY);
    api.draw_line(14, 26, 125, 26, COLOR_LIGHT_GRAY);
    api.draw_line(14, 42, 125, 42, COLOR_FILL);
    api.draw_text(2, 19, b"40", FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    api.draw_text(2, 28, b"25", FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    api.draw_text(2, 42, b"0", FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);

    let cnt = (st.sky_cnt as usize).min(11);
    let mut i = 0usize;
    while i < 11 {
        let bx = 16 + (i as i16) * 10;
        if i < cnt {
            let sat = unsafe { *st.sky.get_unchecked(i) };
            let snr = sat.snr_db.min(50) as u32;
            let h = udiv(api, snr * 30, 50).max(2) as u8;
            let by = 42 - h as i16;
            if sat.snr_db >= 25 {
                api.fill_rect(bx, by, 7, h, COLOR_FILL);
                api.fill_rect(bx, by - 2, 7, 1, COLOR_FILL);
            } else {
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
                49,
                fmt_slice(&st.fmt_buf, p),
                FONT_TOMTHUMB,
                COLOR_FILL,
                ALIGN_CENTER,
            );
        }
        i += 1;
    }

    let mut p = put_str(&mut st.fmt_buf, 0, b"G");
    p = put_u32(api, &mut st.fmt_buf, p, st.sats.tracked[0] as u32, 1);
    p = put_str(&mut st.fmt_buf, p, b" B");
    p = put_u32(api, &mut st.fmt_buf, p, st.sats.tracked[1] as u32, 1);
    p = put_str(&mut st.fmt_buf, p, b" R");
    p = put_u32(api, &mut st.fmt_buf, p, st.sats.tracked[2] as u32, 1);
    p = put_str(&mut st.fmt_buf, p, b" S");
    p = put_u32(api, &mut st.fmt_buf, p, st.sats.tracked[5] as u32, 1);
    api.draw_text(
        3,
        57,
        fmt_slice(&st.fmt_buf, p),
        FONT_TOMTHUMB,
        COLOR_FILL,
        ALIGN_LEFT,
    );

    let mut p = put_str(&mut st.fmt_buf, 0, b"Pk ");
    p = put_u32(api, &mut st.fmt_buf, p, st.fix.peak_cn0_db as u32, 2);
    p = put_str(&mut st.fmt_buf, p, b"dB");
    api.draw_text(
        125,
        57,
        fmt_slice(&st.fmt_buf, p),
        FONT_TOMTHUMB,
        COLOR_FILL,
        ALIGN_RIGHT,
    );
    1
}

krx_entry!(page_entry);
