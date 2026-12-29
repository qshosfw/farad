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

const ITEM_COUNT: u8 = 13;
// Toggles: 9=Outline, 10=SQL Caret, 12=Auto DX
const TOGGLE_MASK: u16 = (1 << 9) | (1 << 10) | (1 << 12);
const ITEM_LABELS: &[u8] = b"Layout\0Ch Display\0Ch Align\0Digit Font\0Name Style\0Digit Anim\0Meter\0TX Style\0RX Style\0Outline\0SQL Caret\0Watch\0Auto DX\0";
// Single flat value pool (zero per-table fat-pointer overhead):
// 0..5 Layout, 5..11 ChDisp, 11..14 ChAlign, 14..23 Font, 23..27 NameStyle,
// 27..30 Anim, 30..34 Meter, 34..37 TxStyle, 37..41 RxStyle, 41..46 Watch
const VAL_POOL: &[u8] = b"\
Dual\0Mono\0Triple\0Scope\0DX/CW\0\
Freq\0Name\0Name+Frq\0Frq+Name\0Name+Ch\0Ch+Frq\0\
Center\0Left\0Right\0\
Modern\0Classic\0Slashed\0Heavy\0Narrow\0Compact\0Terminus\0Rounded\07-Seg\0\
Bold\0Clean\0Pill\0Tiny\0\
Roll\0Slide\0Off\0\
Segments\0Blocks\0Solid\0Slim\0\
Invert\0Border\0Clean\0\
Border\0Dither\0Invert\0Clean\0\
Off\0Dual\0Prio\0Adap\0Trip\0";
const VAL_BASE: [u8; 13] = [0, 5, 11, 14, 23, 27, 30, 34, 37, 0, 0, 41, 0];
// Byte offset inside `VfoCfg` for simple u8 settings (0xFF = special/toggle)
const CFG_OFF: [u8; 13] = [12, 0xFF, 0xFF, 15, 16, 58, 13, 57, 56, 0xFF, 0xFF, 18, 0xFF];
const CFG_MAX: [u8; 13] = [LAYOUT_COUNT, CH_DISP_COUNT, CH_ALIGN_COUNT, FONT_COUNT, NAME_STYLE_COUNT, ANIM_COUNT, METER_COUNT, TX_STYLE_COUNT, RX_STYLE_COUNT, 0, 0, 5, 0];

#[inline(never)]
fn nth(tbl: &'static [u8], i: u8) -> &'static [u8] {
    nth_packed_slice(tbl, i)
}

#[inline(always)]
fn tog_mask(idx: u8) -> u16 {
    if idx == 9 { CFG_FLAG_HALO } else if idx == 10 { CFG_FLAG_SQL_CARET } else { CFG_FLAG_AUTO_DX }
}

#[inline(never)]
fn render_settings(api: &KrxApiTable, st: &VfoState) {
    api.clear();
    let cfg_ptr = &st.cfg as *const VfoCfg as *const u8;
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
            flags |= ROW_TOGGLE | if (st.cfg.flags & tog_mask(idx)) != 0 { ROW_TOGGLE_ON } else { 0 };
            b""
        } else {
            let off = unsafe { *CFG_OFF.as_ptr().add(idx as usize) };
            let v = if off != 0xFF {
                unsafe { *cfg_ptr.add(off as usize) }
            } else if idx == 1 {
                ch_disp(st.cfg.ch_display_mode)
            } else {
                ch_align(st.cfg.ch_display_mode)
            };
            let base = unsafe { *VAL_BASE.as_ptr().add(idx as usize) };
            nth(VAL_POOL, base + v)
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
    let idx = st.set_sel;
    if ((TOGGLE_MASK >> idx) & 1) != 0 {
        st.cfg.flags ^= tog_mask(idx);
    } else if idx == 1 {
        let d = wrap(ch_disp(st.cfg.ch_display_mode), dir, CH_DISP_COUNT);
        st.cfg.ch_display_mode = pack_ch_disp(d, ch_align(st.cfg.ch_display_mode));
        st.marquee_px = 0;
    } else if idx == 2 {
        let a = wrap(ch_align(st.cfg.ch_display_mode), dir, CH_ALIGN_COUNT);
        st.cfg.ch_display_mode = pack_ch_disp(ch_disp(st.cfg.ch_display_mode), a);
        st.marquee_px = 0;
    } else {
        let off = unsafe { *CFG_OFF.as_ptr().add(idx as usize) };
        let max = unsafe { *CFG_MAX.as_ptr().add(idx as usize) };
        let p = unsafe { (&mut st.cfg as *mut VfoCfg as *mut u8).add(off as usize) };
        unsafe { *p = wrap(*p, dir, max); }
        if idx == 3 {
            queue_blk(st, PAGE_FONTS, 0, 0);
        } else if idx == 11 {
            select_vfo_watch(api, st.active_slot, st.cfg.watch_mode);
        }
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
            st.set_sel = if st.op_arg == 1 { 3 } else { 0 };
            st.set_top = 0;
            st.menu_editing = 0;
            api.set_status_title(b"VFO & Radio");
        }
        _ => {}
    }
    1
}

krx_entry!(entry);
