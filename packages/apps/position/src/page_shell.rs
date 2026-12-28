//! Block 4 (`page_shell`): Live NMEA/CASIC Console with TX/RX Gutter & Quick Command Deck.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, COLOR_LIGHT_GRAY, FONT_TOMTHUMB, KrxApiTable,
    krx_entry, nth_packed_slice,
    util::{draw_key_badge, draw_key_badge_right},
};
use shared::*;

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };

    // Framed terminal viewport (y = 10..44) with subtle left gutter divider
    api.draw_rect(2, 10, 124, 34, COLOR_FILL);
    api.clear_corners(2, 10, 124, 34);
    api.draw_line(9, 11, 9, 42, COLOR_LIGHT_GRAY);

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
        let lead = unsafe { *row.get_unchecked(0) };
        let ry = 17 + (r as i16) * 6;
        if lead == b'>' {
            // Inverted TX gutter marker
            api.fill_rect(3, ry - 5, 6, 6, COLOR_FILL);
            api.draw_text(4, ry, b">", FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
        } else {
            api.draw_text(4, ry, b"$", FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
        }
        let mut len = 1;
        while len < TERM_COLS && unsafe { *row.get_unchecked(len) } != 0 {
            len += 1;
        }
        api.draw_text(
            11,
            ry,
            fmt_slice(row, len).get(1..).unwrap_or(b""),
            FONT_TOMTHUMB,
            COLOR_FILL,
            ALIGN_LEFT,
        );
        r += 1;
    }
    if cnt == 0 {
        api.draw_text(
            12,
            28,
            b"Awaiting NMEA stream...",
            FONT_TOMTHUMB,
            COLOR_FILL,
            ALIGN_LEFT,
        );
    }

    // Rounded inverted CASIC quick-command bar (y = 45..53)
    let cmd_lbl = nth_packed_slice(
        b"1:GPS+BDS\02:GPS+BDS+GLO\03:SBAS ON\04:QUERY ID\05:COLD START\0",
        st.shell_sel.min(4),
    );
    api.fill_rect(2, 45, 124, 9, COLOR_FILL);
    api.clear_corners(2, 45, 124, 9);
    api.draw_text(5, 52, cmd_lbl, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
    api.draw_text(
        123,
        52,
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
