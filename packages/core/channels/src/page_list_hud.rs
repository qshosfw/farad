//! P1 v2 Block 5 (`PAGE_LIST_HUD`): Selected-Channel Telemetry Strip, Active Filter Pill,
//! Empty-State Card & Final Framebuffer Commit.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, key, krx_entry,
    util::{draw_key_code_badge, draw_key_code_badge_right},
};
use shared::*;

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &*(arg as *const ChState) };
    if cmd as u8 == CMD_SUB_ACTION {
        draw_tab_bar(api, st.op_arg);
        api.commit();
        return 1;
    }
    draw_tab_bar(api, 0);
    if st.op_arg == 0 {
        api.draw_rect(8, 21, 112, 28, COLOR_FILL);
        api.clear_corners(8, 21, 112, 28);
        api.draw_bitmap_color(60, 24, 8, 8, &CUSTOM_ICONS[0], COLOR_FILL);
        let msg: &[u8] = if st.search_len > 0 {
            b"No Matches"
        } else {
            match st.filter {
                FILTER_FAVS => b"No Favorites",
                FILTER_ALL => b"No Channels",
                _ => b"Zone Empty",
            }
        };
        api.draw_text(64, 41, msg, FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
        api.draw_dotted_h(0, 127, 53, 2, COLOR_FILL);
        draw_key_code_badge(api, 2, 56, key::MENU, b"New Ch");
        draw_key_code_badge_right(api, 126, 56, key::STAR, b"Zones");
        api.commit();
        return 1;
    }

    let rec = &st.cur;
    api.draw_dotted_h(0, 127, 52, 2, COLOR_FILL);
    let mut fbuf = [b' '; 7];
    fmt_freq(api, rec.rx_frequency_hz, &mut fbuf);
    api.draw_text(2, 61, &fbuf, FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);

    let mut fl = [b' '; 6];
    let mut fp = 3usize;
    fl[0] = if rec.tx_frequency_hz == 0 || rec.tx_frequency_hz == rec.rx_frequency_hz {
        b'='
    } else if rec.tx_frequency_hz > rec.rx_frequency_hz { b'+' } else { b'-' };
    fl[1] = if rec.power_mw >= 4000 { b'H' } else if rec.power_mw >= 1500 { b'M' } else { b'L' };
    fl[2] = if (rec.flags & CH_FLAG_WIDE) != 0 { b'W' } else { b'N' };
    if rec.rx_subaudible != 0 || rec.tx_subaudible != 0 { fl[fp] = b'T'; fp += 1; }
    if (rec.flags & CH_FLAG_SKIP) != 0 { fl[fp] = b'S'; fp += 1; }
    if (rec.flags & CH_FLAG_TX_INHIBIT) != 0 { fl[fp] = b'X'; fp += 1; }
    api.draw_text(42, 61, &fl[..fp], FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);

    let mut ztmp = [0u8; 12];
    let ftag = filter_label(st, &mut ztmp);
    let n = ftag.len().min(5);
    let w = (n as u8) * 5 + 4;
    let x = 126 - w as i16;
    let fg = if st.filter != FILTER_ALL {
        api.fill_rect(x, 54, w, 8, COLOR_FILL);
        COLOR_CLEAR
    } else {
        api.draw_rect(x, 54, w, 8, COLOR_FILL);
        COLOR_FILL
    };
    api.draw_text(x + (w as i16) / 2, 60, &ftag[..n], FONT_TOMTHUMB, fg, ALIGN_CENTER);
    api.commit();
    1
}

krx_entry!(entry);
