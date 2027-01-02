//! Block 18: Bandplan-Aware Engine (`/user/bandplans.bnd` + Fallback) & Channel-Scan Cache (`/user/channels.ch`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry, nth_packed_slice, prop};
use shared::*;

#[derive(Clone, Copy)]
struct BandDef {
    start_hz: u32,
    end_hz: u32,
    step_hz: u16,
    mod_mode: u8,
    bw_idx: u8,
    span_idx: u8,
    flags: u8,
    name: [u8; 8],
}

const BUILTIN_BANDS: [BandDef; 11] = [
    BandDef { start_hz: 144_000_000, end_hz: 146_000_000, step_hz: 12_500, mod_mode: 0, bw_idx: 1, span_idx: 5, flags: 3, name: *b"2m Ham\0\0" },
    BandDef { start_hz: 430_000_000, end_hz: 440_000_000, step_hz: 12_500, mod_mode: 0, bw_idx: 1, span_idx: 7, flags: 3, name: *b"70cm Ham" },
    BandDef { start_hz: 446_006_250, end_hz: 446_193_750, step_hz: 12_500, mod_mode: 0, bw_idx: 1, span_idx: 2, flags: 3, name: *b"PMR446\0\0" },
    BandDef { start_hz: 462_550_000, end_hz: 467_725_000, step_hz: 12_500, mod_mode: 0, bw_idx: 1, span_idx: 6, flags: 3, name: *b"FRS/GMRS" },
    BandDef { start_hz: 118_000_000, end_hz: 137_000_000, step_hz: 25_000, mod_mode: 1, bw_idx: 2, span_idx: 8, flags: 1, name: *b"Airband\0" },
    BandDef { start_hz: 162_400_000, end_hz: 162_550_000, step_hz: 25_000, mod_mode: 0, bw_idx: 2, span_idx: 1, flags: 1, name: *b"NOAA WX\0" },
    BandDef { start_hz: 156_000_000, end_hz: 158_000_000, step_hz: 25_000, mod_mode: 0, bw_idx: 2, span_idx: 5, flags: 1, name: *b"Marine\0\0" },
    BandDef { start_hz: 433_050_000, end_hz: 434_790_000, step_hz: 25_000, mod_mode: 0, bw_idx: 1, span_idx: 4, flags: 1, name: *b"ISM 433\0" },
    BandDef { start_hz: 26_965_000, end_hz: 27_405_000, step_hz: 10_000, mod_mode: 1, bw_idx: 1, span_idx: 3, flags: 1, name: *b"CB 27M\0\0" },
    BandDef { start_hz: 151_820_000, end_hz: 154_600_000, step_hz: 12_500, mod_mode: 0, bw_idx: 1, span_idx: 5, flags: 1, name: *b"MURS VHF" },
    BandDef { start_hz: 243_000_000, end_hz: 270_000_000, step_hz: 25_000, mod_mode: 0, bw_idx: 2, span_idx: 8, flags: 1, name: *b"SATCOM\0\0" },
];

#[inline(always)]
fn u32_le(b: &[u8], off: usize) -> u32 {
    unsafe { core::ptr::read_unaligned(b.as_ptr().add(off) as *const u32) }
}

#[inline(always)]
fn u16_le(b: &[u8], off: usize) -> u16 {
    unsafe { core::ptr::read_unaligned(b.as_ptr().add(off) as *const u16) }
}

#[inline(never)]
fn sync_bandplan(api: &KrxApiTable, st: &mut State) {
    let f = st.center_hz;
    st.band_idx = 0xFF;
    st.band_start_hz = 0;
    st.band_end_hz = 0;
    st.band_step_hz = 12_500;
    st.band_flags = 0;
    st.band_name = [0; 8];

    // 1. Narrowest-match lookup in `/user/bandplans.bnd` (CPX v1.0: 16 B `BNDP` + 32 B records)
    // Supports hierarchical sub-bands (e.g. `2m Rptr` inside `2m Ham`) in O(N) zero-heap!
    let mut rec = [0u8; 32];
    let mut best_span = u32::MAX;
    if api.read_file_at(BP_PATH, 0, &mut rec[..16]) == 16
        && rec[0] == b'B'
        && rec[1] == b'N'
        && rec[2] == b'D'
        && rec[3] == b'P'
    {
        let max_n = (u16_le(&rec, 6) as usize).min(32);
        let mut i = 0usize;
        while i < max_n {
            if api.read_file_at(BP_PATH, (16 + (i << 5)) as u32, &mut rec) == 32 {
                let fl = u16_le(&rec, 18);
                let s = u32_le(&rec, 0);
                let e = u32_le(&rec, 4);
                if (fl & 1) != 0 && s <= f && f <= e && e > s {
                    let sp = e - s;
                    if sp < best_span {
                        best_span = sp;
                        st.band_idx = i as u8;
                        st.band_start_hz = s;
                        st.band_end_hz = e;
                        st.band_step_hz = (u16_le(&rec, 16) as u32).saturating_mul(10).max(2_500);
                        st.band_flags = fl;
                        let _ = copy_bytes(&mut st.band_name, 0, &rec[22..30]);
                    }
                }
            }
            i += 1;
        }
        if best_span != u32::MAX {
            return;
        }
    }

    // 2. Fallback to built-in standard amateur & VHF/UHF bandplans
    let mut i = 0usize;
    while i < BUILTIN_BANDS.len() {
        let b = &BUILTIN_BANDS[i];
        if f >= b.start_hz && f <= b.end_hz {
            st.band_idx = i as u8;
            st.band_start_hz = b.start_hz;
            st.band_end_hz = b.end_hz;
            st.band_step_hz = b.step_hz as u32;
            st.band_flags = b.flags as u16;
            st.band_name = b.name;
            return;
        }
        i += 1;
    }
}

