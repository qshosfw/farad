//! P1 v2 Block 11 (`PAGE_EDIT`): Channel Editor Rows `0..=11` (Identity, Freq, RF & Tones).
//! Queues `PAGE_EDIT_EXT` whenever any visible row is in `12..=23`.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, icon, krx_entry, nth_packed_slice};
use shared::*;

const ROW_CHEVRON: u8 = 1 << 1;
const ROW_TOGGLE: u8 = 1 << 3;
const ROW_TOGGLE_ON: u8 = 1 << 4;

const LABELS: &[u8] = b"Name\0Symbol\0Favorite\0RX Freq\0TX Freq\0Offset\0Mode\0Power\0BW\0Step\0TX Tone\0RX Tone\0";
const ROW_ICONS: [u8; 12] = [
    icon::EDIT, icon::APPS, icon::STAR, icon::VFO, icon::VFO, icon::SIGNAL,
    icon::SPECTRUM, icon::SIGNAL, icon::LEVELS, icon::LEVELS, icon::BELL, icon::BELL,
];

#[inline(never)]
fn fmt_tone(api: &KrxApiTable, raw: u16, out: &mut [u8; 7]) -> usize {
    if raw == 0 {
        out[0] = b'O'; out[1] = b'f'; out[2] = b'f';
        return 3;
    }
    if (raw & 0x8000) != 0 {
        let c = raw & 0x03FF;
        out[0] = b'D';
        out[1] = b'0' + (((c >> 6) & 7) as u8);
        out[2] = b'0' + (((c >> 3) & 7) as u8);
        out[3] = b'0' + ((c & 7) as u8);
        out[4] = if (raw & 0x4000) != 0 { b'I' } else { b'N' };
        return 5;
    }
    let mut rem = 0u32;
    let w = api.udivmod_rem((raw & 0x3FFF) as u32, 10, &mut rem) as u16;
    d3(w, &mut out[0..3], false);
    out[3] = b'.';
    out[4] = b'0' + (rem as u8);
    let mut s = 0usize;
    while s < 2 && out[s] == b' ' { s += 1; }
    let mut i = 0usize;
    while s + i < 5 { out[i] = out[s + i]; i += 1; }
    i
}

fn entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    let ch = &st.cur;

    let nl = name_len(&ch.name);
    let mut fb_u = core::mem::MaybeUninit::<[u8; 7]>::uninit();
    let mut sym_y: u8 = 0;
    let mut need_ext = false;

    let mut row = 0u8;
    while row < 4 {
        let idx = st.edit_top + row;
        if idx >= 24 { break; }
        if idx >= 12 {
            need_ext = true;
            row += 1;
            continue;
        }
        let y = 10 + (row as i16) * 13;
        let is_sel = idx == st.edit_sel;
        let mut flags = u8::from(is_sel) | if idx != 2 { ROW_CHEVRON } else { 0 };
        let fb = unsafe { &mut *fb_u.as_mut_ptr() };
        let val: &[u8] = match idx {
            0 => if nl > 0 { &ch.name[..nl.min(10)] } else { b"None" },
            1 => if has_kit_tag(ch) || (has_user_tag(ch) && rec_icon_raw(ch) != 0) { b"Custom" } else { b"Auto" },
            2 => { flags |= ROW_TOGGLE | if rec_is_fav(ch) { ROW_TOGGLE_ON } else { 0 }; b"" }
            3 | 4 => {
                let hz = if idx == 4 && ch.tx_frequency_hz != 0 { ch.tx_frequency_hz } else { ch.rx_frequency_hz };
                fmt_freq(api, hz, fb);
                let mut fs = 0usize;
                while fs < 3 && fb[fs] == b' ' { fs += 1; }
                &fb[fs..7]
            }
            5 => if ch.tx_frequency_hz == 0 || ch.tx_frequency_hz == ch.rx_frequency_hz {
                b"Simplex"
            } else if ch.tx_frequency_hz > ch.rx_frequency_hz { b"+Split" } else { b"-Split" },
            6 => nth_packed_slice(MOD_NAMES, ch.modulation),
            7 => nth_packed_slice(PWR_NAMES, if ch.power_mw >= 4000 { 2 } else if ch.power_mw >= 1500 { 1 } else { 0 }),
            8 => nth_packed_slice(BW_NAMES, ch_bw_idx(ch)),
            9 => nth_packed_slice(STEP_NAMES, ch_step_idx(ch.step_hz_x10)),
            _ => {
                let n = fmt_tone(api, if idx == 10 { ch.tx_subaudible } else { ch.rx_subaudible }, fb);
                &fb[..n]
            }
        };
        let ico = unsafe { *ROW_ICONS.get_unchecked(idx as usize) };
        api.draw_menu_item(y, nth_packed_slice(LABELS, idx), val, ico, flags);
        if idx == 1 && (has_kit_tag(ch) || (has_user_tag(ch) && rec_icon_raw(ch) != 0)) {
            sym_y = (y as u8) | if is_sel { 0x80 } else { 0 };
        }
        row += 1;
    }
    api.draw_scrollbar(126, 9, 53, st.edit_top as u16, 24, 4);
    if need_ext {
        queue_blk(st, PAGE_EDIT_EXT, CMD_RENDER, 0);
    }
    if sym_y != 0 {
        queue_blk(st, PAGE_LIST_HUD, CMD_SUB_ACTION, sym_y);
    }
    1
}

krx_entry!(entry);
