//! Block 1 (`page_sky`): Garmin GPSMAP / Avionics Polar Skyplot with Animated Radar Sweep,
//! Dithered 45° Ring, Distinct Constellation Glyphs & Healthy System Badges.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, COLOR_LIGHT_GRAY, FONT_TOMTHUMB,
    KrxApiTable, krx_entry, util::draw_key_badge_right,
};
use shared::*;

const SIN16: [i8; 16] = [
    0, 49, 90, 117, 127, 117, 90, 49, 0, -49, -90, -117, -127, -117, -90, -49,
];
const COS16: [i8; 16] = [
    -127, -117, -90, -49, 0, 49, 90, 117, 127, 117, 90, 49, 0, -49, -90, -117,
];

const CX: i16 = 32;
const CY: i16 = 35;
const RY: i16 = 19;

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

    // Concentric ST7565 skyplot: 0° solid horizon, 45° dithered ring, zenith crosshair
    let mut ri = 0usize;
    while ri < 16 {
        let a = pt(ri, RY as i32);
        let b = pt(ri + 1, RY as i32);
        api.draw_line(a.0, a.1, b.0, b.1, COLOR_FILL);
        let ia = pt(ri, (RY >> 1) as i32);
        let ib = pt(ri + 1, (RY >> 1) as i32);
        api.draw_line(ia.0, ia.1, ib.0, ib.1, COLOR_LIGHT_GRAY);
        ri += 1;
    }
    api.draw_line(CX - 3, CY, CX + 3, CY, COLOR_LIGHT_GRAY);
    api.draw_line(CX, CY - 3, CX, CY + 3, COLOR_LIGHT_GRAY);

    // Animated rotating acquisition radar sweep line (subtle dithered ray!)
    let (sw_x, sw_y) = pt((st.anim_phase >> 1) as usize, 18);
    api.draw_line(CX, CY, sw_x, sw_y, COLOR_LIGHT_GRAY);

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

    // Plot up to 12 satellites with distinct constellation markers & peak pulse halo
    let cnt = (st.sky_cnt as usize).min(12);
    let mut i = 0usize;
    while i < cnt {
        let sat = unsafe { *st.sky.get_unchecked(i) };
        if sat.prn != 0 {
            let r_y = udiv(api, (90 - sat.elev_deg.min(90) as u32) * (RY as u32), 90) as i32;
            let sec = udiv(api, (sat.azim_2deg as u32) * 16 + 90, 180) as usize;
            let (sx, sy) = pt(sec, r_y);
            if sat.snr_db >= 25 {
                if sat.prn <= 32 {
                    api.fill_rect(sx - 1, sy - 1, 3, 3, COLOR_FILL);
                } else {
                    api.fill_rect(sx - 1, sy, 3, 1, COLOR_FILL);
                    api.fill_rect(sx, sy - 1, 1, 3, COLOR_FILL);
                }
            } else {
                api.draw_rect(sx - 1, sy - 1, 3, 3, COLOR_FILL);
            }
        }
        i += 1;
    }

    // Right telemetry card (x = 67..126)
    api.draw_rect(67, 11, 59, 41, COLOR_FILL);
    api.clear_corners(67, 11, 59, 41);

    let mut p = put_str(&mut st.fmt_buf, 0, b"SAT ");
    p = put_u32(api, &mut st.fmt_buf, p, st.fix.sats as u32, 2);
    p = put_b(&mut st.fmt_buf, p, b'/');
    p = put_u32(api, &mut st.fmt_buf, p, cnt as u32, 2);
    txt(api, 71, 19, fmt_slice(&st.fmt_buf, p), ALIGN_LEFT);

    let mut p = put_str(&mut st.fmt_buf, 0, b"PK ");
    p = put_u32(api, &mut st.fmt_buf, p, st.fix.peak_cn0_db as u32, 2);
    p = put_str(&mut st.fmt_buf, p, b"dB");
    txt(api, 71, 27, fmt_slice(&st.fmt_buf, p), ALIGN_LEFT);

    let hi = udiv(api, st.fix.hdop_e2 as u32, 100);
    let mut p = put_str(&mut st.fmt_buf, 0, b"HD ");
    p = put_u32(api, &mut st.fmt_buf, p, hi.min(99), 1);
    p = put_b(&mut st.fmt_buf, p, b'.');
    p = put_u32(
        api,
        &mut st.fmt_buf,
        p,
        udiv(api, st.fix.hdop_e2 as u32 - hi * 100, 10),
        1,
    );
    txt(api, 71, 35, fmt_slice(&st.fmt_buf, p), ALIGN_LEFT);

    // Live healthy constellation mini-badges: G B R S
    let hm = st.sats.healthy_mask;
    const BL: [u8; 4] = *b"GBRS";
    const BM: [u8; 4] = [1, 2, 4, 32];
    let mut bi = 0usize;
    while bi < 4 {
        let bx = 71 + (bi as i16) * 12;
        let lit = (hm & unsafe { *BM.get_unchecked(bi) }) != 0;
        let ch = [unsafe { *BL.get_unchecked(bi) }];
        if lit {
            api.fill_rect(bx, 41, 9, 8, COLOR_FILL);
        } else {
            api.draw_rect(bx, 41, 9, 8, COLOR_LIGHT_GRAY);
        }
        api.draw_text(
            bx + 4,
            47,
            &ch,
            FONT_TOMTHUMB,
            if lit { COLOR_CLEAR } else { COLOR_FILL },
            ALIGN_CENTER,
        );
        bi += 1;
    }

    draw_key_badge_right(api, 126, 55, b"#", b"SNR");
    1
}

krx_entry!(page_entry);
