//! P1 v2 Block 9 (`PAGE_WIZARD`): 5-Step Guided New Channel Creation Wizard Renderer.
//! Animated step progress bar, elevation card, live preview & official model-agnostic softbar.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB,
    KrxApiTable, key, krx_entry, nth_packed_slice,
};
use shared::*;

const STEP_TITLES: &[u8] = b"1.Freq\02.Name\03.Icon\04.RF\05.Save\0";

#[inline(never)]
fn wiz_row(api: &KrxApiTable, x: i16, y: i16, sel: bool, lbl: &[u8], val: &[u8]) {
    let fg = if sel {
        api.fill_rect(x + 3, y - 6, 110, 8, COLOR_FILL);
        COLOR_CLEAR
    } else {
        COLOR_FILL
    };
    api.draw_text(x + 6, y, lbl, FONT_TOMTHUMB, fg, ALIGN_LEFT);
    api.draw_text(x + 110, y, val, FONT_TOMTHUMB, fg, ALIGN_RIGHT);
}

fn entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &*(arg as *const ChState) };
    api.clear();
    let ch = &st.cur;
    let sx = st.slide_q4 >> 4;

    api.draw_text(4, 15, nth_packed_slice(STEP_TITLES, st.wiz_step), FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    let mut i = 0u8;
    while i < 5 {
        let px = 86 + (i as i16) * 8;
        if i <= st.wiz_step { api.fill_rect(px, 11, 6, 3, COLOR_FILL); }
        else { api.draw_rect(px, 11, 6, 3, COLOR_FILL); }
        i += 1;
    }

    let cx = 6 + sx;
    let cy = 18i16;
    api.fill_rect(cx + 2, cy + 2, 116, 32, COLOR_FILL);
    api.fill_rect(cx, cy, 116, 32, COLOR_CLEAR);
    api.draw_rect(cx, cy, 116, 32, COLOR_FILL);

    match st.wiz_step {
        0 | 1 => {
            let mut fb = [b' '; 7];
            let nl = name_len(&ch.name);
            let (big, sub): (&[u8], &[u8]) = if st.wiz_step == 0 {
                fmt_freq(api, ch.rx_frequency_hz, &mut fb);
                (&fb, b"MHz")
            } else {
                (if nl > 0 { &ch.name[..nl.min(12)] } else { b"Unnamed" }, b"M:Type")
            };
            api.draw_text(cx + 58, cy + 16, big, FONT_MUMATRIX, COLOR_FILL, ALIGN_CENTER);
            api.draw_text(cx + 58, cy + 27, sub, FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
        }
        2 => {
            api.draw_rect(cx + 10, cy + 6, 20, 20, COLOR_FILL);
            let lbl: &[u8] = if has_kit_tag(ch) { b"Custom" } else if rec_icon_raw(ch) == 0 { b"Auto" } else { b"Preset" };
            api.draw_text(cx + 38, cy + 14, lbl, FONT_MUMATRIX, COLOR_FILL, ALIGN_LEFT);
            api.draw_text(cx + 38, cy + 25, b"M: Symbols", FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
        }
        3 => {
            let m = nth_packed_slice(MOD_NAMES, ch.modulation);
            let p = nth_packed_slice(PWR_NAMES, if ch.power_mw >= 4000 { 2 } else if ch.power_mw >= 1500 { 1 } else { 0 });
            let o: &[u8] = if ch.tx_frequency_hz == 0 || ch.tx_frequency_hz == ch.rx_frequency_hz { b"SX" }
                else if ch.tx_frequency_hz > ch.rx_frequency_hz { b"+600k" } else { b"-600k" };
            wiz_row(api, cx, cy + 10, st.wiz_sub == 0, b"Mode", m);
            wiz_row(api, cx, cy + 19, st.wiz_sub == 1, b"Power", p);
            wiz_row(api, cx, cy + 28, st.wiz_sub == 2, b"Offset", o);
        }
        _ => {
            let zm = (ch.zone_mask & 15) as u8;
            let zb = [b'Z', if zm < 10 { b'0' + zm } else { b'A' + zm - 10 }];
            wiz_row(api, cx, cy + 12, st.wiz_sub == 0, b"Zone", &zb);
            wiz_row(api, cx, cy + 24, st.wiz_sub == 1, b"Action", b"Create!");
        }
    }

    api.draw_dotted_h(0, 127, 53, 2, COLOR_FILL);
    kb(api, 2, key::STAR, b"Prev");
    kb(api, 42, key::HASH, b"Next");
    kb(api, 86, key::MENU, if st.wiz_step == 4 { b"Save" } else { b"Edit" });
    if st.wiz_step == 2 {
        let st_m = unsafe { &mut *(arg as *mut ChState) };
        queue_blk(st_m, PAGE_LIST_HUD, CMD_SUB_ACTION, 1);
    } else {
        api.commit();
    }
    1
}

krx_entry!(entry);
