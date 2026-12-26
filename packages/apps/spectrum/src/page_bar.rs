//! Block 10: Graphical S-Meter Live Monitor HUD (S1..S9 + CTCSS + Log), Soft Bar & Scale.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    krx_entry, nth_packed_slice,
};
use shared::*;

fn block_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &*(param as *const State) };

    if st.monitoring != 0 {
        api.fill_rect(0, 41, 128, 23, COLOR_CLEAR);
        api.draw_rect(1, 42, 126, 21, COLOR_FILL);
        api.clear_corners(1, 42, 126, 21);
        let dbm = st.mon_rssi;
        let s_unit = api.udivmod((dbm + 127).max(0) as u32, 6).min(9) as u8;

        // Top row: S-unit + dBm + CTCSS on left, Speaker/Mute icon + 9-seg S-meter on right
        let mut mbuf = [0u8; 22];
        let mut mp = copy_bytes(&mut mbuf, 0, b"S");
        mbuf[mp] = b'0' + s_unit;
        mp += 1;
        mp = copy_bytes(&mut mbuf, mp, b" ");
        mp = push_i16(&mut mbuf, mp, dbm);
        if st.mon_ctcss >= 600 {
            let (q, r) = kern_sdk::div_rem_10_u16(st.mon_ctcss);
            mp = copy_bytes(&mut mbuf, mp, b" CT");
            mp = push_i16(&mut mbuf, mp, q as i16);
            if mp + 2 < mbuf.len() {
                mbuf[mp] = b'.';
                mbuf[mp + 1] = b'0' + r;
                mp += 2;
            }
        } else {
            mp = copy_bytes(&mut mbuf, mp, b"dB");
        }
        api.draw_text(5, 50, &mbuf[..mp], FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);

        // Crisp 8x7 Speaker / Muted-Speaker symbol (x = 74, y = 44)
        const SPK_ON: [u8; 7] = [0x12, 0x31, 0xF5, 0xF5, 0xF5, 0x31, 0x12];
        const SPK_MUTE: [u8; 7] = [0x10, 0x35, 0xF2, 0xF5, 0xF0, 0x30, 0x10];
        api.draw_bitmap_color(
            74,
            44,
            8,
            7,
            if st.muted != 0 { &SPK_MUTE } else { &SPK_ON },
            COLOR_FILL,
        );

        // 9-segment graphical S-Meter bar (x = 86..121, y = 45..50)
        let mut seg = 0u8;
        while seg < 9 {
            let sx = 86 + (seg as i16) * 4;
            let sh = 2 + (seg >> 2);
            let sy = 50 - (sh as i16);
            if seg < s_unit {
                api.fill_rect(sx, sy, 3, sh, COLOR_FILL);
            } else {
                api.fill_rect(sx, 49, 3, 1, COLOR_FILL);
            }
            seg += 1;
        }

        // Clean horizontal separator + Farad soft-key badges (y = 54..61, baseline y+5 = 59)
        api.fill_rect(2, 52, 124, 1, COLOR_FILL);
        api.draw_key_badge(4, 54, b"0", if st.muted != 0 { b"Unmt" } else { b"Mute" });
        api.draw_key_badge(46, 54, b"7", b"Skip");
        api.draw_key_badge(86, 54, b"EX", b"Scan");
    } else if st.cfg.show_scale == 2 {
        api.fill_rect(0, 55, 128, 9, COLOR_CLEAR);
        api.fill_rect(0, 55, 128, 1, COLOR_FILL);
        api.draw_key_badge(2, 57, b"OK", b"Hear");
        api.draw_key_badge(45, 57, b"*", b"View");
        api.draw_key_badge(85, 57, b"#", b"Menu");
    } else if st.cfg.show_scale == 1 {
        api.fill_rect(0, 55, 128, 9, COLOR_CLEAR);
        api.fill_rect(0, 55, 128, 1, COLOR_FILL);
        let mut sbuf = [0u8; 12];
        let l1 = fmt_freq_mhz(api, start_hz(st), &mut sbuf);
        api.draw_text(2, 62, &sbuf[..l1], FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
        let l2 = fmt_freq_mhz(api, start_hz(st) + span_hz(st), &mut sbuf);
        api.draw_text(126, 62, &sbuf[..l2], FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);

        // Centered passband bandwidth readout
        api.draw_text(
            64,
            62,
            nth_packed_slice(b"6.25k\012.5k\025k\050k\0", st.cfg.bw_idx.min(3)),
            FONT_TOMTHUMB,
            COLOR_FILL,
            ALIGN_CENTER,
        );
    }

    if st.view_wipe < 12 {
        api.fill_rect_dither(0, 8, 128, 56, (16 - st.view_wipe) << 4);
    }
    0
}

krx_entry!(block_entry);
