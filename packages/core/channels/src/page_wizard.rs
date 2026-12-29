//! P1 v2 Block 9 (`PAGE_WIZARD`): Flagship Farad New Channel Composer.
//!
//! Top live preview strip (`145.500 FM · Unnamed` + power/offset) above 3 crisp `13 px`
//! Farad Settings-style `draw_menu_item` rows with self-contained 8×8 icons and 1-tap Save.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry,
    nth_packed_slice,
};
use shared::*;

const ROW_SELECTED: u8 = 1 << 0;
const ROW_CHEVRON: u8 = 1 << 1;
const ROW_TOGGLE: u8 = 1 << 3;
const ROW_TOGGLE_ON: u8 = 1 << 4;

const FORM_COUNT: u8 = 9;
const FORM_LABELS: &[u8] =
    b"Save Channel\0RX Frequency\0Channel Name\0Modulation\0TX Power\0Repeater Offset\0Zone\0Symbol\0Favorite\0";

const FORM_ICONS: [[u8; 8]; 9] = [
    [0x00, 0x02, 0x06, 0x8C, 0xD8, 0x70, 0x20, 0x00], // 0: Save (check)
    [0x00, 0x10, 0x38, 0x54, 0x92, 0x10, 0x10, 0x00], // 1: Freq (wave/tune)
    [0x7E, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00], // 2: Name (T)
    [0x00, 0x18, 0x24, 0x42, 0x81, 0x24, 0x18, 0x00], // 3: Mode (signal)
    [0x0C, 0x18, 0x30, 0x7E, 0x0C, 0x18, 0x30, 0x20], // 4: Power (bolt)
    [0x18, 0x18, 0x7E, 0x18, 0x18, 0x00, 0x7E, 0x00], // 5: Offset (+/-)
    [0x70, 0xFF, 0x81, 0x81, 0x81, 0x81, 0xFF, 0x00], // 6: Zone (folder)
    [0x3C, 0x42, 0x99, 0x81, 0xA5, 0x99, 0x42, 0x3C], // 7: Symbol
    [0x10, 0x10, 0x38, 0xFE, 0x7C, 0x38, 0x6C, 0x44], // 8: Favorite (star)
];

fn entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &*(arg as *const ChState) };
    let ch = &st.cur;
    let top = st.wiz_sub.min(FORM_COUNT.saturating_sub(3));

    // Top live preview strip (y = 9..21): shows live Frequency, Mode, and Name as you edit
    api.draw_rect(2, 9, 124, 12, COLOR_FILL);
    api.clear_corners(2, 9, 124, 12);
    let mut fb = [b' '; 7];
    fmt_freq(api, ch.rx_frequency_hz, &mut fb);
    let mut fs = 0usize;
    while fs < 2 && fb[fs] == b' ' { fs += 1; }
    api.draw_text(6, 17, &fb[fs..7], FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    let nl = name_len(&ch.name);
    let pname: &[u8] = if nl > 0 { &ch.name[..nl.min(10)] } else { b"New Memory" };
    api.draw_text(44, 17, pname, FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    api.draw_text(122, 17, nth_packed_slice(MOD_NAMES, ch.modulation), FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);

    let mut row = 0u8;
    while row < 3 {
        let idx = top + row;
        if idx >= FORM_COUNT { break; }
        let y = 23 + (row as i16) * 13;
        let is_sel = idx == st.wiz_step;
        let mut flags = u8::from(is_sel);
        let mut zb = [b'Z', b'1'];
        let val: &[u8] = match idx {
            0 => {
                flags |= ROW_CHEVRON;
                b"Save"
            }
            1 => {
                flags |= ROW_CHEVRON;
                &fb[fs..7]
            }
            2 => {
                flags |= ROW_CHEVRON;
                if nl > 0 { &ch.name[..nl.min(9)] } else { b"Set" }
            }
            3 => {
                flags |= ROW_CHEVRON;
                nth_packed_slice(MOD_NAMES, ch.modulation)
            }
            4 => {
                flags |= ROW_CHEVRON;
                nth_packed_slice(
                    PWR_NAMES,
                    if ch.power_mw >= 4000 { 2 } else if ch.power_mw >= 1500 { 1 } else { 0 },
                )
            }
            5 => {
                flags |= ROW_CHEVRON;
                if ch.tx_frequency_hz == 0 || ch.tx_frequency_hz == ch.rx_frequency_hz {
                    b"Simplex"
                } else if ch.tx_frequency_hz > ch.rx_frequency_hz {
                    if ch.tx_frequency_hz - ch.rx_frequency_hz >= 2_000_000 { b"+5.0M" } else { b"+600k" }
                } else if ch.rx_frequency_hz - ch.tx_frequency_hz >= 2_000_000 {
                    b"-5.0M"
                } else {
                    b"-600k"
                }
            }
            6 => {
                flags |= ROW_CHEVRON;
                let zi = (ch.zone_mask.trailing_zeros() as usize).min(15);
                let znl = if zi < st.zone_count as usize { name_len(&st.zone_names[zi]) } else { 0 };
                if znl > 0 {
                    &st.zone_names[zi][..znl.min(9)]
                } else {
                    zb[1] = if zi < 9 { b'1' + zi as u8 } else { b'A' + (zi - 9) as u8 };
                    &zb
                }
            }
            7 => {
                flags |= ROW_CHEVRON;
                if has_kit_tag(ch) { b"Custom" } else if rec_icon_raw(ch) == 0 { b"Auto" } else { b"Preset" }
            }
            _ => {
                flags |= ROW_TOGGLE | if rec_is_fav(ch) { ROW_TOGGLE_ON } else { 0 };
                b""
            }
        };
        api.draw_menu_item(y, nth_packed_slice(FORM_LABELS, idx), val, 0xFE, flags);
        api.draw_bitmap_color(
            5,
            y + 2,
            8,
            8,
            &FORM_ICONS[idx as usize],
            if is_sel { COLOR_CLEAR } else { COLOR_FILL },
        );
        row += 1;
    }

    api.draw_scrollbar(126, 23, 39, top as u16, FORM_COUNT as u16, 3);
    1
}

krx_entry!(entry);
