//! Block 4 (`page_shell`): Clean, Borderless Full-Width NMEA/CASIC Shell & Command Deck.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, COLOR_LIGHT_GRAY, FONT_TOMTHUMB, KrxApiTable,
    gnss, key, krx_entry, nth_packed_slice, util::draw_key_badge,
};
use shared::*;

#[inline(never)]
fn send_shell_cmd(api: &KrxApiTable, st: &mut State, idx: u8) {
    let raw = nth_packed_slice(
        b"PCAS04,3\0PCAS04,7\0PCAS15,4,7FFFF\0PCAS03,1,0,0,1,1,0,0,0\0PCAS11,2\0PCAS11,3\0PCAS12,30\0PCAS10,2\0",
        idx.min(7),
    );
    let n = put_str(&mut st.fmt_buf, 0, raw);
    let _ = put_b(&mut st.fmt_buf, n, 0);
    if gnss::send_raw(api, &st.fmt_buf) {
        push_term_line(st, b'>', raw);
    }
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };
    if cmd != 0 {
        let k = (cmd & 0xFF) as u8;
        let dir = ((cmd >> 8) as u8) as i8;
        if k == key::KEY9 {
            st.shell_paused ^= 1;
            return 1;
        }
        if k == key::KEY0 {
            st.term_cnt = 0;
            st.term_head = 0;
            return 1;
        }
        if k >= key::KEY1 && k <= key::KEY8 {
            send_shell_cmd(api, st, k - key::KEY1);
            return 1;
        }
        if dir != 0 {
            let mut s = st.shell_sel as i8 + dir;
            if s < 0 {
                s = 7;
            } else if s > 7 {
                s = 0;
            }
            st.shell_sel = s as u8;
            return 1;
        }
        if k == key::MENU {
            send_shell_cmd(api, st, st.shell_sel);
            return 1;
        }
        return 0;
    }

    // Borderless full-width 5-row scrolling terminal (y = 15..42)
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
        let ry = 15 + (r as i16) * 7;
        if lead == b'>' {
            api.fill_rect(2, ry - 5, 5, 6, COLOR_FILL);
            api.draw_text(3, ry, b">", FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
        } else {
            api.draw_text(3, ry, b"$", FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
        }
        let mut len = 1;
        while len < TERM_COLS && unsafe { *row.get_unchecked(len) } != 0 {
            len += 1;
        }
        api.draw_text(
            9,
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
            3,
            27,
            b"Listening for NMEA...",
            FONT_TOMTHUMB,
            COLOR_FILL,
            ALIGN_LEFT,
        );
    }

    // Subtle dithered divider + crisp inverted command deck (y = 46..54)
    api.draw_line(2, 44, 125, 44, COLOR_LIGHT_GRAY);
    let cmd_lbl = nth_packed_slice(
        b"1:GPS+BDS\02:GPS+BDS+GLO\03:SBAS ON\04:TRIM NMEA\05:FOOT MODE\06:CAR MODE\07:SLEEP 30s\08:COLD START\0",
        st.shell_sel.min(7),
    );
    api.fill_rect(2, 46, 124, 8, COLOR_FILL);
    api.clear_corners(2, 46, 124, 8);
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

    draw_key_badge(api, 3, 56, b"M", b"Send");
    1
}

krx_entry!(page_entry);
