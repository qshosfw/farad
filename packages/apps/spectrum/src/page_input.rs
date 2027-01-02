//! Block 12: Keypad & Layered EXIT Safety Router for `spectrum.pkg`.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, key, krx_entry};
use shared::*;

#[inline(never)]
fn inc3(v: &mut u8) -> u8 {
    *v = if *v >= 2 { 0 } else { *v + 1 };
    *v
}

#[inline(never)]
fn toast_opt(api: &KrxApiTable, tbl: &[u8], idx: u8) {
    api.show_toast(kern_sdk::nth_packed_slice(tbl, idx), 650);
}

fn toggle_mute(st: &mut State) -> u32 {
    st.muted ^= 1;
    if st.monitoring != 0 { 1 | (22 << 8) } else { 1 }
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
fn clear_trace(st: &mut State) {
    st.sweep_pos = 0;
    let mut i = 0;
    while i < NUM_BINS {
        st.peak[i] = 0;
        st.smooth_q4[i] = 0;
        i += 1;
    }
}

#[inline(never)]
fn step_cursor(st: &mut State, delta: i16) -> u32 {
    let mem = st.cfg.scan_mode == SCAN_MEM && st.ch_count > 0;
    let lim = if mem { st.ch_count as i16 } else { NUM_BINS as i16 };
    let raw = st.cur_bin as i16 + delta;
    let mut act = 30u32;
    if raw < 0 || raw >= lim {
        if mem {
            st.cur_bin = if raw < 0 { (lim - 1) as u8 } else { 0 };
        } else if st.cfg.scan_mode == SCAN_BAND {
            st.cur_bin = if raw < 0 { 0 } else { (NUM_BINS - 1) as u8 };
        } else {
            let step = (span_hz(st) >> 2).max(12_500);
            st.center_hz = if raw < 0 {
                st.cur_bin = 15;
                st.center_hz.saturating_sub(step).max(18_000_000)
            } else {
                st.cur_bin = (NUM_BINS as u8) - 16;
                st.center_hz.saturating_add(step).min(1_299_000_000)
            };
            clear_trace(st);
            act = 29;
        }
    } else {
        st.cur_bin = raw as u8;
    }
    if st.monitoring != 0 { act = 22; }
    1 | (act << 8)
}

fn block_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    let k = ((cmd >> 8) & 0xFF) as u8;
    let state = (cmd >> 16) & 0xFF;
    let is_repeat = (cmd & (1 << 24)) != 0;

    if state == key::STATE_RELEASED {
        st.held_key = 0;
        if st.m_down == k + 1 {
            st.m_down = 0;
            return if st.active_view == VIEW_SCOPE {
                st.cfg.scope_fft ^= 1;
                1
            } else {
                1 | (4 << 8)
            };
        }
        if k == key::EXIT && st.exit_arm != 0 {
            st.exit_arm = 0;
            return 1;
        }
        return 0;
    }
    if state == key::STATE_HELD {
        if st.m_down == k + 1 {
            st.m_down = 0;
            st.held_key = 0;
            st.menu_open = u8::from(st.menu_open == 0);
            st.exit_arm = 0;
            return 1;
        }
        if st.active_view < VIEW_SETTINGS && st.menu_open == 0 {
            const HOLD_MAP: [(u8, u8); 7] = [
                (key::SIDE1, 26), // Band Preset sheet
                (key::BAND, 33),  // Cycle Scan Mode (Free / Band / MemCh)
                (key::SIDE2, 28), // Found Hits browser
                (key::KEY3, 24),  // Peak Reset
                (key::KEY7, 25),  // Clear Spur Masks
                (key::KEY8, 33),  // Cycle Scan Mode (Free / Band / MemCh)
                (key::STAR, 27),  // Capture Baseline
            ];
            let mut hi = 0;
            while hi < HOLD_MAP.len() {
                if HOLD_MAP[hi].0 == k {
                    return 1 | ((HOLD_MAP[hi].1 as u32) << 8);
                }
                hi += 1;
            }
            if k == key::KEY1 {
                st.freq_edit = 1;
                st.freq_len = 0;
                return 1;
            }
            if k == key::KEY9 {
                let v = inc3(&mut st.cfg.auto_listen);
                toast_opt(api, b"Off\0AutoRX\0Track\0", v);
                return 1;
            }
            if k == key::KEY0 {
                return toggle_mute(st);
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
            st.sweep_cnt = 0;
            st.repeat_ms = 250 + (((api.prop_get(kern_sdk::prop::HOLD_DELAY) & 3) as u16) << 7);
        } else {
            st.held_key = 0;
        }
    }
    st.exit_arm = 0;
    st.m_down = 0;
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

    // Slide-In Full Sidebar (`M` hold or `#`/`F`)
    if st.menu_open == 1 {
        if k == key::EXIT || k == key::F || k == key::HASH {
            st.menu_open = 0;
            return 1;
        }
        return nav_action(k, 10, 11, 15, 14);
    }

    match k {
        key::KEY4 | key::KEY6 | key::UP | key::DOWN => {
            if st.active_view == VIEW_SCOPE && (k == key::UP || k == key::DOWN) {
                if k == key::UP {
                    let _ = inc3(&mut st.cfg.scope_tbase);
                } else {
                    st.cfg.scope_tbase = if st.cfg.scope_tbase == 0 { 2 } else { st.cfg.scope_tbase - 1 };
                }
                1
            } else {
                let d = if is_repeat && st.monitoring == 0 { 2 } else { 1 };
                let left = k == key::KEY4 || k == key::UP;
                step_cursor(st, if left { -d } else { d })
            }
        }
        key::SIDE1 => {
            st.cfg.bw_idx = (st.cfg.bw_idx + 1) & 3;
            toast_opt(api, b"6.25k\012.5k\025k\050k\0", st.cfg.bw_idx);
            if st.monitoring != 0 { 1 | (22 << 8) } else { 1 }
        }
        key::SIDE2 => {
            let v = inc3(&mut st.cfg.mod_mode);
            let _ = api.prop_set(kern_sdk::prop::RF_MODULATION, v);
            toast_opt(api, MOD_NAMES, v);
            1
        }
        key::KEY2 => {
            st.cfg.sql_dbm = if st.cfg.sql_dbm <= -128 {
                -100
            } else {
                st.cfg.sql_dbm.saturating_add(3).min(-40)
            };
            1
        }
        key::KEY8 => {
            let next = st.cfg.sql_dbm.saturating_sub(3);
            st.cfg.sql_dbm = if next < -125 { -128 } else { next };
            1
        }
        key::MENU | key::KEY5 => {
            st.m_down = k + 1;
            1
        }
        key::STAR => 1 | (1 << 8),
        key::F | key::HASH => {
            st.menu_open = 1;
            1
        }
        key::BAND => 1 | (26 << 8), // K10 Pro BAND key -> Band Preset sheet
        key::KEY1 => {
            if st.active_view == VIEW_SCOPE {
                st.cfg.scope_gain = (st.cfg.scope_gain + 1) & 3;
                toast_opt(api, b"AGC\01x\02x\04x\0Rise\0Fall\0Free\0", st.cfg.scope_gain);
                1
            } else if st.monitoring != 0 {
                1 | (9 << 8) // Log found hit while monitoring!
            } else {
                1 | (31 << 8) // SDR Zoom In centered on cursor (BLK_BAND)
            }
        }
        key::KEY3 => {
            if st.active_view == VIEW_SCOPE {
                let v = inc3(&mut st.cfg.scope_trig);
                toast_opt(api, b"AGC\01x\02x\04x\0Rise\0Fall\0Free\0", 4 + v);
                1
            } else {
                1 | (32 << 8) // SDR Zoom Out (BLK_BAND)
            }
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
                toggle_mute(st)
            } else {
                st.frozen ^= 1;
                1
            }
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
