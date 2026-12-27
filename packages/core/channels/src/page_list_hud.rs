//! P1 v2 Block 9 (`PAGE_LIST_HUD`): Non-Redundant Selected-Card Metadata Line, Calm Softbar,
//! Empty State & Shared Icon Overlay Commit.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, key, krx_entry,
};
use shared::*;

#[inline(never)]
fn push_str(dst: &mut [u8], pos: &mut usize, src: &[u8]) {
    let mut i = 0usize;
    while i < src.len() && *pos < dst.len() {
        dst[*pos] = src[i];
        *pos += 1;
        i += 1;
    }
}

#[inline(never)]
fn draw_sel_meta(api: &KrxApiTable, st: &ChState, x: i16, y: i16, color: u8, align: i16) {
    let rec = &st.cur;
    let mut buf = [b' '; 20];
    let mut p = 0usize;
    let nl = name_len(&rec.name);

    // 1. Primary info on line 2: Frequency ONLY if channel has a name (never repeat freq!).
    //    If unnamed, show channel slot (`CH 001`) instead.
    if nl > 0 {
        let mut fb = [b' '; 7];
        fmt_freq(api, rec.rx_frequency_hz, &mut fb);
        let mut s = 0usize;
        while s < 3 && fb[s] == b' ' { s += 1; }
        push_str(&mut buf, &mut p, &fb[s..7]);
    } else {
        push_str(&mut buf, &mut p, b"CH ");
        let mut nb = [b'0'; 3];
        d3(st.sel + 1, &mut nb, true);
        push_str(&mut buf, &mut p, &nb);
    }

    // 2. Duplex offset only when split (simplex needs no noise!)
    if rec.tx_frequency_hz != 0 && rec.tx_frequency_hz != rec.rx_frequency_hz {
        push_str(&mut buf, &mut p, if rec.tx_frequency_hz > rec.rx_frequency_hz { b" +" } else { b" -" });
    }

    // 3. Human-readable power (`0.5W` / `2W` / `5W`)
    let pwr: &[u8] = if rec.power_mw >= 4000 {
        b" 5W"
    } else if rec.power_mw >= 1500 {
        b" 2W"
    } else {
        b" .5W"
    };
    push_str(&mut buf, &mut p, pwr);

    // 4. Meaningful status badge (Tone / Skip / Bandwidth when unnamed)
    if rec.rx_subaudible != 0 || rec.tx_subaudible != 0 {
        push_str(&mut buf, &mut p, b" TONE");
    } else if (rec.flags & CH_FLAG_SKIP) != 0 {
        push_str(&mut buf, &mut p, b" SKIP");
    } else if nl == 0 {
        push_str(&mut buf, &mut p, if (rec.flags & CH_FLAG_WIDE) != 0 { b" 25k" } else { b" 12.5" });
    }
    if rec_is_fav(rec) {
        push_str(&mut buf, &mut p, b" *");
    }

    api.draw_text(x, y, &buf[..p], FONT_TOMTHUMB, color, align);
}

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
        api.draw_dotted_h(0, 127, 53, 2, COLOR_FILL);
        kb(api, 2, key::MENU, b"New Ch");
        kb(api, 88, key::EXIT, b"Hub");
        api.commit();
        return 1;
    }

    if st.op_arg == 2 {
        // Hero Card centered subtitle (no redundant frequency!)
        draw_sel_meta(api, st, 64 + (st.slide_q4 >> 4), 44, COLOR_FILL, ALIGN_CENTER);
    } else if st.op_arg >= 10 {
        // Focus-Expand card line-2 subtitle (inverted inside selected card)
        draw_sel_meta(api, st, 16 + (st.slide_q4 >> 4), (st.op_arg as i16) + 17, COLOR_CLEAR, ALIGN_LEFT);
    }

    api.draw_dotted_h(0, 127, 53, 2, COLOR_FILL);
    kb(api, 2, key::MENU, b"Tune");
    kb(api, 48, key::HASH, b"More");
    kb(api, 88, key::EXIT, b"Hub");
    api.commit();
    1
}

krx_entry!(entry);
