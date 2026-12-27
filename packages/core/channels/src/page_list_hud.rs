//! P1 v2 Block 8 (`PAGE_LIST_HUD`): Calm Official Softbar (`M Tune` · `# More`), Empty State
//! & Framebuffer Commit (No Cramped Top Tabs).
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
        let (x, y) = if st.op_arg == 0 {
            (2i16, 10i16)
        } else {
            (22i16 + (st.slide_q4 >> 4), 30i16)
        };
        draw_ch_icon_raw(api, x, y, &st.cur, COLOR_FILL);
        api.commit();
        return 1;
    }
    if st.op_arg == 0 {
        api.draw_rect(10, 14, 108, 32, COLOR_FILL);
        api.clear_corners(10, 14, 108, 32);
        api.draw_bitmap_color(60, 18, 8, 8, &CUSTOM_ICONS[0], COLOR_FILL);
        let msg: &[u8] = if st.search_len > 0 {
            b"No Matches"
        } else if st.filter == FILTER_FAVS {
            b"No Favorites"
        } else {
            b"No Channels"
        };
        api.draw_text(64, 38, msg, FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
        if st.op_arg >= 10 {
        // Draw calm line-2 subtitle inside the Focus-Expand selected card
        let rec = &st.cur;
        let sx = st.slide_q4 >> 4;
        let cy = st.op_arg as i16;
        let mut sub = [b' '; 13];
        let mut fb = [b' '; 7];
        fmt_freq(api, rec.rx_frequency_hz, &mut fb);
        let mut i = 0usize;
        while i < 7 { sub[i] = fb[i]; i += 1; }
        sub[8] = if rec.tx_frequency_hz == 0 || rec.tx_frequency_hz == rec.rx_frequency_hz { b'=' }
            else if rec.tx_frequency_hz > rec.rx_frequency_hz { b'+' } else { b'-' };
        sub[10] = if rec.power_mw >= 4000 { b'H' } else if rec.power_mw >= 1500 { b'M' } else { b'L' };
        sub[11] = if (rec.flags & CH_FLAG_WIDE) != 0 { b'W' } else { b'N' };
        if rec_is_fav(rec) { sub[12] = b'*'; }
        api.draw_text(16 + sx, cy + 17, &sub, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
    }

    api.draw_dotted_h(0, 127, 53, 2, COLOR_FILL);
        draw_key_code_badge(api, 2, 56, key::MENU, b"New Ch");
        draw_key_code_badge_right(api, 126, 56, key::EXIT, b"Hub");
        api.commit();
        return 1;
    }

    if st.op_arg >= 10 {
        // Draw calm line-2 subtitle inside the Focus-Expand selected card
        let rec = &st.cur;
        let sx = st.slide_q4 >> 4;
        let cy = st.op_arg as i16;
        let mut sub = [b' '; 13];
        let mut fb = [b' '; 7];
        fmt_freq(api, rec.rx_frequency_hz, &mut fb);
        let mut i = 0usize;
        while i < 7 { sub[i] = fb[i]; i += 1; }
        sub[8] = if rec.tx_frequency_hz == 0 || rec.tx_frequency_hz == rec.rx_frequency_hz { b'=' }
            else if rec.tx_frequency_hz > rec.rx_frequency_hz { b'+' } else { b'-' };
        sub[10] = if rec.power_mw >= 4000 { b'H' } else if rec.power_mw >= 1500 { b'M' } else { b'L' };
        sub[11] = if (rec.flags & CH_FLAG_WIDE) != 0 { b'W' } else { b'N' };
        if rec_is_fav(rec) { sub[12] = b'*'; }
        api.draw_text(16 + sx, cy + 17, &sub, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
    }

    api.draw_dotted_h(0, 127, 53, 2, COLOR_FILL);
    draw_key_code_badge(api, 2, 56, key::MENU, b"Tune");
    draw_key_code_badge(api, 48, 56, key::HASH, b"More");
    draw_key_code_badge_right(api, 126, 56, key::EXIT, b"Hub");
    api.commit();
    1
}

krx_entry!(entry);
