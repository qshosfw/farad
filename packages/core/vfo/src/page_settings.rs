//! P1 v2 Block 3 (`PAGE_SETTINGS`): Streamlined Native Farad `KRX_WIDGET_MENU_ITEM` VFO & Radio
//! Settings with Settings-Style Outline Edit Mode (`ROW_OUTLINE` + arrows) & Fast Key-Hold Repeat.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KrxApiTable, key, krx_entry,
    nav::{ROW_ARROW_LEFT, ROW_ARROW_RIGHT, ROW_OUTLINE, ROW_SELECTED, ROW_TOGGLE, ROW_TOGGLE_ON, nav_dir},
    nth_packed_slice, prop,
};
use shared::*;

const ITEM_COUNT: u8 = 12;
// Toggles: 8=Outline, 9=SQL Caret, 11=Auto DX
const TOGGLE_MASK: u16 = (1 << 8) | (1 << 9) | (1 << 11);
const ITEM_LABELS: &[u8] = b"Layout\0Ch Display\0Digit Font\0Text Font\0Digit Anim\0Meter\0TX Style\0RX Style\0Outline\0SQL Caret\0Watch\0Auto DX\0";

#[inline(never)]
fn nth(tbl: &'static [u8], i: u8) -> &'static [u8] {
    nth_packed_slice(tbl, i)
}

#[inline(always)]
fn tog_flags(cfg_flags: u16, mask: u16) -> u8 {
    ROW_TOGGLE | if (cfg_flags & mask) != 0 { ROW_TOGGLE_ON } else { 0 }
}

#[inline(never)]
fn render_settings(api: &KrxApiTable, st: &VfoState) {
    api.clear();
    let mut row = 0u8;
    while row < 4 {
        let idx = st.set_top + row;
        if idx >= ITEM_COUNT {
            break;
        }
        let y = 10 + (row as i16) * 13;
        let is_sel = idx == st.set_sel;
        let mut flags = if is_sel { ROW_SELECTED } else { 0 };
        if is_sel && st.menu_editing != 0 {
            flags |= ROW_OUTLINE | ROW_ARROW_LEFT | ROW_ARROW_RIGHT;
        }
        let val: &[u8] = if ((TOGGLE_MASK >> idx) & 1) != 0 {
            let m = if idx == 8 { CFG_FLAG_HALO } else if idx == 9 { CFG_FLAG_SQL_CARET } else { CFG_FLAG_AUTO_DX };
            flags |= tog_flags(st.cfg.flags, m);
            b""
        } else {
            match idx {
                0 => nth(LAYOUT_NAMES, st.cfg.layout_id),
                1 => nth(CH_DISP_NAMES, st.cfg.ch_display_mode & 3),
                2 => nth(FONT_NAMES, st.cfg.digit_font_id),
                3 => nth(TEXT_FONT_NAMES, st.cfg.text_font_id & 1),
                4 => nth(ANIM_STYLE_NAMES, st.cfg.anim_style),
                5 => nth(METER_NAMES, st.cfg.meter_style),
                6 => nth(TX_STYLE_NAMES, st.cfg.tx_style),
                7 => nth(RX_STYLE_NAMES, st.cfg.rx_style),
                _ => nth(WATCH_NAMES, st.cfg.watch_mode),
            }
        };
        api.draw_menu_item(y, nth(ITEM_LABELS, idx), val, 0xFF, flags);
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
            st.cfg.ch_display_mode = wrap(st.cfg.ch_display_mode & 3, dir, 4);
            st.marquee_px = 0;
        }
        2 => {
            st.cfg.digit_font_id = wrap(st.cfg.digit_font_id, dir, FONT_COUNT);
            queue_blk(st, PAGE_FONTS, 0, 0);
        }
        3 => st.cfg.text_font_id ^= 1,
        4 => st.cfg.anim_style = wrap(st.cfg.anim_style, dir, ANIM_COUNT),
        5 => st.cfg.meter_style = wrap(st.cfg.meter_style, dir, METER_COUNT),
        6 => st.cfg.tx_style = wrap(st.cfg.tx_style, dir, TX_STYLE_COUNT),
        7 => st.cfg.rx_style = wrap(st.cfg.rx_style, dir, RX_STYLE_COUNT),
        8 => st.cfg.flags ^= CFG_FLAG_HALO,
        9 => st.cfg.flags ^= CFG_FLAG_SQL_CARET,
        10 => {
            st.cfg.watch_mode = wrap(st.cfg.watch_mode, dir, 5);
            select_vfo_watch(api, st.active_slot, st.cfg.watch_mode);
        }
        11 => st.cfg.flags ^= CFG_FLAG_AUTO_DX,
        _ => {}
    }
    queue_blk(st, PAGE_STORAGE, CMD_STO_SAVE_CFG, 0);
}

#[inline(never)]
fn on_settings_key(api: &KrxApiTable, st: &mut VfoState, packed: u8) -> u32 {
    let k = packed & 0x3F;
    let state = (packed >> 6) as u32;
    if state != key::STATE_PRESSED {
        return u32::from(k != key::EXIT || (state == key::STATE_RELEASED && st.return_to_settings == 0));
    }
    let d = nav_dir(k, st.nav_layout, st.menu_editing != 0);
    if d != 0 {
        if st.menu_editing != 0 || k == key::KEY4 || k == key::KEY6 {
            adjust_setting(api, st, d);
        } else {
            st.set_sel = wrap(st.set_sel, d, ITEM_COUNT);
            if st.set_sel < st.set_top {
                st.set_top = st.set_sel;
            } else if st.set_sel >= st.set_top + 4 {
                st.set_top = st.set_sel - 3;
            }
        }
        return 1;
    }
    if k == key::MENU || k == key::KEY5 {
        if ((TOGGLE_MASK >> st.set_sel) & 1) != 0 {
            adjust_setting(api, st, 1);
        } else {
            st.menu_editing ^= 1;
        }
        return 1;
    }
    if k == key::EXIT {
        if st.menu_editing != 0 {
            st.menu_editing = 0;
            st.exit_swallow = 1;
            return 1;
        }
        if st.return_to_settings != 0 {
            return 0;
        }
        st.ui_mode = st.nav_prev;
        st.exit_swallow = 1;
        queue_blk(st, PAGE_OPS, CMD_OPS_SYNC_SB, 0);
        return 1;
    }
    0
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
            st.set_sel = if st.op_arg == 1 { 2 } else { 0 };
            st.set_top = 0;
            st.menu_editing = 0;
            api.set_status_title(b"VFO & Radio");
        }
        _ => {}
    }
    1
}

krx_entry!(entry);
