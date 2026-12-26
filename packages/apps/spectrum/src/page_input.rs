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

#[inline(always)]
fn mask_has(lo: u32, hi: u32, b: usize) -> bool {
    if b < 32 {
        ((lo >> b) & 1) != 0
    } else {
        ((hi >> (b - 32)) & 1) != 0
    }
}

#[inline(always)]
fn mask_set(lo: &mut u32, hi: &mut u32, b: usize) {
    if b < 32 {
        *lo |= 1u32 << b;
    } else {
        *hi |= 1u32 << (b - 32);
    }
}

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
    if st.ui_anim == 0 {
        st.cur_x_q4 = ((st.cur_bin as i16) * 2 + 1) << 4;
    }
}

fn cycle_next_peak(st: &mut State) {
    let mut best_bins = [st.peak_bin; 4];
    let mut u_lo = st.spur_mask as u32;
    let mut u_hi = (st.spur_mask >> 32) as u32;
    let mut found = 0usize;
    while found < 4 {
        let mut bv = 0u8;
        let mut bi = 0u8;
        let mut any = false;
        let mut b = 0usize;
        while b < NUM_BINS {
            if !mask_has(u_lo, u_hi, b) && st.raw[b] > bv {
                bv = st.raw[b];
                bi = b as u8;
                any = true;
            }
            b += 1;
        }
        if !any || bv <= st.nf_val.saturating_add(4) {
            break;
        }
        best_bins[found] = bi;
        found += 1;
        let lo = bi.saturating_sub(2) as usize;
        let hi = (bi as usize + 2).min(NUM_BINS - 1);
        let mut m = lo;
        while m <= hi {
            mask_set(&mut u_lo, &mut u_hi, m);
            m += 1;
        }
    }
    if found == 0 {
        st.cur_bin = st.peak_bin;
    } else {
        let rank = if (st.peak_rank as usize) >= found {
            0
        } else {
            st.peak_rank as usize
        };
        st.cur_bin = best_bins[rank];
        st.peak_rank = if rank + 1 >= found {
            0
        } else {
            (rank + 1) as u8
        };
    }
    if st.ui_anim == 0 {
        st.cur_x_q4 = ((st.cur_bin as i16) * 2 + 1) << 4;
    }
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
        if st.held_key == k + 1 {
            st.held_key = 0;
        }
        return u32::from(k == key::EXIT);
    }
    if state == key::STATE_HELD {
        st.held_key = 0;
        if (k == key::MENU || k == key::KEY5) && st.active_view != VIEW_SETTINGS {
            st.menu_open = u8::from(st.menu_open == 0);
            st.exit_arm = 0;
            if st.ui_anim == 0 {
                st.menu_x_q4 = if st.menu_open != 0 { 46 << 4 } else { 128 << 4 };
            }
            return 1;
        }
        if st.active_view < VIEW_SETTINGS && st.menu_open == 0 {
            if k == key::KEY1 {
                let khz = api.udivmod(st.center_hz, 1_000) as i32;
                api.prompt_number(MODAL_FREQ, b"Center Freq", b"kHz", khz, 18_000, 1_299_000, 25, 0);
                return 1;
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
        return u32::from(k == key::EXIT);
    }
    if state != key::STATE_PRESSED {
        return u32::from(k == key::EXIT);
    }
    if !is_repeat {
        if matches!(
            k,
            key::UP | key::DOWN | key::KEY2 | key::KEY8 | key::KEY4 | key::KEY6
        ) {
            st.held_key = k + 1;
            st.repeat_ms = 220;
        } else {
            st.held_key = 0;
        }
    }
    if k != key::EXIT {
        st.exit_arm = 0;
    }

    // Live Found Signals (Hits) Browser View
    if st.active_view == VIEW_HITS {
        return match k {
            key::EXIT => 1 | (2 << 8),
            key::UP | key::KEY2 => 1 | (18 << 8),
            key::DOWN | key::KEY8 => 1 | (19 << 8),
            key::MENU | key::KEY5 => 1 | (20 << 8),
            key::KEY0 => 1 | (21 << 8),
            _ => 0,
        };
    }

    // Categorized Full-Screen Settings View
    if st.active_view == VIEW_SETTINGS {
        return match k {
            key::EXIT => {
                if st.set_cat != CAT_HUB {
                    st.set_cat = CAT_HUB;
                    st.set_sel = 0;
                    st.set_scroll_y = 0;
                    st.set_target_y = 0;
                    1
                } else if st.launched_from_hook != 0 {
                    0
                } else {
                    1 | (2 << 8)
                }
            }
            key::UP | key::KEY2 => 1 | (12 << 8),
            key::DOWN | key::KEY8 => 1 | (13 << 8),
            key::KEY4 => 1 | (17 << 8),
            key::MENU | key::KEY5 | key::KEY6 => 1 | (16 << 8),
            _ => 0,
        };
    }

    // Slide-In Quick Action Menu
    if st.menu_open != 0 {
        return match k {
            key::EXIT | key::F | key::HASH => {
                st.menu_open = 0;
                1
            }
            key::UP | key::KEY2 => 1 | (10 << 8),
            key::DOWN | key::KEY8 => 1 | (11 << 8),
            key::KEY4 => 1 | (15 << 8),
            key::MENU | key::KEY5 | key::KEY6 => 1 | (14 << 8),
            _ => 0,
        };
    }

    match k {
        key::KEY4 => {
            step_cursor(st, if is_repeat { -2 } else { -1 });
            1
        }
        key::KEY6 => {
            step_cursor(st, if is_repeat { 2 } else { 1 });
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
            if st.ui_anim == 0 {
                st.menu_x_q4 = 46 << 4;
            }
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
                let mut lo = st.spur_mask as u32;
                let mut hi = (st.spur_mask >> 32) as u32;
                mask_set(&mut lo, &mut hi, (st.cur_bin & 63) as usize);
                st.spur_mask = (lo as u64) | ((hi as u64) << 32);
                1 | (5 << 8)
            } else if st.marker_on != 0 && st.marker_bin == st.cur_bin {
                st.marker_on = 0;
                1
            } else {
                st.marker_on = 1;
                st.marker_bin = st.cur_bin;
                st.marker_val = st.raw[st.cur_bin as usize];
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
            } else if st.exit_arm > 0 {
                0 // Deliberate second tap exits cleanly
            } else {
                st.exit_arm = 45;
                api.show_toast(b"Press EXIT again", 900);
                1
            }
        }
        _ => 0,
    }
}

krx_entry!(block_entry);
