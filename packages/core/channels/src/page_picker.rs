//! P1 v2 Block 18 (`PAGE_PICKER`): Native `modald.dmn` Radio Picker Sheets for Channel Editor
//! (TX Offset, Modulation, TX Power, Bandwidth, Step, Named Zones, Compander, Roger, STE).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry};
use shared::*;

const OFF_SHEET: &[u8] = b"Simplex\0-600 kHz\0+600 kHz\0-5.0 MHz\0+5.0 MHz\0-7.6 MHz\0+7.6 MHz\0";
const PWR_SHEET: &[u8] = b"Low (0.5W)\0Mid (2W)\0High (5W)\0";
const BW_SHEET: &[u8] = b"4.5 kHz\05.5 kHz\06.25 kHz\07.0 kHz\08.33 kHz (AM)\09.0 kHz\010 kHz\012.5 kHz (NFM)\014 kHz\017 kHz\020 kHz\023 kHz\025 kHz (WFM)\026 kHz\0Open (40 kHz)\0";

#[inline(never)]
fn show_pick(api: &KrxApiTable, tag: u8, title: &[u8], items: &[u8], cur: u8) {
    api.show_sheet(tag, title, items, cur, true);
}

#[inline(never)]
fn open_picker(api: &KrxApiTable, st: &ChState) {
    let ch = &st.cur;
    match st.op_arg {
        5 => {
            let rx = ch.rx_frequency_hz;
            let tx = ch.tx_frequency_hz;
            let cur = if tx == 0 || tx == rx { 0 }
                else if tx == rx.saturating_sub(600_000) { 1 }
                else if tx == rx.saturating_add(600_000) { 2 }
                else if tx == rx.saturating_sub(5_000_000) { 3 }
                else if tx == rx.saturating_add(5_000_000) { 4 }
                else if tx == rx.saturating_sub(7_600_000) { 5 }
                else { 6 };
            show_pick(api, MODAL_PICK_OFFSET, b"TX Offset", OFF_SHEET, cur);
        }
        6 => show_pick(api, MODAL_PICK_MODE, b"Modulation", MOD_NAMES, ch.modulation.min(10)),
        7 => {
            let cur = if ch.power_mw >= 4000 { 2 } else if ch.power_mw >= 1500 { 1 } else { 0 };
            show_pick(api, MODAL_PICK_POWER, b"TX Power", PWR_SHEET, cur);
        }
        8 => show_pick(api, MODAL_PICK_BW, b"Bandwidth", BW_SHEET, ch_bw_idx(ch)),
        9 => show_pick(api, MODAL_PICK_STEP, b"Freq Step", STEP_NAMES, ch_step_idx(ch.step_hz_x10)),
        13 => {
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
        15 => show_pick(api, MODAL_PICK_COMP, b"Compander", COMP_NAMES, ch.compand.min(3)),
        16 => show_pick(api, MODAL_PICK_ROGER, b"Roger Beep", ROGER_NAMES, ch.roger.min(3)),
        17 => show_pick(api, MODAL_PICK_STE, b"Squelch Tail", STE_NAMES, ch.ste.min(4)),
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
                5 => ch.rx_frequency_hz.saturating_sub(7_600_000),
                6 => ch.rx_frequency_hz.saturating_add(7_600_000),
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
        5 => ch.step_hz_x10 = STEP_VALS_X10[(val.min(7)) as usize],
        6 => ch.compand = val.min(3),
        7 => ch.roger = val.min(3),
        8 => ch.ste = val.min(4),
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
