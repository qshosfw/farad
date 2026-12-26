//! P1 v2 Block 7 (`PAGE_EDIT`): Live Custom Icon Header + 15-Field Canonical Channel Editor Renderer.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, icon, krx_entry,
    nth_packed_slice,
};
use shared::*;

const ROW_SELECTED: u8 = 1 << 0;
const ROW_CHEVRON: u8 = 1 << 1;
const ROW_OUTLINE: u8 = 1 << 2;
const ROW_TOGGLE: u8 = 1 << 3;
const ROW_TOGGLE_ON: u8 = 1 << 4;
const ROW_ARROW_LEFT: u8 = 1 << 5;
const ROW_ARROW_RIGHT: u8 = 1 << 6;

const ITEM_COUNT: u8 = 15;
const LABELS: &[u8] =
    b"Name\0Icon\0Fav\0RX Freq\0Offset\0Mode\0Power\0Width\0Squelch\0Zones\0Skip\0TX Lock\0BCLO\0Reverse\0Delete\0";
const ROW_ICONS: [u8; 15] = [
    icon::EDIT, icon::APPS, icon::STAR, icon::VFO, icon::VFO, icon::VFO, icon::SIGNAL,
    icon::SIGNAL, icon::LEVELS, icon::APPS, icon::SCAN, icon::LOCK, icon::SIGNAL, icon::VFO,
    icon::TRASH,
];

fn entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &*(arg as *const ChState) };
    api.clear();
    let ch = &st.cur;

    let ico = effective_icon(ch) as usize;
    api.draw_bitmap_color(2, 10, 8, 8, &CUSTOM_ICONS[ico & 15], COLOR_FILL);
    let nl = name_len(&ch.name);
    let mut fb = [b' '; 7];
    fmt_freq(api, ch.rx_frequency_hz, &mut fb);
    if nl > 0 {
        api.draw_text(13, 16, &ch.name[..nl.min(14)], FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    } else {
        api.draw_text(13, 16, &fb, FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    }
    if st.edit_dirty != 0 {
        api.draw_text(124, 16, b"*", FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);
    }
    api.draw_dotted_h(0, 127, 19, 2, COLOR_FILL);

    let sq = [b'0' + ch.squelch_level.min(9)];
    let zm = (ch.zone_mask & 15) as u8;
    let zb = [if zm < 10 { b'0' + zm } else { b'A' + zm - 10 }];
    let off_lbl: &[u8] = if ch.tx_frequency_hz == 0 || ch.tx_frequency_hz == ch.rx_frequency_hz {
        b"SX"
    } else if ch.tx_frequency_hz > ch.rx_frequency_hz { b"+SPL" } else { b"-SPL" };

    let mut row = 0u8;
    while row < 3 {
        let idx = st.edit_top + row;
        if idx >= ITEM_COUNT { break; }
        let y = 22 + (row as i16) * 13;
        let is_sel = idx == st.edit_sel;
        let mut flags = if is_sel { ROW_SELECTED } else { 0 };
        if matches!(idx, 0 | 1 | 3) {
            flags |= ROW_CHEVRON;
        } else if is_sel && matches!(idx, 4..=9) {
            flags |= ROW_OUTLINE;
            if idx != 8 || ch.squelch_level > 0 { flags |= ROW_ARROW_LEFT; }
            if idx != 8 || ch.squelch_level < 9 { flags |= ROW_ARROW_RIGHT; }
        }
        let val: &[u8] = match idx {
            0 => if nl > 0 { &ch.name[..nl.min(10)] } else { b"-" },
            1 => nth_packed_slice(ICON_NAMES, rec_icon_raw(ch)),
            2 => { flags |= ROW_TOGGLE | if rec_is_fav(ch) { ROW_TOGGLE_ON } else { 0 }; b"" }
            3 => &fb,
            4 => off_lbl,
            5 => nth_packed_slice(MOD_NAMES, ch.modulation),
            6 => nth_packed_slice(PWR_NAMES, if ch.power_mw >= 4000 { 2 } else if ch.power_mw >= 1500 { 1 } else { 0 }),
            7 => nth_packed_slice(BW_NAMES, u8::from((ch.flags & CH_FLAG_WIDE) == 0)),
            8 => &sq,
            9 => &zb,
            10..=13 => {
                let bit = match idx { 10 => CH_FLAG_SKIP, 11 => CH_FLAG_TX_INHIBIT, 12 => CH_FLAG_BCLO, _ => CH_FLAG_REVERSE };
                flags |= ROW_TOGGLE | if (ch.flags & bit) != 0 { ROW_TOGGLE_ON } else { 0 };
                b""
            }
            _ => b"DEL",
        };
        let ico = unsafe { *ROW_ICONS.get_unchecked(idx as usize) };
        api.draw_menu_item(y, nth_packed_slice(LABELS, idx), val, ico, flags);
        row += 1;
    }
    api.draw_scrollbar(125, 22, 39, st.edit_top as u16, ITEM_COUNT as u16, 3);
    api.commit();
    1
}

krx_entry!(entry);
