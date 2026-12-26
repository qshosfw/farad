//! Block 12: Keypad & Layered EXIT Safety Router for `spectrum.pkg`.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, key, krx_entry};
use shared::*;

#[inline(never)]
fn toast_opt(api: &KrxApiTable, tbl: &[u8], idx: u8) {
    api.show_toast(kern_sdk::nth_packed_slice(tbl, idx), 650);
}

#[inline(never)]
fn toggle_mute(api: &KrxApiTable, st: &mut State) {
    st.muted ^= 1;
    if st.monitoring != 0 {
        let _ = api.prop_set(kern_sdk::prop::RF_MONITOR, u8::from(st.muted == 0));
    }
}

#[inline(never)]
fn nav_action(k: u8, up: u32, dn: u32, lt: u32, ok: u32) -> u32 {
    let a = match k {
        key::UP | key::KEY2 => up,
        key::DOWN | key::KEY8 => dn,
        key::KEY4 => lt,
        key::MENU | key::KEY5 | key::KEY6 => ok,
        _ => return 0,
    };
    if a == 0 { 0 } else { 1 | (a << 8) }
}

#[inline(never)]
fn step_cursor(st: &mut State, delta: i16) {
    let raw = st.cur_bin as i16 + delta;
    if raw < 0 || raw >= NUM_BINS as i16 {
        let step = (span_hz(st) >> 2).max(12_500);
        if raw < 0 {
            st.center_hz = st.center_hz.saturating_sub(step).max(18_000_000);
            st.cur_bin = 15;
        } else {
            st.center_hz = st.center_hz.saturating_add(step).min(1_299_000_000);
            st.cur_bin = (NUM_BINS as u8) - 16;
        }
        st.sweep_pos = 0;
    } else {
        st.cur_bin = raw as u8;
    }
}

fn cycle_next_peak(st: &mut State) {
    let mut best_bins = [st.peak_bin; 4];
    let mut u = [st.spur_mask as u32, (st.spur_mask >> 32) as u32];
    let mut found = 0usize;
    let thr = st.nf_val.saturating_add(4);
    while found < 4 {
        let mut bv = 0u8;
        let mut bi = 0u8;
        let mut b = 0usize;
        while b < NUM_BINS {
            if ((u[(b >> 5) & 1] >> (b & 31)) & 1) == 0 && st.raw[b] > bv {
                bv = st.raw[b];
                bi = b as u8;
            }
            b += 1;
        }
        if bv <= thr {
            break;
        }
        best_bins[found] = bi;
        found += 1;
        let mut m = bi.saturating_sub(2) as usize;
        let hi = (bi as usize + 2).min(NUM_BINS - 1);
        while m <= hi {
            u[(m >> 5) & 1] |= 1u32 << (m & 31);
            m += 1;
        }
    }
    let rank = if (st.peak_rank as usize) < found {
        st.peak_rank as usize
    } else {
        0
    };
    st.cur_bin = best_bins[rank & 3];
    st.peak_rank = (rank + 1) as u8;
}

fn block_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    if (cmd & 0xFF) == CMD_PEAK_NEXT {
        cycle_next_peak(st);
        return 0;
    }
    let k = ((cmd >> 8) & 0xFF) as u8;
    let state = (cmd >> 16) & 0xFF;
    let is_repeat = (cmd & (1 << 24)) != 0;

    if state == key::STATE_RELEASED {
        st.held_key = 0;
        if k == key::EXIT && st.exit_arm != 0 {
            st.exit_arm = 0;
            return 1;
        }
        return 0;
    }
    if state == key::STATE_HELD {
        if (k == key::MENU || k == key::KEY5) && st.active_view != VIEW_SETTINGS {
            st.held_key = 0;
            st.menu_open = u8::from(st.menu_open == 0);
            st.exit_arm = 0;
            return 1;
        }
        if st.active_view < VIEW_SETTINGS && st.menu_open == 0 {
            if k == key::KEY1 {
                st.held_key = 0;
                let khz = api.udivmod(st.center_hz, 1_000) as i32;
                api.prompt_number(MODAL_FREQ, b"Center Freq", b"kHz", khz, 18_000, 1_299_000, 25, 0);
                return 1;
            }
            if k == key::KEY3 {
                return 1 | (24 << 8);
            }
            if k == key::KEY7 {
                return 1 | (25 << 8);
            }
            if k == key::KEY9 {
                st.cfg.auto_listen = if st.cfg.auto_listen >= 2 { 0 } else { st.cfg.auto_listen + 1 };
                toast_opt(api, LISTEN_NAMES, st.cfg.auto_listen);
                return 1;
            }
            if k == key::KEY0 {
                toggle_mute(api, st);
                return 1;
            }
        }
        return u32::from(k == key::EXIT && st.exit_arm != 0);
    }
    if state != key::STATE_PRESSED {
        return 0;
    }
    if !is_repeat {
        const MENU_REP: u32 =
            (1 << key::UP) | (1 << key::DOWN) | (1 << key::KEY2) | (1 << key::KEY8);
        let mask = if st.menu_open != 0 || st.active_view >= VIEW_SETTINGS {
            MENU_REP
        } else {
            MENU_REP | (1 << key::KEY4) | (1 << key::KEY6)
        };
        if (mask & (1u32 << (k & 31))) != 0 {
            st.held_key = k + 1;
            st.repeat_ms = 250 + (((api.prop_get(kern_sdk::prop::HOLD_DELAY) & 3) as u16) << 7);
        } else {
            st.held_key = 0;
        }
    }
    st.exit_arm = 0;
    let rc = handle_pressed(api, st, k, is_repeat);
    if k == key::EXIT && rc != 0 {
        st.exit_arm = 1;
    }
    rc
}

