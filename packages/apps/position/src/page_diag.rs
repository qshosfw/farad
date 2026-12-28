//! Block 5 (`page_diag`): Native Farad Receiver Settings, Toggle Switches & Antenna Health.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, GNSS_CONST_BEIDOU,
    GNSS_CONST_GLONASS, GNSS_CONST_GPS, GNSS_CONST_SBAS, KRX_WIDGET_MENU_ITEM, KrxApiTable,
    KrxWidget, Op, icon, krx_entry,
    util::{draw_key_badge, draw_key_badge_right},
};
use shared::*;

const FLAG_SEL: u8 = 1 << 0;
const FLAG_CHEVRON: u8 = 1 << 1;
const FLAG_TOGGLE: u8 = 1 << 2;
const FLAG_TOGGLE_ON: u8 = 1 << 3;

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };

    // Top Rounded Hardware & Antenna Health Banner Card (y = 10..20)
    api.draw_rect(2, 10, 124, 10, COLOR_FILL);
    api.clear_corners(2, 10, 124, 10);
    api.draw_icon(4, 11, icon::GPS, COLOR_FILL);

    if st.info_len > 0 {
        let n = (st.info_len as usize).min(15);
        api.draw_text(
            14,
            17,
            fmt_slice(&st.info, n),
            FONT_TOMTHUMB,
            COLOR_FILL,
            ALIGN_LEFT,
        );
    } else {
        api.draw_text(14, 17, b"ATGM336H", FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    }

    let verdict: &[u8] = if st.gnss_avail == 0 {
        b"NO DMN"
    } else if st.fix.hdop_e2 > 500
        && (st.fix.constellations & GNSS_CONST_BEIDOU) != 0
        && (st.fix.constellations & GNSS_CONST_GPS) == 0
    {
        b"COAX!"
    } else if st.fix.valid != 0 && st.fix.hdop_e2 <= 200 {
        b"OK"
    } else {
        b"WAIT"
    };
    api.fill_rect(94, 11, 31, 8, COLOR_FILL);
    api.draw_text(109, 17, verdict, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_CENTER);

    // 4 Native Farad KRX_WIDGET_MENU_ITEM rows (matching Thermo & Settings!)
    let mut row_i = 0u8;
    while row_i < 4 {
        let y = 21 + (row_i as i16) * 8;
        let is_sel = row_i == st.diag_sel;
        let mut flags = u8::from(is_sel) * FLAG_SEL;
        let (lbl, val): (&[u8], &[u8]) = match row_i {
            0 => {
                flags |= FLAG_TOGGLE
                    | if (st.sats.active_mask & GNSS_CONST_GLONASS) != 0 {
                        FLAG_TOGGLE_ON
                    } else {
                        0
                    };
                (b"GLONASS", b"")
            }
            1 => {
                flags |= FLAG_TOGGLE
                    | if (st.sats.active_mask & GNSS_CONST_SBAS) != 0 {
                        FLAG_TOGGLE_ON
                    } else {
                        0
                    };
                (b"SBAS 120-138", b"")
            }
            2 => {
                let r: &[u8] = match st.rate_hz {
                    10 => b"10 Hz",
                    5 => b"5 Hz",
                    _ => b"1 Hz",
                };
                (b"Fix Rate", r)
            }
            _ => {
                if is_sel {
                    flags |= FLAG_CHEVRON;
                }
                (b"Cold Start", b"Run")
            }
        };
        let w = KrxWidget {
            p0: lbl.as_ptr(),
            p1: val.as_ptr(),
            x: 2,
            y,
            len0: lbl.len() as u16,
            len1: val.len() as u16,
            extra: 0,
            w: 124,
            h: 8,
            a: flags,
            b: 0,
            _pad: [0; 2],
        };
        let _ = api.call_op(
            Op::UiWidget,
            KRX_WIDGET_MENU_ITEM as usize,
            &w as *const KrxWidget as usize,
            0,
        );
        row_i += 1;
    }

    draw_key_badge(api, 2, 55, b"M", b"Set");
    draw_key_badge_right(api, 126, 55, b"#", b"Pos");
    1
}

krx_entry!(page_entry);
