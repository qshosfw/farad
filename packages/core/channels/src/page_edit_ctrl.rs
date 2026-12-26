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
        0 => {
            let nl = name_len(&ch.name);
            api.prompt_text(MODAL_RENAME_CH, b"Channel Name", &ch.name[..nl], 16);
            return;
        }
        1 => {
            st.icon_ret_view = VIEW_EDIT;
            st.icon_sel = rec_icon_raw(ch);
            st.view = VIEW_ICONS;
            api.set_status_title(b"Pick Icon");
            return;
        }
        2 => rec_toggle_fav(ch),
        3 => {
            let khz = api.udivmod(ch.rx_frequency_hz, 1_000) as i32;
            api.prompt_number(MODAL_FREQ_RX, b"RX Freq (kHz)", b"kHz", khz, 18_000, 1_300_000, 5, 0);
            return;
        }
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
        }
        return 1;
    }
    if state != key::STATE_PRESSED { return 1; }
    match k {
        key::UP | key::KEY2 | key::DOWN | key::KEY8 => {
            let dir: i8 = if k == key::UP || k == key::KEY2 { -1 } else { 1 };
            st.edit_sel = wrap(st.edit_sel, dir, ITEM_COUNT);
            if st.edit_sel < st.edit_top { st.edit_top = st.edit_sel; }
            else if st.edit_sel >= st.edit_top + 3 { st.edit_top = st.edit_sel - 2; }
        }
        key::KEY4 => if st.edit_sel < 14 { adjust(api, st, -1); }
        key::KEY6 | key::MENU | key::STAR => {
            if st.edit_sel == 14 {
                api.show_confirm(MODAL_DEL_CONFIRM, b"Delete Ch?", b"Remove channel?", b"Delete", b"Cancel", 500);
            } else {
                adjust(api, st, 1);
            }
        }
        key::EXIT => {
            if st.edit_dirty != 0 { queue_blk(st, PAGE_OPS, CMD_OPS_SAVE_CUR, 0); }
            st.view = VIEW_LIST;
            st.exit_swallow = 1;
            api.set_status_title(b"Channels");
        }
        _ => {}
    }
    1
}

krx_entry!(entry);