fn handle_pressed(api: &KrxApiTable, st: &mut State, k: u8, is_repeat: bool) -> u32 {
    // Live Found Signals (Hits) Browser View
    if st.active_view == VIEW_HITS {
        if k == key::EXIT {
            return 1 | (2 << 8);
        }
        if k == key::KEY0 {
            return 1 | (21 << 8);
        }
        if k == key::KEY7 {
            return 1 | (23 << 8);
        }
        return if k == key::KEY6 {
            0
        } else {
            nav_action(k, 18, 19, 0, 20)
        };
    }

    // Categorized Full-Screen Settings View
    if st.active_view == VIEW_SETTINGS {
        if k == key::EXIT {
            return if st.set_cat != CAT_HUB {
                st.set_cat = CAT_HUB;
                st.set_sel = 0;
                st.set_scroll_y = 0;
                st.set_target_y = 0;
                1
            } else if st.launched_from_hook != 0 {
                0
            } else {
                1 | (2 << 8)
            };
        }
        return nav_action(k, 12, 13, 17, 16);
    }

    // Slide-In Quick Action Menu
    if st.menu_open != 0 {
        if k == key::EXIT || k == key::F || k == key::HASH {
            st.menu_open = 0;
            return 1;
        }
        return nav_action(k, 10, 11, 15, 14);
    }

    match k {
        key::KEY4 | key::KEY6 => {
            let d = if is_repeat { 2 } else { 1 };
            step_cursor(st, if k == key::KEY4 { -d } else { d });
            1
        }
        key::SIDE1 => {
            st.cfg.bw_idx = (st.cfg.bw_idx + 1) & 3;
            toast_opt(api, BW_NAMES, st.cfg.bw_idx);
            if st.monitoring != 0 { 1 | (22 << 8) } else { 1 }
        }
        key::SIDE2 => {
            st.cfg.mod_mode = if st.cfg.mod_mode >= 2 { 0 } else { st.cfg.mod_mode + 1 };
            let _ = api.prop_set(kern_sdk::prop::RF_MODULATION, st.cfg.mod_mode);
            toast_opt(api, MOD_NAMES, st.cfg.mod_mode);
            1
        }
        key::UP | key::KEY2 => {
            if st.active_view == VIEW_SCOPE {
                st.cfg.scope_tbase = if st.cfg.scope_tbase >= 2 { 0 } else { st.cfg.scope_tbase + 1 };
                1
            } else if st.monitoring != 0 {
                st.cfg.sql_dbm = if st.cfg.sql_dbm <= -128 {
                    -100
                } else {
                    st.cfg.sql_dbm.saturating_add(3).min(-40)
                };
                1
            } else {
                1 | (6 << 8)
            }
        }
        key::DOWN | key::KEY8 => {
            if st.active_view == VIEW_SCOPE {
                st.cfg.scope_tbase = if st.cfg.scope_tbase == 0 {
                    2
                } else {
                    st.cfg.scope_tbase - 1
                };
                1
            } else if st.monitoring != 0 {
                let next = st.cfg.sql_dbm.saturating_sub(3);
                st.cfg.sql_dbm = if next < -125 { -128 } else { next };
                1
            } else {
                1 | (7 << 8)
            }
        }
        key::MENU | key::KEY5 => {
            if st.active_view == VIEW_SCOPE {
                st.cfg.scope_fft ^= 1;
                1
            } else {
                1 | (4 << 8)
            }
        }
        key::STAR => 1 | (1 << 8),
        key::F | key::HASH => {
            st.menu_open = 1;
            1
        }
        key::KEY1 => {
            if st.monitoring != 0 {
                1 | (9 << 8) // Log found hit while monitoring!
            } else {
                // SDR Zoom In centered on cursor!
                st.center_hz = bin_freq_hz(st, st.cur_bin);
                if st.cfg.span_idx > 0 {
                    st.cfg.span_idx -= 1;
                }
                st.cur_bin = (NUM_BINS / 2) as u8;
                st.sweep_pos = 0;
                1
            }
        }
        key::KEY3 => {
            // SDR Zoom Out (widen span 1 step)
            if (st.cfg.span_idx as usize) + 1 < SPANS_HZ.len() {
                st.cfg.span_idx += 1;
                st.sweep_pos = 0;
            }
            1
        }
        key::KEY7 => {
            if st.monitoring != 0 {
                // Falcon-style instant blacklist/skip of active frequency & resume scan!
                let b = (st.cur_bin & 63) as usize;
                let p = (&raw mut st.spur_mask) as *mut u32;
                unsafe { *p.add(b >> 5) |= 1u32 << (b & 31); }
                1 | (5 << 8)
            } else if st.marker_on != 0 && st.marker_bin == st.cur_bin {
                st.marker_on = 0;
                1
            } else {
                st.marker_on = 1;
                st.marker_bin = st.cur_bin;
                st.marker_val = st.raw[(st.cur_bin & 63) as usize];
                1
            }
        }
        key::KEY9 => 1 | (8 << 8), // Cycle through strongest peaks!
        key::KEY0 => {
            if st.monitoring != 0 {
                toggle_mute(api, st);
            } else {
                st.frozen ^= 1;
            }
            1
        }
        key::EXIT => {
            if st.monitoring != 0 {
                1 | (5 << 8)
            } else if st.frozen != 0 {
                st.frozen = 0;
                1
            } else if st.marker_on != 0 {
                st.marker_on = 0;
                1
            } else {
                0
            }
        }
        _ => 0,
    }
}

krx_entry!(block_entry);
