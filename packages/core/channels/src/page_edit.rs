//! P1 v2 Block 13 (`PAGE_EDIT`): Native Farad Settings-Grade 4-Row Channel Editor.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    COLOR_CLEAR, COLOR_FILL, COLOR_INVERT, KrxApiTable, icon, krx_entry, nth_packed_slice,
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
    b"Name\0Symbol\0Favorite\0RX Freq\0Offset\0Mode\0Power\0Bandwidth\0Squelch\0Zone\0Scan Skip\0TX Lock\0BCLO\0Reverse\0Delete\0";
const ROW_ICONS: [u8; 15] = [
    icon::EDIT, icon::APPS, icon::STAR, icon::VFO, icon::SIGNAL, icon::SPECTRUM, icon::SIGNAL,
    icon::LEVELS, icon::LEVELS, icon::APPS, icon::SCAN, icon::LOCK, icon::SIGNAL, icon::VFO,
    icon::TRASH,
];

fn entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &*(arg as *const ChState) };
    let ch = &st.cur;

    let nl = name_len(&ch.name);
    let mut fb = [b' '; 7];
    fmt_freq(api, ch.rx_frequency_hz, &mut fb);
    let mut fs = 0usize;
    while fs < 3 && fb[fs] == b' ' { fs += 1; }

    let sq = [b'0' + ch.squelch_level.min(9)];
    let zi = ch_zone_idx(ch);
    let zn_len = if zi < st.zone_count { name_len(&st.zone_names[zi as usize]) } else { 0 };
    let z1 = zi + 1;
    let d1 = u8::from(z1 >= 10);
    let zfallback = [b'Z', b'0' + d1, b'0' + (z1 - if d1 != 0 { 10 } else { 0 })];
    let zone_lbl: &[u8] = if zn_len > 0 { &st.zone_names[zi as usize][..zn_len.min(8)] } else { &zfallback };
    let off_lbl: &[u8] = if ch.tx_frequency_hz == 0 || ch.tx_frequency_hz == ch.rx_frequency_hz {
        b"Simplex"
    } else if ch.tx_frequency_hz > ch.rx_frequency_hz { b"+Split" } else { b"-Split" };

    let mut row = 0u8;
    while row < 4 {
        let idx = st.edit_top + row;
        if idx >= ITEM_COUNT { break; }
        let y = 10 + (row as i16) * 13;
        let is_sel = idx == st.edit_sel;
        let mut flags = if is_sel { ROW_SELECTED } else { 0 };
        if matches!(idx, 0 | 1 | 3 | 4..=7 | 9) {
            flags |= ROW_CHEVRON;
        } else if is_sel && idx == 8 {
            flags |= ROW_OUTLINE;
            if ch.squelch_level > 0 { flags |= ROW_ARROW_LEFT; }
            if ch.squelch_level < 9 { flags |= ROW_ARROW_RIGHT; }
        }
        let val: &[u8] = match idx {
            0 => if nl > 0 { &ch.name[..nl.min(10)] } else { b"None" },
            1 => if has_kit_tag(ch) { b"Custom" } else { b"Auto" },
            2 => { flags |= ROW_TOGGLE | if rec_is_fav(ch) { ROW_TOGGLE_ON } else { 0 }; b"" }
            3 => &fb[fs..7],
            4 => off_lbl,
            5 => nth_packed_slice(MOD_NAMES, ch.modulation),
            6 => nth_packed_slice(PWR_NAMES, if ch.power_mw >= 4000 { 2 } else if ch.power_mw >= 1500 { 1 } else { 0 }),
            7 => nth_packed_slice(BW_NAMES, ch_bw_idx(ch)),
            8 => &sq,
            9 => zone_lbl,
            10..=13 => {
                let bit = match idx { 10 => CH_FLAG_SKIP, 11 => CH_FLAG_TX_INHIBIT, 12 => CH_FLAG_BCLO, _ => CH_FLAG_REVERSE };
                flags |= ROW_TOGGLE | if (ch.flags & bit) != 0 { ROW_TOGGLE_ON } else { 0 };
                b""
            }
            _ => b"Delete",
        };
        let ico = unsafe { *ROW_ICONS.get_unchecked(idx as usize) };
        api.draw_menu_item(y, nth_packed_slice(LABELS, idx), val, ico, flags);
        if idx == 1 && has_kit_tag(ch) {
            let mut bits = [0u8; 8];
            if api.read_file_at(KIT_PACK_PATH, 16u32 + ((ch.user_tag[4] as u32) << 3), &mut bits) == 8 {
                api.fill_rect(5, y + 2, 8, 8, if is_sel { COLOR_FILL } else { COLOR_CLEAR });
                api.draw_bitmap_color(5, y + 2, 8, 8, &bits, if is_sel { COLOR_INVERT } else { COLOR_FILL });
            }
        }
        row += 1;
    }
    api.draw_scrollbar(126, 9, 53, st.edit_top as u16, ITEM_COUNT as u16, 4);
    1
}

krx_entry!(entry);
