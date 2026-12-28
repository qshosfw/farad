//! P1 v2 Block 8 (`PAGE_EDIT_CTRL`): Channel Editor Input Controller, Modal Prompts & Confirmed Delete.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, key, krx_entry, textinput};
use shared::*;

#[inline(never)]
fn parse_u32(s: &[u8]) -> u32 {
    let mut v = 0u32;
    let mut i = 0usize;
    while i < s.len() {
        let c = s[i];
        if c >= b'0' && c <= b'9' { v = v.saturating_mul(10).saturating_add((c - b'0') as u32); }
        i += 1;
    }
    v
}

#[inline(never)]
fn restore_text(api: &KrxApiTable, st: &mut ChState) -> u32 {
    let mut scratch = [0u8; 80];
    let mut out = [0u8; 20];
    let Some((tag, confirmed, n)) = textinput::take_result_with_scratch(api, &mut scratch, &mut out) else {
        return 0;
    };
    if api.ipc_handoff_take(HANDOFF_DRAFT, &mut scratch) >= 72 {
        st.view = scratch[0];
        st.filter = scratch[1];
        st.wiz_step = scratch[2];
        st.edit_sel = scratch[3];
        st.sel = u16::from_le_bytes([scratch[4], scratch[5]]);
        st.cur_phys = u16::from_le_bytes([scratch[6], scratch[7]]);
        let dst = unsafe { core::slice::from_raw_parts_mut(&mut st.cur as *mut ChannelRec as *mut u8, 64) };
        let mut i = 0usize;
        while i < 64 { dst[i] = scratch[8 + i]; i += 1; }
    }
    if !confirmed { return 1; }
    match tag {
        MODAL_RENAME_CH => {
            let len = n.min(16);
            let mut i = 0usize;
            while i < 16 { st.cur.name[i] = if i < len { out[i] } else { 0 }; i += 1; }
            st.edit_dirty = 1;
        }
        MODAL_SEARCH => {
            let len = n.min(12);
            let mut i = 0usize;
            while i < len { st.search_buf[i] = out[i]; i += 1; }
            st.search_len = len as u8;
            st.sel = 0; st.top = 0; st.view = VIEW_LIST;
            queue_blk(st, PAGE_IO, CMD_IO_SCAN, 0);
        }
        MODAL_FREQ_RX => {
            let khz = parse_u32(&out[..n]);
            if khz >= 18_000 && khz <= 1_300_000 {
                let new_rx = khz * 1_000;
                if st.cur.tx_frequency_hz == st.cur.rx_frequency_hz || st.cur.tx_frequency_hz == 0 {
                    st.cur.tx_frequency_hz = new_rx;
                }
                st.cur.rx_frequency_hz = new_rx;
                st.edit_dirty = 1;
            }
        }
        MODAL_JUMP_CH => {
            st.modal_val = parse_u32(&out[..n]);
            queue_blk(st, PAGE_IO, CMD_IO_JUMP, 0);
        }
        MODAL_ADD_ZONE | MODAL_RENAME_ZONE => {
            let len = n.min(12);
            let mut i = 0usize;
            while i < len { st.modal_buf[i] = out[i]; i += 1; }
            st.modal_len = len as u8;
            if len > 0 {
                let c = if tag == MODAL_ADD_ZONE { CMD_STO_ADD_ZONE } else { CMD_STO_RENAME_ZONE };
                queue_blk(st, PAGE_STORE, c, 0);
            }
        }
        _ => {}
    }
    1
}

const ITEM_COUNT: u8 = 15;

#[inline(never)]
fn wrap(cur: u8, dir: i8, max: u8) -> u8 {
    if dir < 0 {
        if cur == 0 { max - 1 } else { cur - 1 }
    } else if cur + 1 >= max { 0 } else { cur + 1 }
}

#[inline(never)]
fn cycle_offset(ch: &mut ChannelRec, dir: i8) {
    let cur = if ch.tx_frequency_hz == 0 || ch.tx_frequency_hz == ch.rx_frequency_hz { 0u8 }
        else if ch.tx_frequency_hz == ch.rx_frequency_hz.saturating_sub(600_000) { 1 }
        else if ch.tx_frequency_hz == ch.rx_frequency_hz.saturating_add(600_000) { 2 }
        else if ch.tx_frequency_hz == ch.rx_frequency_hz.saturating_sub(5_000_000) { 3 }
        else { 4 };
    ch.tx_frequency_hz = match wrap(cur, dir, 5) {
        1 => ch.rx_frequency_hz.saturating_sub(600_000),
        2 => ch.rx_frequency_hz.saturating_add(600_000),
        3 => ch.rx_frequency_hz.saturating_sub(5_000_000),
        4 => ch.rx_frequency_hz.saturating_add(5_000_000),
        _ => ch.rx_frequency_hz,
    };
}

#[inline(never)]
fn adjust(api: &KrxApiTable, st: &mut ChState, dir: i8) {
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
        4 => cycle_offset(ch, dir),
        5 => ch.modulation = wrap(ch.modulation, dir, 11),
        6 => {
            let cur = if ch.power_mw >= 4000 { 2 } else if ch.power_mw >= 1500 { 1 } else { 0 };
            const MW: [u16; 3] = [500, 2000, 5000];
            ch.power_mw = MW[wrap(cur, dir, 3) as usize];
        }
        7 => ch.flags ^= CH_FLAG_WIDE,
        8 => ch.squelch_level = (ch.squelch_level as i8 + dir).clamp(0, 9) as u8,
        9 => {
            let cur_b = (ch.zone_mask & 0x0F).max(1);
            let next = if dir < 0 { cur_b.wrapping_sub(1) & 0x0F } else { (cur_b + 1) & 0x0F };
            ch.zone_mask = (ch.zone_mask & !0x0F) | (next.max(1) as u16);
        }
        10 => ch.flags ^= CH_FLAG_SKIP,
        11 => ch.flags ^= CH_FLAG_TX_INHIBIT,
        12 => ch.flags ^= CH_FLAG_BCLO,
        13 => ch.flags ^= CH_FLAG_REVERSE,
        _ => return,
    }
    st.edit_dirty = 1;
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    if cmd as u8 == CMD_SUB_ACTION {
        return restore_text(api, st);
    }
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
        key::KEY6 | key::MENU | key::STAR => {
            if st.edit_sel == 14 {
                queue_blk(st, PAGE_ACTIONS, CMD_SUB_ACTION, 15);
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
