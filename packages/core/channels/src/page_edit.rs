//! P1 v2 Block 2 (`PAGE_EDIT`): Full Canonical Channel Inspector & Editor (`draw_menu_item`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, icon, key, krx_entry, nth_packed_slice};
use shared::*;

const ROW_SELECTED: u8 = 1 << 0;
const ROW_TOGGLE: u8 = 1 << 3;
const ROW_TOGGLE_ON: u8 = 1 << 4;

const ITEM_COUNT: u8 = 10;
const LABELS: &[u8] =
    b"Mode\0Power\0Width\0Squelch\0Skip Scan\0TX Inhibit\0Busy Lock\0Reverse\0Compander\0Delete Ch\0";
const ICONS: [u8; 10] = [
    icon::VFO, icon::SIGNAL, icon::SIGNAL, icon::LEVELS, icon::APPS, icon::LOCK, icon::SIGNAL,
    icon::VFO, icon::AUDIO, icon::TRASH,
];

#[inline(never)]
fn wrap(cur: u8, dir: i8, max: u8) -> u8 {
    if dir < 0 {
        if cur == 0 { max - 1 } else { cur - 1 }
    } else if cur + 1 >= max {
        0
    } else {
        cur + 1
    }
}

#[inline(never)]
fn render_edit(api: &KrxApiTable, st: &ChState) {
    api.clear();
    let ch = &st.cur;
    let sq = [b'0' + ch.squelch_level.min(9)];
    let mut row = 0u8;
    while row < 4 {
        let idx = st.edit_top + row;
        if idx >= ITEM_COUNT { break; }
        let y = 10 + (row as i16) * 13;
        let mut flags = if idx == st.edit_sel { ROW_SELECTED } else { 0 };
        let val: &[u8] = match idx {
            0 => nth_packed_slice(MOD_NAMES, ch.modulation),
            1 => {
                let pi = if ch.power_mw >= 4000 { 2 } else if ch.power_mw >= 1500 { 1 } else { 0 };
                nth_packed_slice(PWR_NAMES, pi)
            }
            2 => nth_packed_slice(BW_NAMES, u8::from((ch.flags & CH_FLAG_WIDE) == 0)),
            3 => &sq,
            4 => { flags |= ROW_TOGGLE | if (ch.flags & CH_FLAG_SKIP) != 0 { ROW_TOGGLE_ON } else { 0 }; b"" }
            5 => { flags |= ROW_TOGGLE | if (ch.flags & CH_FLAG_TX_INHIBIT) != 0 { ROW_TOGGLE_ON } else { 0 }; b"" }
            6 => { flags |= ROW_TOGGLE | if (ch.flags & CH_FLAG_BCLO) != 0 { ROW_TOGGLE_ON } else { 0 }; b"" }
            7 => { flags |= ROW_TOGGLE | if (ch.flags & CH_FLAG_REVERSE) != 0 { ROW_TOGGLE_ON } else { 0 }; b"" }
            8 => nth_packed_slice(COMP_NAMES, ch.compand & 3),
            _ => b"DEL",
        };
        api.draw_menu_item(y, nth_packed_slice(LABELS, idx), val, ICONS[idx as usize], flags);
        row += 1;
    }
    api.draw_scrollbar(125, 10, 52, st.edit_top as u16, ITEM_COUNT as u16, 4);
    api.commit();
}

#[inline(never)]
fn adjust(st: &mut ChState, dir: i8) {
    let ch = &mut st.cur;
    match st.edit_sel {
        0 => ch.modulation = wrap(ch.modulation, dir, 11),
        1 => {
            let cur = if ch.power_mw >= 4000 { 2 } else if ch.power_mw >= 1500 { 1 } else { 0 };
            const MW: [u16; 3] = [500, 2000, 5000];
            ch.power_mw = MW[wrap(cur, dir, 3) as usize];
        }
        2 => ch.flags ^= CH_FLAG_WIDE,
        3 => ch.squelch_level = (ch.squelch_level as i8 + dir).clamp(0, 9) as u8,
        4 => ch.flags ^= CH_FLAG_SKIP,
        5 => ch.flags ^= CH_FLAG_TX_INHIBIT,
        6 => ch.flags ^= CH_FLAG_BCLO,
        7 => ch.flags ^= CH_FLAG_REVERSE,
        8 => ch.compand = wrap(ch.compand & 3, dir, 4),
        _ => {}
    }
    st.edit_dirty = 1;
}

#[inline(never)]
fn on_key(api: &KrxApiTable, st: &mut ChState, packed: u8) -> u32 {
    let k = packed & 0x3F;
    let state = (packed >> 6) as u32;
    if state == key::STATE_HELD {
        if k == key::UP || k == key::DOWN || k == key::KEY4 || k == key::KEY6 {
            st.hold_dir = if k == key::UP || k == key::KEY6 { 1 } else { -1 };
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
            else if st.edit_sel >= st.edit_top + 4 { st.edit_top = st.edit_sel - 3; }
        }
        key::KEY4 => if st.edit_sel < 9 { adjust(st, -1); }
        key::KEY6 | key::MENU | key::STAR => {
            if st.edit_sel == 9 {
                queue_blk(st, PAGE_IO, CMD_IO_DELETE, 0);
                st.view = VIEW_LIST;
                api.set_status_title(b"Channels");
            } else {
                adjust(st, 1);
            }
        }
        key::EXIT => {
            if st.edit_dirty != 0 {
                queue_blk(st, PAGE_IO, CMD_IO_SAVE_CUR, 0);
            }
            st.view = VIEW_LIST;
            st.exit_swallow = 1;
            api.set_status_title(b"Channels");
        }
        _ => {}
    }
    1
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    match cmd as u8 {
        CMD_RENDER => { render_edit(api, st); 1 }
        CMD_KEY => on_key(api, st, st.op_arg),
        _ => 0,
    }
}

krx_entry!(entry);