#[inline(never)]
fn apply_band(api: &KrxApiTable, st: &mut State, idx: usize) {
    if idx >= BUILTIN_BANDS.len() {
        return;
    }
    let b = &BUILTIN_BANDS[idx];
    st.center_hz = b.start_hz + ((b.end_hz - b.start_hz) >> 1);
    st.cfg.span_idx = b.span_idx;
    st.cfg.mod_mode = b.mod_mode;
    st.cfg.bw_idx = b.bw_idx;
    let _ = api.prop_set(prop::RF_MODULATION, st.cfg.mod_mode);
    clear_trace(st);
    sync_bandplan(api, st);
}

#[inline(never)]
fn update_band_edges(api: &KrxApiTable, st: &mut State) {
    st.band_x0 = 0xFF;
    st.band_x1 = 0xFF;
    if st.cfg.scan_mode != SCAN_FREE || st.band_end_hz <= st.band_start_hz {
        return;
    }
    let lo = start_hz(st);
    let sp = span_hz(st).max(1);
    let hi = lo.saturating_add(sp);
    let div = (sp >> 7).max(1);
    if st.band_start_hz > lo && st.band_start_hz < hi {
        st.band_x0 = (api.udivmod(st.band_start_hz - lo, div) as u8).min(127);
    }
    if st.band_end_hz > lo && st.band_end_hz < hi {
        st.band_x1 = (api.udivmod(st.band_end_hz - lo, div) as u8).min(127);
    }
}

fn init_from_vfo(api: &KrxApiTable, st: &mut State) {
    let cur = api.prop_get32(prop::RF_FREQ);
    st.saved_freq_hz = if cur != 0 { cur } else { 145_500_000 };
    st.saved_mod = api.prop_get(prop::RF_MODULATION);
    let bw_hz = api.prop_get32(prop::RF_BANDWIDTH);
    let (vfo_bw_idx, vfo_bw_code): (u8, u8) = if bw_hz <= 6_250 {
        (0, 2)
    } else if bw_hz <= 12_500 {
        (1, 0)
    } else if bw_hz <= 25_000 {
        (2, 1)
    } else {
        (3, 3)
    };
    st.saved_bw_code = vfo_bw_code;
    st.center_hz = st.saved_freq_hz;
    st.ui_anim = api.prop_get(prop::UI_ANIMATIONS);
    st.cur_bin = (NUM_BINS / 2) as u8;
    st.cur_x_q4 = 65 << 4;
    st.pill_x_q4 = 70 << 4;
    st.menu_x_q4 = 128 << 4;
    st.nf_val = 40;
    st.dyn_rng = 56;
    st.cfg.bw_idx = vfo_bw_idx;
    st.cfg.mod_mode = st.saved_mod.min(2);
    st.split_y_q4 = split_target_y(st) << 4;
}

#[inline(never)]
fn clear_trace(st: &mut State) {
    st.sweep_pos = 0;
    let mut i = 0usize;
    while i < NUM_BINS {
        st.peak[i] = 0;
        st.smooth_q4[i] = 0;
        i += 1;
    }
}

fn block_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    let arg = cmd >> 8;
    match cmd & 0xFF {
        CMD_BAND_SYNC => {
            if st.center_hz == 0 {
                init_from_vfo(api, st);
            }
            if arg == 1 {
                st.center_hz = bin_freq_hz(st, st.cur_bin);
                if st.cfg.span_idx > 0 {
                    st.cfg.span_idx -= 1;
                }
                st.cur_bin = (NUM_BINS / 2) as u8;
                clear_trace(st);
                api.show_toast(nth_packed_slice(SPAN_NAMES, st.cfg.span_idx.min(8)), 650);
            } else if arg == 2 {
                if (st.cfg.span_idx as usize) + 1 < SPANS_KHZ.len() {
                    st.cfg.span_idx += 1;
                    clear_trace(st);
                    api.show_toast(nth_packed_slice(SPAN_NAMES, st.cfg.span_idx.min(8)), 650);
                }
            } else if arg == 3 {
                st.cfg.scan_mode = if st.cfg.scan_mode >= 2 { 0 } else { st.cfg.scan_mode + 1 };
                clear_trace(st);
                api.show_toast(nth_packed_slice(SCAN_NAMES, st.cfg.scan_mode), 700);
            }
            sync_bandplan(api, st);
            update_band_edges(api, st);
        }
        CMD_BAND_APPLY => {
            apply_band(api, st, (cmd >> 8) as usize);
            update_band_edges(api, st);
        }
        _ => {}
    }
    0
}

krx_entry!(block_entry);
