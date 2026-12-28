//! Block 2 (`page_bars`): Borderless 3-Tier Dithered C/N0 Signal & Multi-Band RF Health Analyzer.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_DARK_GRAY, COLOR_FILL,
    COLOR_LIGHT_GRAY, FONT_TOMTHUMB, GNSS_CONST_BEIDOU, GNSS_CONST_GPS, KrxApiTable, krx_entry,
};
use shared::*;

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };

    // Top-right RF / Coax multi-band health verdict pill (y = 10..17)
    let rf_lbl: &[u8] = if st.gnss_avail == 0 || st.sky_cnt == 0 {
        b"NO RX"
    } else if (st.fix.constellations & GNSS_CONST_BEIDOU) != 0
        && (st.fix.constellations & GNSS_CONST_GPS) == 0
        && st.sats.peak_cn0_db[1] >= 20
    {
        // Classic UV-K10 Pro pinched U.FL coax signature (1561 MHz BDS survives, 1575 MHz GPS dead)
        b"COAX!"
    } else if st.fix.peak_cn0_db >= 35 {
        b"RF OK"
    } else if st.fix.peak_cn0_db >= 25 {
        b"FAIR"
    } else {
        b"WEAK"
    };
    api.fill_rect(94, 10, 32, 7, COLOR_FILL);
    api.clear_corners(94, 10, 32, 7);
    api.draw_text(110, 16, rf_lbl, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_CENTER);

    // Dithered 40 dB / 25 dB reference gridlines + solid 0 dB baseline
    api.draw_line(14, 21, 125, 21, COLOR_LIGHT_GRAY);
    api.draw_line(14, 30, 125, 30, COLOR_LIGHT_GRAY);
    api.draw_line(14, 44, 125, 44, COLOR_FILL);
    api.draw_text(2, 23, b"40", FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    api.draw_text(2, 32, b"25", FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    api.draw_text(2, 44, b"0", FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);

    let cnt = (st.sky_cnt as usize).min(10);
    let mut sum_snr = 0u32;
    let mut i = 0usize;
    while i < cnt {
        let bx = 16 + (i as i16) * 11;
        let sat = unsafe { *st.sky.get_unchecked(i) };
        let snr = sat.snr_db.min(50) as u32;
        sum_snr += snr;
        let h = udiv(api, snr * 26, 50).max(2) as u8;
        let by = 44 - h as i16;

        // 3-tier signal bar: >=35 dB solid, 25..34 dB dithered+outlined, <25 dB hollow
        if sat.snr_db >= 35 {
            api.fill_rect(bx, by, 7, h, COLOR_FILL);
            api.fill_rect(bx, by - 2, 7, 1, COLOR_FILL);
        } else if sat.snr_db >= 25 {
            api.fill_rect(bx, by, 7, h, COLOR_DARK_GRAY);
            api.draw_rect(bx, by, 7, h, COLOR_FILL);
            api.fill_rect(bx, by - 2, 7, 1, COLOR_FILL);
        } else {
            api.draw_rect(bx, by, 7, h, COLOR_FILL);
        }

        // Constellation tag above column (G=GPS, B=BeiDou, R=GLONASS, S=SBAS)
        let (tag, disp) = if sat.prn >= 141 && sat.prn <= 192 {
            (b'B', sat.prn - 140)
        } else if sat.prn >= 101 && sat.prn <= 136 {
            (b'E', sat.prn - 100)
        } else if sat.prn >= 65 && sat.prn <= 96 {
            (b'R', sat.prn - 64)
        } else if sat.prn >= 33 && sat.prn <= 51 {
            (b'S', sat.prn)
        } else {
            (b'G', sat.prn)
        };
        let tbuf = [tag];
        api.draw_text(bx + 3, 16, &tbuf, FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);

        let disp2 = if disp >= 100 { disp - 100 } else { disp };
        let p = put_u32(api, &mut st.fmt_buf, 0, disp2 as u32, 2);
        api.draw_text(
            bx + 3,
            51,
            fmt_slice(&st.fmt_buf, p),
            FONT_TOMTHUMB,
            COLOR_FILL,
            ALIGN_CENTER,
        );
        i += 1;
    }

    // Bottom telemetry strip: constellation counts left, Avg + Peak C/N0 right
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
        58,
        fmt_slice(&st.fmt_buf, p),
        FONT_TOMTHUMB,
        COLOR_FILL,
        ALIGN_LEFT,
    );

    let avg = if cnt > 0 {
        udiv(api, sum_snr, cnt as u32)
    } else {
        0
    };
    let mut p = put_str(&mut st.fmt_buf, 0, b"Av");
    p = put_u32(api, &mut st.fmt_buf, p, avg, 2);
    p = put_str(&mut st.fmt_buf, p, b" Pk");
    p = put_u32(api, &mut st.fmt_buf, p, st.fix.peak_cn0_db as u32, 2);
    api.draw_text(
        125,
        58,
        fmt_slice(&st.fmt_buf, p),
        FONT_TOMTHUMB,
        COLOR_FILL,
        ALIGN_RIGHT,
    );
    1
}

krx_entry!(page_entry);
