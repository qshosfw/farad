//! P1 v2 Block 12 (`PAGE_EDIT_CTRL`): Complete 24-Setting Channel Editor Controller.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, key, krx_entry};
use shared::*;

const ITEM_COUNT: u8 = 24;

#[inline(never)]
fn wrap(cur: u8, dir: i8, max: u8, allow_wrap: bool) -> u8 {
    if dir < 0 {
        if cur == 0 { if allow_wrap { max - 1 } else { 0 } } else { cur - 1 }
    } else if cur + 1 >= max {
        if allow_wrap { 0 } else { max - 1 }
    } else {
        cur + 1
    }
}

#[inline(never)]
fn adjust(st: &mut ChState, dir: i8) {
    let ch = &mut st.cur;
    match st.edit_sel {
        0 => {
            if st.edit_dirty != 0 { queue_blk(st, PAGE_OPS, CMD_OPS_SAVE_CUR, 0); }
            queue_blk(st, PAGE_TEXT_IPC, CMD_SUB_ACTION, MODAL_RENAME_CH);
            return;
        }
        1 => {
            if st.edit_dirty != 0 { queue_blk(st, PAGE_OPS, CMD_OPS_SAVE_CUR, 0); }
            st.icon_ret_view = VIEW_EDIT;
            queue_blk(st, PAGE_ICON_IPC, CMD_SUB_ACTION, 0);
            return;
        }
        2 => rec_toggle_fav(ch),
        3 => { queue_blk(st, PAGE_FREQ_CTRL, CMD_SUB_ACTION, VIEW_EDIT); return; }
        4 => { queue_blk(st, PAGE_FREQ_CTRL, CMD_SUB_ACTION, VIEW_EDIT | 0x10); return; }
        5 => { queue_blk(st, PAGE_PICKER, 0, 5); return; }
        6 => ch.modulation = wrap(ch.modulation, dir, 11, true),
        7 => {
            let cur = if ch.power_mw >= 4000 { 2 } else if ch.power_mw >= 1500 { 1 } else { 0 };
            const MW: [u16; 3] = [500, 2000, 5000];
            ch.power_mw = MW[wrap(cur, dir, 3, true) as usize];
        }
        8 => set_ch_bw(ch, wrap(ch_bw_idx(ch), dir, BW_COUNT, true)),
        9 => {
            let next = wrap(ch_step_idx(ch.step_hz_x10), dir, 8, true);
            ch.step_hz_x10 = STEP_VALS_X10[next as usize];
        }
        10 => { queue_blk(st, PAGE_TONE, CMD_SUB_ACTION, 1); return; }
        11 => { queue_blk(st, PAGE_TONE, CMD_SUB_ACTION, 0); return; }
        12 => ch.squelch_level = (ch.squelch_level as i8 + dir).clamp(0, 9) as u8,
        13 => {
            let zc = st.zone_count.clamp(1, 16);
            ch.zone_mask = 1u16 << wrap(ch_zone_idx(ch), dir, zc, true);
        }
        14 => ch.scram_mode = (ch.scram_mode as i8 + dir).clamp(0, 10) as u8,
        15 => ch.compand = wrap(ch.compand.min(3), dir, 4, true),
        16 => ch.roger = wrap(ch.roger.min(3), dir, 4, true),
        17 => ch.ste = wrap(ch.ste.min(4), dir, 5, true),
        18 => ch.mic_gain = (ch.mic_gain as i8 + dir).clamp(0, 5) as u8,
        19 => ch.flags ^= CH_FLAG_SKIP,
        20 => ch.flags ^= CH_FLAG_TX_INHIBIT,
        21 => ch.flags ^= CH_FLAG_BCLO,
        22 => ch.flags ^= CH_FLAG_REVERSE,
        _ => return,
    }
    st.edit_dirty = 1;
}

fn entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    let k = st.op_arg & 0x3F;
    if ((st.op_arg >> 6) as u32) != key::STATE_PRESSED { return 1; }
    let d = match k {
        key::KEY2 => -1,
        key::KEY8 => 1,
        _ => nav_step(api, k),
    };
    if d != 0 {
        st.edit_sel = wrap(st.edit_sel, d, ITEM_COUNT, st.hold_dir == 0);
        if st.edit_sel < st.edit_top { st.edit_top = st.edit_sel; }
        else if st.edit_sel >= st.edit_top + 4 { st.edit_top = st.edit_sel - 3; }
        return 1;
    }
    match k {
        key::KEY4 => if st.edit_sel < 23 { adjust(st, -1); }
        key::KEY6 => if st.edit_sel < 23 { adjust(st, 1); }
        key::MENU | key::STAR => {
            if st.edit_sel == 23 {
                queue_blk(st, PAGE_ACTIONS, CMD_SUB_ACTION, 0xFF);
            } else if matches!(st.edit_sel, 5..=9 | 13 | 15..=17) {
                queue_blk(st, PAGE_PICKER, 0, st.edit_sel);
            } else {
                adjust(st, 1);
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
