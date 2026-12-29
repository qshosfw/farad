//! P1 v2 Block 8 (`PAGE_EDIT_CTRL`): Channel Editor Input Controller, Modal Prompts & Confirmed Delete.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, key, krx_entry};
use shared::*;

const ITEM_COUNT: u8 = 15;

#[inline(never)]
fn wrap(cur: u8, dir: i8, max: u8) -> u8 {
    if dir < 0 {
        if cur == 0 { max - 1 } else { cur - 1 }
    } else if cur + 1 >= max { 0 } else { cur + 1 }
}

#[inline(never)]
fn adjust(_api: &KrxApiTable, st: &mut ChState, dir: i8) {
    let ch = &mut st.cur;
    match st.edit_sel {
        0 => { queue_blk(st, PAGE_TEXT_IPC, CMD_SUB_ACTION, MODAL_RENAME_CH); return; }
        1 => {
            st.icon_ret_view = VIEW_EDIT;
            queue_blk(st, PAGE_ICON_IPC, CMD_SUB_ACTION, 0);
            return;
        }
        2 => rec_toggle_fav(ch),
        3 => { queue_blk(st, PAGE_TEXT_IPC, CMD_SUB_ACTION, MODAL_FREQ_RX); return; }
        4 => { queue_blk(st, PAGE_PICKER, 0, 4); return; }
        5 => ch.modulation = wrap(ch.modulation, dir, 11),
        6 => {
            let cur = if ch.power_mw >= 4000 { 2 } else if ch.power_mw >= 1500 { 1 } else { 0 };
            const MW: [u16; 3] = [500, 2000, 5000];
            ch.power_mw = MW[wrap(cur, dir, 3) as usize];
        }
        7 => set_ch_bw(ch, wrap(ch_bw_idx(ch), dir, 4)),
        8 => ch.squelch_level = (ch.squelch_level as i8 + dir).clamp(0, 9) as u8,
        9 => {
            let zc = st.zone_count.clamp(1, 16);
            let next = wrap(ch_zone_idx(ch), dir, zc);
            ch.zone_mask = 1u16 << next;
        }
        10 => ch.flags ^= CH_FLAG_SKIP,
        11 => ch.flags ^= CH_FLAG_TX_INHIBIT,
        12 => ch.flags ^= CH_FLAG_BCLO,
        13 => ch.flags ^= CH_FLAG_REVERSE,
        _ => return,
    }
    st.edit_dirty = 1;
}

fn entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    let k = st.op_arg & 0x3F;
    if ((st.op_arg >> 6) as u32) != key::STATE_PRESSED { return 1; }
    match k {
        key::UP | key::KEY2 | key::DOWN | key::KEY8 => {
            let dir: i8 = if k == key::UP || k == key::KEY2 { -1 } else { 1 };
            st.edit_sel = wrap(st.edit_sel, dir, ITEM_COUNT);
            if st.edit_sel < st.edit_top { st.edit_top = st.edit_sel; }
            else if st.edit_sel >= st.edit_top + 4 { st.edit_top = st.edit_sel - 3; }
        }
        key::KEY4 => if st.edit_sel < 14 { adjust(api, st, -1); }
        key::KEY6 => if st.edit_sel < 14 { adjust(api, st, 1); }
        key::MENU | key::STAR => {
            if st.edit_sel == 14 {
                queue_blk(st, PAGE_ACTIONS, CMD_SUB_ACTION, 15);
            } else if matches!(st.edit_sel, 4..=7 | 9) {
                queue_blk(st, PAGE_PICKER, 0, st.edit_sel);
            } else {
                adjust(api, st, 1);
            }
        }
        key::EXIT => {
            if st.edit_dirty != 0 { queue_blk(st, PAGE_OPS, CMD_OPS_SAVE_CUR, 0); }
            st.view = VIEW_LIST;
            st.cur_y = (st.top as i16) * 13;
            st.target_y = st.cur_y;
            st.slide_q4 = -16;
            st.exit_swallow = 1;
            queue_blk(st, PAGE_IO, CMD_IO_SCAN, 0);
            queue_blk(st, PAGE_LIST_HUD, CMD_KEY, 0);
        }
        _ => {}
    }
    1
}

krx_entry!(entry);
