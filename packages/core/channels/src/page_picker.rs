//! P1 v2 Block 18 (`PAGE_PICKER`): Native `modald.dmn` Radio Picker Sheets for Channel Editor
//! (TX Offset, Modulation, TX Power, 4-Preset BK4829 Bandwidth, and Named Zones).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry};
use shared::*;

const OFF_SHEET: &[u8] = b"Simplex\0-600 kHz\0+600 kHz\0-5.0 MHz\0+5.0 MHz\0";
const PWR_SHEET: &[u8] = b"Low (0.5W)\0Mid (2W)\0High (5W)\0";
const BW_SHEET: &[u8] = b"Wide (25 kHz)\0Narrow (12.5k)\0VNar (6.25k)\0Open (40 kHz)\0";

#[inline(never)]
fn show_pick(api: &KrxApiTable, tag: u8, title: &[u8], items: &[u8], cur: u8) {
    api.show_sheet(tag, title, items, cur, true);
}

#[inline(never)]
fn open_picker(api: &KrxApiTable, st: &ChState) {
    let ch = &st.cur;
    match st.op_arg {
        4 => {
            let cur = if ch.tx_frequency_hz == 0 || ch.tx_frequency_hz == ch.rx_frequency_hz { 0 }
                else if ch.tx_frequency_hz == ch.rx_frequency_hz.saturating_sub(600_000) { 1 }
                else if ch.tx_frequency_hz == ch.rx_frequency_hz.saturating_add(600_000) { 2 }
                else if ch.tx_frequency_hz == ch.rx_frequency_hz.saturating_sub(5_000_000) { 3 }
                else { 4 };
            show_pick(api, MODAL_PICK_OFFSET, b"TX Offset", OFF_SHEET, cur);
        }
        5 => show_pick(api, MODAL_PICK_MODE, b"Modulation", MOD_NAMES, ch.modulation.min(10)),
        6 => {
            let cur = if ch.power_mw >= 4000 { 2 } else if ch.power_mw >= 1500 { 1 } else { 0 };
            show_pick(api, MODAL_PICK_POWER, b"TX Power", PWR_SHEET, cur);
        }
        7 => show_pick(api, MODAL_PICK_BW, b"Bandwidth", BW_SHEET, ch_bw_idx(ch)),
        9 => {
            let zc = st.zone_count.clamp(1, 10);
            let mut zbuf = [0u8; 96];
            let mut p = 0usize;
            let mut zi = 0u8;
            while zi < zc && p + 10 < zbuf.len() {
                let nl = name_len(&st.zone_names[zi as usize]);
                if nl > 0 {
                    let mut j = 0usize;
                    while j < nl && j < 9 { zbuf[p] = st.zone_names[zi as usize][j]; p += 1; j += 1; }
                } else {
                    zbuf[p] = b'Z'; p += 1;
                    zbuf[p] = b'1' + zi; p += 1;
                }
                zbuf[p] = 0; p += 1;
                zi += 1;
            }
            show_pick(api, MODAL_PICK_ZONE, b"Zone", &zbuf[..p], ch_zone_idx(ch).min(zc - 1));
        }
        _ => {}
    }
}

#[inline(never)]
fn apply_picker(st: &mut ChState) {
    let kind = st.op_arg >> 4;
    let val = st.op_arg & 0x0F;
    let ch = &mut st.cur;
    match kind {
        0 => {
            ch.tx_frequency_hz = match val {
                1 => ch.rx_frequency_hz.saturating_sub(600_000),
                2 => ch.rx_frequency_hz.saturating_add(600_000),
                3 => ch.rx_frequency_hz.saturating_sub(5_000_000),
                4 => ch.rx_frequency_hz.saturating_add(5_000_000),
                _ => ch.rx_frequency_hz,
            };
        }
        1 => ch.modulation = val.min(10),
        2 => {
            const MW: [u16; 3] = [500, 2000, 5000];
            ch.power_mw = MW[(val.min(2)) as usize];
        }
        3 => set_ch_bw(ch, val),
        4 => ch.zone_mask = 1u16 << val.min(15),
        _ => return,
    }
    st.edit_dirty = 1;
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    if cmd == 0 {
        open_picker(api, st);
    } else {
        apply_picker(st);
    }
    1
}

krx_entry!(entry);
