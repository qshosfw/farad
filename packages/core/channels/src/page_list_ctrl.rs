//! P1 v2 Block 6 (`PAGE_LIST_CTRL`): Keypad/Encoder Controller, Quick Actions, Batch Ops & Tab Switch.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, key, krx_entry};
use shared::*;

const ACTIONS_SHEET: &[u8] =
    b"Tune to VFO\0Edit Channel\0Pick Icon\0Toggle Fav\0Toggle Skip\0Batch Filter\0Duplicate\0Move Up\0Move Down\0Jump to #\0Save VFO Ch\0Delete Ch\0";

#[inline(never)]
fn cycle_filter(st: &mut ChState, dir: i8) {
    let total_f = FILTER_ZONE_BASE + st.zone_count;
    st.filter = if dir < 0 {
        if st.filter == 0 { total_f - 1 } else { st.filter - 1 }
    } else if st.filter + 1 >= total_f {
        0
    } else {
        st.filter + 1
    };
    st.sel = 0;
    st.top = 0;
    queue_blk(st, PAGE_IO, CMD_IO_SCAN, 0);
}

fn entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    let k = st.op_arg & 0x3F;
    let state = (st.op_arg >> 6) as u32;
    if state == key::STATE_HELD {
        if k == key::EXIT { return 0; }
        if k == key::UP || k == key::DOWN {
            st.hold_dir = if k == key::UP { -1 } else { 1 };
            st.hold_key = k;
        } else if k == key::MENU && st.view_total > 0 {
            api.show_sheet(MODAL_ACTIONS, b"Channel Actions", ACTIONS_SHEET, 0, false);
        }
        return 1;
    }
    if state != key::STATE_PRESSED { return 0; }
    match k {
        key::UP | key::KEY2 if st.view_total > 0 => {
            st.sel = if st.sel == 0 { st.view_total - 1 } else { st.sel - 1 };
        }
        key::DOWN | key::KEY8 if st.view_total > 0 => {
            st.sel = if st.sel + 1 >= st.view_total { 0 } else { st.sel + 1 };
        }
        key::KEY3 => {
            st.disp_mode = (st.disp_mode + 1) % 3;
            let m: &[u8] = match st.disp_mode {
                1 => b"View: Freq",
                2 => b"View: Name+Freq",
                _ => b"View: Name",
            };
            api.show_toast(m, 550);
        }
        key::KEY4 => cycle_filter(st, -1),
        key::KEY6 | key::KEY0 => cycle_filter(st, 1),
        key::KEY1 if st.view_total > 0 => {
            st.icon_ret_view = VIEW_LIST;
            queue_blk(st, PAGE_IO, CMD_IO_LOAD_CUR, 0);
            st.view = VIEW_ICONS;
            api.set_status_title(b"Pick Icon");
        }
        key::KEY5 => queue_blk(st, PAGE_STORE, CMD_STO_ADD_VFO, 0),
        key::KEY7 if st.view_total > 0 => {
            queue_blk(st, PAGE_IO, CMD_IO_LOAD_CUR, 0);
            queue_blk(st, PAGE_OPS, CMD_OPS_TOGGLE_FAV, 0);
        }
        key::KEY9 if st.view_total > 0 => {
            api.prompt_number(
                MODAL_JUMP_CH,
                b"Jump to #",
                b"CH",
                (st.sel as i32) + 1,
                1,
                st.view_total as i32,
                1,
                0,
            );
        }
        key::MENU => {
            if st.view_total == 0 {
                if st.filter == FILTER_ALL {
                    queue_blk(st, PAGE_STORE, CMD_STO_ADD_VFO, 0);
                } else {
                    st.view = VIEW_ZONES;
                    st.zone_sel = st.filter;
                    api.set_status_title(b"Zones");
                }
            } else {
                queue_blk(st, PAGE_IO, CMD_IO_TUNE, 0);
            }
        }
        key::STAR => {
            st.view = VIEW_ZONES;
            st.zone_sel = st.filter;
            api.set_status_title(b"Zones");
        }
        key::HASH if st.view_total > 0 => {
            api.show_sheet(MODAL_ACTIONS, b"Channel Actions", ACTIONS_SHEET, 0, false);
        }
        key::EXIT => return 0,
        _ => {}
    }
    if st.sel < st.top { st.top = st.sel; }
    else if st.sel >= st.top + 3 { st.top = st.sel - 2; }
    1
}

krx_entry!(entry);
