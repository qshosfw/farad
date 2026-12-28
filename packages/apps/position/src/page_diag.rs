//! Block 5 (`page_diag`): 100% Native Farad Scrollable Settings List (matching foxhunt & thermo).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    GNSS_CONST_BEIDOU, GNSS_CONST_GLONASS, GNSS_CONST_GPS, GNSS_CONST_SBAS, KRX_WIDGET_MENU_ITEM,
    KrxApiTable, KrxWidget, Op, gnss, icon, key, krx_entry, nth_packed_slice,
};
use shared::*;

const FLAG_SEL: u8 = 1 << 0;
const FLAG_CHEVRON: u8 = 1 << 1;
const FLAG_TOGGLE: u8 = 1 << 2;
const FLAG_TOGGLE_ON: u8 = 1 << 3;
const DIAG_ITEMS: u8 = 7;

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };
    if cmd != 0 {
        let k = (cmd & 0xFF) as u8;
        let dir = ((cmd >> 8) as u8) as i8;
        if dir != 0 {
            let mut s = st.diag_sel as i8 + dir;
            if s < 0 {
                s = (DIAG_ITEMS - 1) as i8;
            } else if s >= DIAG_ITEMS as i8 {
                s = 0;
            }
            st.diag_sel = s as u8;
            st.diag_scroll_y = if st.diag_sel >= 4 {
                ((st.diag_sel - 3) as i16) * 13
            } else {
                0
            };
            return 1;
        }
        if k == key::MENU {
            match st.diag_sel {
                0 => {
                    let _ = gnss::send_raw(api, b"PCAS06,1\0");
                }
                1 => {
                    let next = if (st.sats.active_mask & GNSS_CONST_GLONASS) != 0 {
                        GNSS_CONST_GPS | GNSS_CONST_BEIDOU | GNSS_CONST_SBAS
                    } else {
                        GNSS_CONST_GPS | GNSS_CONST_BEIDOU | GNSS_CONST_GLONASS | GNSS_CONST_SBAS
                    };
                    let _ = gnss::set_constellations(api, next);
                }
                2 => {
                    let _ = gnss::set_constellations(api, st.sats.active_mask ^ GNSS_CONST_SBAS);
                }
                3 => {
                    st.rate_hz = match st.rate_hz {
                        1 => 5,
                        5 => 10,
                        _ => 1,
                    };
                    let _ = gnss::set_rate_hz(api, st.rate_hz);
                }
                4 => {
                    st.dyn_mode = if st.dyn_mode >= 4 { 0 } else { st.dyn_mode + 1 };
                    let mode_ch = if st.dyn_mode == 4 {
                        b'5'
                    } else {
                        b'0' + st.dyn_mode
                    };
                    let cmd = [b'P', b'C', b'A', b'S', b'1', b'1', b',', mode_ch, 0];
                    let _ = gnss::send_raw(api, &cmd);
                }
                5 => {
                    let _ = gnss::send_raw(api, b"PCAS12,30\0");
                }
                _ => {
                    let _ = gnss::cold_start(api);
                }
            }
            return 1;
        }
        return 0;
    }
    let sy = st.diag_scroll_y;

    const TITLES: &[u8] =
        b"Receiver\0GLONASS\0SBAS 120-138\0Fix Rate\0Motion\0Sleep 30s\0Cold Start\0";

    let mut idx = 0u8;
    while idx < DIAG_ITEMS {
        let y = 10 + (idx as i16) * 13 - sy;
        // Strictly stay below OS status bar (y = 0..8), matching foxhunt/page_settings.rs
        if y >= 9 && y < 64 {
            let is_sel = idx == st.diag_sel;
            let mut flags = u8::from(is_sel) * FLAG_SEL;
            let mut ic = 0u8;
            let val: &[u8] = match idx {
                0 => {
                    ic = icon::GPS;
                    if st.gnss_avail == 0 {
                        b"No Daemon"
                    } else if st.fix.hdop_e2 > 500
                        && (st.fix.constellations & GNSS_CONST_BEIDOU) != 0
                        && (st.fix.constellations & GNSS_CONST_GPS) == 0
                    {
                        b"Chk Coax!"
                    } else if st.fix.valid != 0 && st.fix.hdop_e2 <= 200 {
                        b"AT6558 OK"
                    } else {
                        b"Acquiring"
                    }
                }
                1 => {
                    flags |= FLAG_TOGGLE
                        | if (st.sats.active_mask & GNSS_CONST_GLONASS) != 0 {
                            FLAG_TOGGLE_ON
                        } else {
                            0
                        };
                    b""
                }
                2 => {
                    flags |= FLAG_TOGGLE
                        | if (st.sats.active_mask & GNSS_CONST_SBAS) != 0 {
                            FLAG_TOGGLE_ON
                        } else {
                            0
                        };
                    b""
                }
                3 => {
                    if is_sel {
                        flags |= FLAG_CHEVRON;
                    }
                    match st.rate_hz {
                        10 => b"10 Hz",
                        5 => b"5 Hz",
                        _ => b"1 Hz",
                    }
                }
                4 => {
                    if is_sel {
                        flags |= FLAG_CHEVRON;
                    }
                    nth_packed_slice(b"Port\0Static\0Foot\0Car\0Air\0", st.dyn_mode.min(4))
                }
                5 => {
                    if is_sel {
                        flags |= FLAG_CHEVRON;
                    }
                    b"Nap"
                }
                _ => {
                    if is_sel {
                        flags |= FLAG_CHEVRON;
                    }
                    b"Run"
                }
            };

            let lbl = nth_packed_slice(TITLES, idx);
            let w = KrxWidget {
                p0: lbl.as_ptr(),
                p1: val.as_ptr(),
                x: 2,
                y,
                len0: lbl.len() as u16,
                len1: val.len() as u16,
                extra: 1,
                w: 120,
                h: 13,
                a: flags,
                b: ic,
                _pad: [0; 2],
            };
            let _ = api.call_op(
                Op::UiWidget,
                KRX_WIDGET_MENU_ITEM as usize,
                &w as *const KrxWidget as usize,
                0,
            );
        }
        idx += 1;
    }
    1
}

krx_entry!(page_entry);
