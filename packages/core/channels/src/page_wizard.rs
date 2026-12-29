//! P1 v2 Block 9 (`PAGE_WIZARD`): Streamlined Native Farad `13 px` New Channel Form.
//!
//! Replaces the legacy 5-step drop-shadow wizard with a crisp, single-screen Farad
//! Settings-style `draw_menu_item` form pre-filled from active VFO:
//! 1-tap instant `Save Channel` at row 0, or quick inline tweaks of Freq, Name, Mode,
//! Power, Offset, Zone, Symbol, and Favorite.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{COLOR_CLEAR, KrxApiTable, krx_entry, nth_packed_slice};
use shared::*;

const ROW_SELECTED: u8 = 1 << 0;
const ROW_CHEVRON: u8 = 1 << 1;
const ROW_TOGGLE: u8 = 1 << 3;
const ROW_TOGGLE_ON: u8 = 1 << 4;

const FORM_COUNT: u8 = 9;
const FORM_LABELS: &[u8] =
    b"Save Channel\0RX Freq\0Name\0Mode\0Power\0Offset\0Zone\0Symbol\0Favorite\0";

fn entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &*(arg as *const ChState) };
    let ch = &st.cur;
    let top = st.wiz_sub.min(FORM_COUNT.saturating_sub(4));

    let mut row = 0u8;
    while row < 4 {
        let idx = top + row;
        if idx >= FORM_COUNT { break; }
        let y = 10 + (row as i16) * 13;
        let is_sel = idx == st.wiz_step;
        let mut flags = u8::from(is_sel);
        let mut fb = [b' '; 7];
        let mut zb = [b'Z', b'1'];
        let val: &[u8] = match idx {
            0 => {
                flags |= ROW_CHEVRON;
                b"Save"
            }
            1 => {
                flags |= ROW_CHEVRON;
                fmt_freq(api, ch.rx_frequency_hz, &mut fb);
                let mut s = 0usize;
                while s < 2 && fb[s] == b' ' { s += 1; }
                &fb[s..7]
            }
            2 => {
                flags |= ROW_CHEVRON;
                let nl = name_len(&ch.name);
                if nl > 0 { &ch.name[..nl.min(10)] } else { b"Unnamed" }
            }
            3 => nth_packed_slice(MOD_NAMES, ch.modulation),
            4 => nth_packed_slice(
                PWR_NAMES,
                if ch.power_mw >= 4000 { 2 } else if ch.power_mw >= 1500 { 1 } else { 0 },
            ),
            5 => {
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
                let zi = (ch.zone_mask.trailing_zeros() as usize).min(15);
                let nl = if zi < st.zone_count as usize { name_len(&st.zone_names[zi]) } else { 0 };
                if nl > 0 {
                    &st.zone_names[zi][..nl.min(10)]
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
        api.draw_menu_item(y, nth_packed_slice(FORM_LABELS, idx), val, 0xFF, flags);
        row += 1;
    }

    api.fill_rect(0, 0, 128, 9, COLOR_CLEAR);
    api.draw_scrollbar(126, 9, 53, top as u16, FORM_COUNT as u16, 4);
    1
}

krx_entry!(entry);
