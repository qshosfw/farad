//! P1 v2 Block 3 (`PAGE_SETTINGS`): Native Farad `KRX_WIDGET_MENU_ITEM` VFO & Radio Settings
//! (opened via OS `Settings -> Radio` (`hook = "settings.radio"`), `Settings -> Display` (`VFO Fonts`),
//! OR from VFO's floating menu `[Settings>]`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, icon, key, krx_entry, nth_packed_slice};
use shared::*;

const ROW_SELECTED: u8 = 1 << 0;
const ROW_TOGGLE: u8 = 1 << 3;
const ROW_TOGGLE_ON: u8 = 1 << 4;

const ITEM_COUNT: u8 = 12;
const ITEM_LABELS: &[u8] =
    b"Layout\0Digit Font\0Digit Anim\0Meter\0TX Style\0RX Style\0Halo\0SQL Caret\0TX Bar\0Watch\0TX Pin\0Auto DX\0";
const ICONS: [u8; 12] = [
    icon::DISPLAY, icon::DISPLAY, icon::GEAR, icon::APP_DIAG, icon::BATTERY, icon::APP_RADIO,
    icon::APP_TORCH, icon::AUDIO, icon::DEVICE, icon::VFO, icon::SECURITY, icon::SYSTEM,
];
const TX_BAR_NAMES: &[u8] = b"Mic dB\0Mic+TOT\0TX Pwr\0Pwr+mA\0";
const PIN_NAMES: &[u8] = b"Pin VFO\0Follow\0";

#[inline(always)]
fn nth(tbl: &'static [u8], i: u8) -> &'static [u8] {
    nth_packed_slice(tbl, i)
}

#[inline(never)]
fn render_settings(api: &KrxApiTable, st: &VfoState) {
    api.clear();
    let mut row = 0u8;
    while row < 4 {
        let idx = st.set_top + row;
        if idx >= ITEM_COUNT { break; }
        let y = 10 + (row as i16) * 13;
        let mut flags = if idx == st.set_sel { ROW_SELECTED } else { 0 };
        let val: &[u8] = match idx {
            0 => nth(LAYOUT_NAMES, st.cfg.layout_id),
            1 => nth(FONT_NAMES, st.cfg.digit_font_id),
            2 => nth(ANIM_STYLE_NAMES, st.cfg.anim_style),
            3 => nth(METER_NAMES, st.cfg.meter_style),
            4 => nth(TX_STYLE_NAMES, st.cfg.tx_style),
            5 => nth(RX_STYLE_NAMES, st.cfg.rx_style),
            6 => { flags |= ROW_TOGGLE | if (st.cfg.flags & CFG_FLAG_HALO) != 0 { ROW_TOGGLE_ON } else { 0 }; b"" }
            7 => { flags |= ROW_TOGGLE | if (st.cfg.flags & CFG_FLAG_SQL_CARET) != 0 { ROW_TOGGLE_ON } else { 0 }; b"" }
            8 => nth(TX_BAR_NAMES, st.cfg.tx_bar_mode),
            9 => nth(WATCH_NAMES, st.cfg.watch_mode),
            10 => nth(PIN_NAMES, st.cfg.dw_tx_policy),
            _ => { flags |= ROW_TOGGLE | if (st.cfg.flags & CFG_FLAG_AUTO_DX) != 0 { ROW_TOGGLE_ON } else { 0 }; b"" }
        };
        api.draw_menu_item(y, nth(ITEM_LABELS, idx), val, ICONS[idx as usize], flags);
        row += 1;
    }
    api.draw_scrollbar(125, 10, 52, st.set_top as u16, ITEM_COUNT as u16, 4);
    api.commit();
}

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
fn adjust_setting(api: &KrxApiTable, st: &mut VfoState, dir: i8) {
    match st.set_sel {
        0 => st.cfg.layout_id = wrap(st.cfg.layout_id, dir, LAYOUT_COUNT),
        1 => {
            st.cfg.digit_font_id = wrap(st.cfg.digit_font_id, dir, FONT_COUNT);
            queue_blk(st, PAGE_FONTS, 0, 0);
        }
        2 => st.cfg.anim_style = wrap(st.cfg.anim_style, dir, ANIM_COUNT),
        3 => st.cfg.meter_style = wrap(st.cfg.meter_style, dir, METER_COUNT),
        4 => st.cfg.tx_style = wrap(st.cfg.tx_style, dir, TX_STYLE_COUNT),
        5 => st.cfg.rx_style = wrap(st.cfg.rx_style, dir, RX_STYLE_COUNT),
        6 => st.cfg.flags ^= CFG_FLAG_HALO,
        7 => st.cfg.flags ^= CFG_FLAG_SQL_CARET,
        8 => st.cfg.tx_bar_mode = wrap(st.cfg.tx_bar_mode, dir, 4),
        9 => {
            st.cfg.watch_mode = wrap(st.cfg.watch_mode, dir, 5);
            select_vfo_watch(api, st.active_slot, st.cfg.watch_mode);
        }
        10 => st.cfg.dw_tx_policy ^= 1,
        11 => st.cfg.flags ^= CFG_FLAG_AUTO_DX,
        _ => {}
    }
    queue_blk(st, PAGE_STORAGE, CMD_STO_SAVE_CFG, 0);
}

#[inline(never)]
fn on_settings_key(api: &KrxApiTable, st: &mut VfoState, packed: u8) -> u32 {
    let k = packed & 0x3F;
    let state = (packed >> 6) as u32;
    if state == key::STATE_RELEASED {
        return u32::from(k != key::EXIT || st.return_to_settings == 0);
    }
    if state == key::STATE_HELD {
        if k == key::EXIT {
            return 0;
        }
        if k == key::UP || k == key::DOWN || k == key::KEY4 || k == key::KEY6 {
            st.hold_dir = if k == key::UP || k == key::KEY6 { 1 } else { -1 };
            st.hold_key = k;
        }
        return 1;
    }
    if state != key::STATE_PRESSED {
        return 1;
    }
    match k {
        key::UP | key::KEY2 | key::DOWN | key::KEY8 => {
            let dir: i8 = if k == key::UP || k == key::KEY2 { -1 } else { 1 };
            st.set_sel = wrap(st.set_sel, dir, ITEM_COUNT);
            if st.set_sel < st.set_top { st.set_top = st.set_sel; }
            else if st.set_sel >= st.set_top + 4 { st.set_top = st.set_sel - 3; }
        }
        key::KEY4 => adjust_setting(api, st, -1),
        key::KEY6 | key::MENU | key::STAR => adjust_setting(api, st, 1),
        key::EXIT => {
            if st.return_to_settings != 0 {
                return 0; // Pop NavFrame cleanly back to OS Settings!
            }
            st.ui_mode = st.nav_prev;
            st.exit_swallow = 1;
            queue_blk(st, PAGE_OPS, CMD_OPS_SYNC_SB, 0);
        }
        _ => return 0,
    }
    1
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    match cmd as u8 {
        CMD_SET_RENDER => render_settings(api, st),
        CMD_SET_KEY => return on_settings_key(api, st, st.op_arg),
        CMD_SET_OPEN => {
            st.set_sel = if st.op_arg == 1 { 1 } else { 0 };
            st.set_top = 0;
            api.set_status_title(if st.op_arg == 1 { b"VFO Fonts" } else { b"VFO & Radio" });
        }
        _ => {}
    }
    1
}

krx_entry!(entry);
