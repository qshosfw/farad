//! Block 10: Graphical S-Meter Live Monitor HUD (S1..S9 + CTCSS + Log), Soft Bar & Scale.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    krx_entry, nth_packed_slice,
};
use shared::*;

#[inline(never)]
fn cp(dst: &mut [u8], off: usize, src: &[u8]) -> usize {
    copy_bytes(dst, off, src)
}

#[inline(never)]
fn ftxt(api: &KrxApiTable, x: i16, s: &[u8], align: i16) {
    api.draw_text(x, 63, s, FONT_TOMTHUMB, COLOR_FILL, align);
}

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
        let mut mp = cp(&mut mbuf, 0, b"S");
        mbuf[mp] = b'0' + s_unit;
        mp += 1;
        mp = cp(&mut mbuf, mp, b" ");
        mp = push_i16(&mut mbuf, mp, dbm);
        if st.mon_ctcss >= 600 {
            let (q, r) = kern_sdk::div_rem_10_u16(st.mon_ctcss);
            mp = cp(&mut mbuf, mp, b" CT");
            mp = push_i16(&mut mbuf, mp, q as i16);
            if mp + 2 < mbuf.len() {
                mbuf[mp] = b'.';
                mbuf[mp + 1] = b'0' + r;
                mp += 2;
            }
        } else {
            mp = cp(&mut mbuf, mp, b"dB");
        }
        api.draw_text(5, 50, &mbuf[..mp], FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);

        // Crisp 8x7 Speaker / Muted-Speaker symbol (x = 74, y = 44)
        const SPK_ON: [u8; 7] = [0x12, 0x31, 0xF5, 0xF5, 0xF5, 0x31, 0x12];
        const SPK_MUTE: [u8; 7] = [0x10, 0x30, 0xF5, 0xF2, 0xF5, 0x30, 0x10];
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
            let (by, bh) = if seg < s_unit {
                (50 - (sh as i16), sh)
            } else {
                (49, 1)
            };
            api.fill_rect(sx, by, 3, bh, COLOR_FILL);
            seg += 1;
        }

        // Clean horizontal separator + Farad soft-key badges (y = 54..61, baseline y+5 = 59)
        api.fill_rect(2, 52, 124, 1, COLOR_FILL);
        api.draw_key_badge(4, 54, b"0", if st.muted != 0 { b"Unmt" } else { b"Mute" });
        api.draw_key_badge(46, 54, b"7", b"Skip");
        api.draw_key_badge(86, 54, b"EX", b"Scan");
    } else if st.cfg.show_scale != 0 {
        api.fill_rect(0, 55, 128, 9, COLOR_CLEAR);
        api.fill_rect(0, 55, 128, 1, COLOR_FILL);
        if st.cfg.show_scale == 2 {
            api.draw_key_badge(2, 57, b"M", b"Hear");
            api.draw_key_badge(45, 57, b"*", b"View");
            api.draw_key_badge(85, 57, b"#", b"Menu");
        } else {
            let mut sbuf = [0u8; 12];
            let l2 = if st.cfg.scan_mode == SCAN_MEM {
                let p0 = cp(&mut sbuf, 0, b"CH");
                let p = push_i16(&mut sbuf, p0, (st.cur_bin as i16) + 1);
                ftxt(api, 2, &sbuf[..p], ALIGN_LEFT);
                let p1 = push_i16(&mut sbuf, 0, st.ch_count as i16);
                cp(&mut sbuf, p1, b"CH")
            } else {
                let sp = span_hz(st);
                let lo = if st.cfg.scan_mode == SCAN_BAND && st.band_end_hz > st.band_start_hz {
                    st.band_start_hz
                } else {
                    st.center_hz.saturating_sub(sp >> 1)
                };
                let n1 = fmt_freq_mhz(api, lo, &mut sbuf);
                ftxt(api, 2, &sbuf[..n1], ALIGN_LEFT);
                fmt_freq_mhz(api, lo.saturating_add(sp), &mut sbuf)
            };
            ftxt(api, 126, &sbuf[..l2], ALIGN_RIGHT);

            // Dynamic center readout: Saved Channel Name > Active Bandplan > Passband BW
            let center_lbl: &[u8] = if st.cur_ch_name[0] != 0 || st.band_name[0] != 0 {
                let raw: &[u8] = if st.cur_ch_name[0] != 0 {
                    &st.cur_ch_name
                } else {
                    &st.band_name
                };
                cstr(raw)
            } else {
                nth_packed_slice(b"6.25k\012.5k\025k\050k\0", st.cfg.bw_idx & 3)
            };
            ftxt(api, 64, center_lbl, ALIGN_CENTER);
        }
    }
    0
}

krx_entry!(block_entry);
