//! Block 4 (`page_shell`): Live NMEA/CASIC Scrolling Shell & Quick Command Deck.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry,
    nth_packed_slice,
    util::{draw_key_badge, draw_key_badge_right},
};
use shared::*;

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };

    // Scrolling 5-row live NMEA/CASIC terminal (y = 16..46)
    let cnt = (st.term_cnt as usize).min(TERM_ROWS);
    let start = if cnt == TERM_ROWS {
        st.term_head as usize
    } else {
        0
    };
    let mut r = 0usize;
    while r < cnt {
        let idx = (start + r) % TERM_ROWS;
        let row = unsafe { st.term.get_unchecked(idx) };
        let mut len = 0;
        while len < TERM_COLS && unsafe { *row.get_unchecked(len) } != 0 {
            len += 1;
        }
        api.draw_text(
            2,
            16 + (r as i16) * 7,
            fmt_slice(row, len),
            FONT_TOMTHUMB,
            COLOR_FILL,
            ALIGN_LEFT,
        );
        r += 1;
    }
    if cnt == 0 {
        api.draw_text(
            2,
            24,
            b"Waiting for NMEA stream...",
            FONT_TOMTHUMB,
            COLOR_FILL,
            ALIGN_LEFT,
        );
    }

    // Command bar (inverted pill showing selected CASIC command to fire with MENU or 1..5)
    let cmd_lbl = nth_packed_slice(
        b"1:GPS+BDS\02:GPS+BDS+GLO\03:SBAS ON\04:QUERY ID\05:COLD START\0",
        st.shell_sel.min(4),
    );
    api.fill_rect(2, 46, 124, 8, COLOR_FILL);
    api.draw_text(5, 53, cmd_lbl, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
    api.draw_text(
        123,
        53,
        if st.shell_paused != 0 {
            b"HOLD"
        } else {
            b"LIVE"
        },
        FONT_TOMTHUMB,
        COLOR_CLEAR,
        ALIGN_RIGHT,
    );

    draw_key_badge(api, 2, 55, b"M", b"Send");
    draw_key_badge_right(api, 126, 55, b"#", b"Cfg");
    1
}

krx_entry!(page_entry);
