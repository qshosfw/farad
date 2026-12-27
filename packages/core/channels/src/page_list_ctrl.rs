//! P1 v2 Block 7 (`PAGE_LIST_CTRL`): List / Hero Carousel / 3x2 Grid Controller,
//! Dynamic Search, New Channel Wizard Launch, Quick Actions Sheet & Filter Cycling.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, key, krx_entry};
use shared::*;

const ACTIONS_SHEET: &[u8] =
    b"Tune to VFO\0New Ch Wizard\0Edit Channel\0Pick Icon\0Search Ch\0Toggle Fav\0Toggle Skip\0Batch Filter\0Duplicate\0Move Up\0Move Down\0Jump to #\0Quick +VFO\0Delete Ch\0";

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
    st.search_len = 0;
    st.sel = 0;
    st.top = 0;
    st.slide_q4 = if dir < 0 { -(20 << 4) } else { 20 << 4 };
    queue_blk(st, PAGE_IO, CMD_IO_SCAN, 0);
}

#[inline(never)]
fn start_wizard(api: &KrxApiTable, st: &mut ChState) {
    st.view = VIEW_WIZARD;
    st.wiz_step = 0;
    st.wiz_sub = 0;
    st.slide_q4 = 24 << 4;
    queue_blk(st, PAGE_WIZARD_CTRL, CMD_SUB_ACTION, 0);
    api.set_status_title(b"New Channel");
}

#[inline(never)]
fn step_sel(st: &mut ChState, dir: i8) {
    if st.view_total == 0 { return; }
    st.sel = if dir < 0 {
        if st.sel == 0 { st.view_total - 1 } else { st.sel - 1 }
    } else if st.sel + 1 >= st.view_total {
        0
    } else {
        st.sel + 1
    };
    if st.layout == LAYOUT_CARDS {
        st.slide_q4 = if dir < 0 { -(28 << 4) } else { 28 << 4 };
    }
}

fn entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    let k = st.op_arg & 0x3F;
    let state = (st.op_arg >> 6) as u32;
    if state == key::STATE_HELD {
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
        key::UP | key::KEY2 => step_sel(st, -1),
        key::DOWN | key::KEY8 => step_sel(st, 1),
        key::KEY4 => {
            if st.layout != LAYOUT_LIST { step_sel(st, -1); } else { cycle_filter(st, -1); }
        }
        key::KEY6 => {
            if st.layout != LAYOUT_LIST { step_sel(st, 1); } else { cycle_filter(st, 1); }
        }
        key::KEY0 => cycle_filter(st, 1),
        key::KEY3 => {
            st.layout = (st.layout + 1) % 3;
            st.slide_q4 = 20 << 4;
            let m: &[u8] = match st.layout {
                LAYOUT_CARDS => b"Hero Cards",
                LAYOUT_GRID => b"3x2 Grid",
                _ => b"List View",
            };
            api.show_toast(m, 550);
        }
        key::KEY1 if st.view_total > 0 => {
            st.icon_ret_view = VIEW_LIST;
            queue_blk(st, PAGE_IO, CMD_IO_LOAD_CUR, 0);
            st.view = VIEW_ICONS;
            api.set_status_title(b"Pick Icon");
        }
        key::KEY5 => start_wizard(api, st),
        key::KEY7 if st.view_total > 0 => {
            queue_blk(st, PAGE_IO, CMD_IO_LOAD_CUR, 0);
            queue_blk(st, PAGE_OPS, CMD_OPS_TOGGLE_FAV, 0);
        }
        key::KEY9 => {
            let cur = &st.search_buf[..st.search_len as usize];
            api.prompt_text(MODAL_SEARCH, b"Search Ch", cur, 12);
        }
        key::MENU => {
            if st.view_total == 0 {
                start_wizard(api, st);
            } else {
                queue_blk(st, PAGE_IO, CMD_IO_TUNE, 0);
            }
        }
        key::STAR => {
            st.view = VIEW_ZONES;
            st.zone_sel = st.filter;
            st.slide_q4 = 20 << 4;
            api.set_status_title(b"Zones");
        }
        key::HASH => {
            api.show_sheet(MODAL_ACTIONS, b"Channel Actions", ACTIONS_SHEET, 0, false);
        }
        key::EXIT => {
            if st.search_len > 0 {
                st.search_len = 0;
                st.sel = 0;
                st.top = 0;
                queue_blk(st, PAGE_IO, CMD_IO_SCAN, 0);
                api.show_toast(b"Search Cleared", 500);
                return 1;
            }
            return 0;
        }
        _ => {}
    }
    if st.sel < st.top { st.top = st.sel; }
    else if st.sel >= st.top + 3 { st.top = st.sel - 2; }
    1
}

krx_entry!(entry);
