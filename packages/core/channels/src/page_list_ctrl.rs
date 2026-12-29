//! P1 v2 Block 10 (`PAGE_LIST_CTRL`): Clean Native Farad Memories Controller.
//!
//! - `UP`/`DOWN`/Encoder: 4-row kinetic scroll (with hold-to-repeat)
//! - `MENU`: Tune selected channel to VFO (or start Wizard when empty)
//! - Hold `MENU` / `#`: Open `modald.dmn` Channel Actions bottom-up sheet
//! - `*`: Open `modald.dmn` Live Filter & Search bottom-up radio sheet
//! - `0`–`9`: Instant live keypad search/filter (matches freq prefix & name in real time!)
//! - `EXIT`: Pop search -> clear filter -> exit cleanly back to Home
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, key, krx_entry};
use shared::*;

// Clean, human-readable actions grouped with hairline `--` separators (134 B <= 161 B `KernelSheet.buf`).
const ACTIONS_SHEET: &[u8] =
    b"Tune Radio\0Edit Channel\0New Channel\0Save VFO\0--\0Favorite\0Scan Skip\0Symbol\0Search\0--\0Duplicate\0Move Up\0Move Down\0Delete\0";

const FILTER_SHEET: &[u8] =
    b"All Memories\0Favorites\0Repeaters\0Simplex\0Scan Active\0--\0VHF Band\0UHF Band\0Airband\0";

#[inline(never)]
fn start_wizard(api: &KrxApiTable, st: &mut ChState) {
    st.view = VIEW_WIZARD;
    st.wiz_step = 0;
    st.wiz_sub = 0;
    st.slide_q4 = 12;
    queue_blk(st, PAGE_WIZARD_CTRL, CMD_SUB_ACTION, 0);
    api.set_status_title(b"New Channel");
}

#[inline(never)]
fn step_sel(st: &mut ChState, dir: i8) {
    if st.view_total == 0 { return; }
    let wrap = st.hold_dir == 0;
    st.sel = if dir < 0 {
        if st.sel == 0 { if wrap { st.view_total - 1 } else { 0 } } else { st.sel - 1 }
    } else if st.sel + 1 >= st.view_total {
        if wrap { 0 } else { st.view_total - 1 }
    } else {
        st.sel + 1
    };
}

#[inline(always)]
fn digit_of(k: u8) -> u8 {
    match k {
        key::KEY0 => b'0',
        key::KEY1 => b'1',
        key::KEY2 => b'2',
        key::KEY3 => b'3',
        key::KEY4 => b'4',
        key::KEY5 => b'5',
        key::KEY6 => b'6',
        key::KEY7 => b'7',
        key::KEY8 => b'8',
        key::KEY9 => b'9',
        _ => 0,
    }
}

#[inline(always)]
fn filter_sheet_sel(f: u8) -> u8 {
    if f < 5 { f } else if f < 8 { f + 1 } else { 0 }
}

#[inline(never)]
fn apply_filter(_api: &KrxApiTable, st: &mut ChState, idx: u8) {
    let f = if idx < 5 { idx } else if idx >= 6 && idx <= 8 { idx - 1 } else { return; };
    st.filter = f;
    st.sel = 0;
    st.top = 0;
    st.cur_y = 0;
    st.target_y = 0;
    st.search_len = 0;
    st.view = VIEW_LIST;
    queue_blk(st, PAGE_IO, CMD_IO_SCAN, 0);
    queue_blk(st, PAGE_LIST_HUD, CMD_KEY, 0);
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    if cmd as u8 == CMD_SUB_ACTION {
        apply_filter(api, st, st.op_arg);
        return 1;
    }
    let k = st.op_arg & 0x3F;
    let state = (st.op_arg >> 6) as u32;
    if state == key::STATE_RELEASED {
        if k == key::MENU && st.menu_latch != 0 {
            st.menu_latch = 0;
            if st.view_total == 0 { start_wizard(api, st); }
            else { queue_blk(st, PAGE_IO, CMD_IO_TUNE, 0); }
        } else {
            st.menu_latch = 0;
        }
        return 1;
    }
    if state == key::STATE_HELD {
        if k == key::MENU {
            st.menu_latch = 0;
            api.show_sheet(MODAL_ACTIONS, b"Channel Actions", ACTIONS_SHEET, 0, false);
        } else if k == key::EXIT && st.search_len > 0 {
            st.search_len = 0;
            st.sel = 0; st.top = 0; st.cur_y = 0; st.target_y = 0;
            st.exit_swallow = 1;
            queue_blk(st, PAGE_IO, CMD_IO_SCAN, 0);
            queue_blk(st, PAGE_LIST_HUD, CMD_KEY, 0);
        }
        return 1;
    }
    if state != key::STATE_PRESSED { return 0; }

    let dig = digit_of(k);
    if dig != 0 {
        if (st.search_len as usize) < 10 {
            st.search_buf[st.search_len as usize] = dig;
            st.search_len += 1;
            st.sel = 0;
            st.top = 0;
            st.cur_y = 0;
            st.target_y = 0;
            queue_blk(st, PAGE_IO, CMD_IO_SCAN, 0);
            queue_blk(st, PAGE_LIST_HUD, CMD_KEY, 0);
        }
        return 1;
    }

    let d = nav_step(api, k);
    if d != 0 {
        step_sel(st, d);
    } else {
        match k {
            key::MENU => {
                // Latch MENU on press: short release tunes VFO; sustained hold opens Actions sheet!
                st.menu_latch = 1;
            }
            key::STAR => {
                api.show_sheet(MODAL_FILTER, b"Filter Memories", FILTER_SHEET, filter_sheet_sel(st.filter), true);
            }
            key::HASH | key::F => {
                api.show_sheet(MODAL_ACTIONS, b"Channel Actions", ACTIONS_SHEET, 0, false);
            }
            key::EXIT => {
                st.menu_latch = 0;
                if st.search_len > 0 {
                    st.search_len -= 1;
                    st.sel = 0; st.top = 0; st.cur_y = 0; st.target_y = 0;
                    st.exit_swallow = 1;
                    queue_blk(st, PAGE_IO, CMD_IO_SCAN, 0);
                    queue_blk(st, PAGE_LIST_HUD, CMD_KEY, 0);
                    return 1;
                }
                if st.filter >= FILTER_ZONE_BASE {
                    st.view = VIEW_ZONES;
                    st.cur_y = (st.zone_top as i16) * 13;
                    st.target_y = st.cur_y;
                    st.slide_q4 = -16;
                    st.exit_swallow = 1;
                    api.set_status_title(b"Zones");
                    return 1;
                }
                st.filter = FILTER_ALL;
                st.view = VIEW_HUB;
                st.cur_y = (st.hub_top as i16) * 13;
                st.target_y = st.cur_y;
                st.slide_q4 = -16;
                st.exit_swallow = 1;
                api.set_status_title(b"Memories");
                return 1;
            }
            _ => {}
        }
    }
    if st.sel < st.top { st.top = st.sel; }
    else if st.sel >= st.top + 4 { st.top = st.sel - 3; }
    st.target_y = (st.top as i16) * 13;
    1
}

krx_entry!(entry);
