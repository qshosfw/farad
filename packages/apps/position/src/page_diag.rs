//! Block 5 (`page_diag`): Receiver Identity, Antenna/Cable Health Verdict & Volatile Controls.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, GNSS_CONST_BEIDOU,
    GNSS_CONST_GLONASS, GNSS_CONST_GPS, GNSS_CONST_SBAS, KrxApiTable, krx_entry,
    util::{draw_key_badge, draw_key_badge_right},
};
use shared::*;

#[inline(never)]
fn row(api: &KrxApiTable, y: i16, lbl: &[u8], val: &[u8], sel: bool) {
    if sel {
        api.fill_rect(2, y, 124, 9, COLOR_FILL);
        api.clear_corners(2, y, 124, 9);
    }
    let fg = if sel { COLOR_CLEAR } else { COLOR_FILL };
    api.draw_text(5, y + 7, lbl, FONT_TOMTHUMB, fg, ALIGN_LEFT);
    api.draw_text(122, y + 7, val, FONT_TOMTHUMB, fg, ALIGN_RIGHT);
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };

    // Top line: Hardware identity (IC=/SW=/MO=) or antenna health verdict
    let verdict: &[u8] = if st.gnss_avail == 0 {
        b"NO DAEMON"
    } else if st.fix.hdop_e2 > 500
        && (st.fix.constellations & GNSS_CONST_BEIDOU) != 0
        && (st.fix.constellations & GNSS_CONST_GPS) == 0
    {
        // Classic K10 Pro pinched-cable signature from uvk10-gps-fix
        b"CHK COAX!"
    } else if st.fix.valid != 0 && st.fix.hdop_e2 <= 200 {
        b"ANT GOOD"
    } else {
        b"ACQUIRING"
    };

    if st.info_len > 0 {
        let n = (st.info_len as usize).min(20);
        api.draw_text(
            3,
            16,
            fmt_slice(&st.info, n),
            FONT_TOMTHUMB,
            COLOR_FILL,
            ALIGN_LEFT,
        );
    } else {
        api.draw_text(
            3,
            16,
            b"ATGM336H / NMEA",
            FONT_TOMTHUMB,
            COLOR_FILL,
            ALIGN_LEFT,
        );
    }
    api.draw_text(125, 16, verdict, FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);

    // 4 interactive volatile controls (never emits $PCAS00)
    let mode_lbl: &[u8] = if (st.sats.active_mask & GNSS_CONST_GLONASS) != 0 {
        b"GPS+BDS+GLO"
    } else {
        b"GPS+BDS"
    };
    let sbas_lbl: &[u8] = if (st.sats.active_mask & GNSS_CONST_SBAS) != 0 {
        b"ON (120-138)"
    } else {
        b"OFF"
    };
    let rate_lbl: &[u8] = match st.rate_hz {
        10 => b"10 Hz",
        5 => b"5 Hz",
        _ => b"1 Hz",
    };

    row(api, 18, b"Systems", mode_lbl, st.diag_sel == 0);
    row(api, 27, b"SBAS", sbas_lbl, st.diag_sel == 1);
    row(api, 36, b"Fix Rate", rate_lbl, st.diag_sel == 2);
    row(api, 45, b"Cold Start", b"Run", st.diag_sel == 3);

    draw_key_badge(api, 2, 55, b"M", b"Toggle");
    draw_key_badge_right(api, 126, 55, b"#", b"Pos");
    1
}

krx_entry!(page_entry);
