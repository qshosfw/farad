//! P1 v2 Block 3 (`PAGE_SETTINGS`): Streamlined Native Farad `KRX_WIDGET_MENU_ITEM` VFO & Radio
//! Settings with Settings-Style Outline Edit Mode (`ROW_OUTLINE` + arrows) & Fast Key-Hold Repeat.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    COLOR_FILL, KrxApiTable, key, krx_entry,
    nav::{ROW_ARROW_LEFT, ROW_ARROW_RIGHT, ROW_OUTLINE, ROW_SELECTED, ROW_TOGGLE, ROW_TOGGLE_ON, nav_dir},
    nth_packed_slice,
};
use shared::*;

const ITEM_COUNT: u8 = 15;
// Toggles: 2=Font Halo, 11=Squelch Mark, 12=AFC Marker, 13=Live Tone, 14=Auto DX
const TOGGLE_MASK: u16 = (1 << 2) | (1 << 11) | (1 << 12) | (1 << 13) | (1 << 14);
const ITEM_LABELS: &[u8] = b"Layout\0Digit Font\0Font Halo\0Channel\0Alignment\0Name Badge\0S-Meter\0RX Frame\0TX Frame\0Animation\0Watch\0Squelch Mark\0AFC Marker\0Live Tone\0Auto DX\0";
// Single flat value pool (zero per-table fat-pointer overhead):
// 0..5 Layout, 5..14 Font, 14..20 Channel, 20..23 Alignment, 23..27 NameBadge,
// 27..31 S-Meter, 31..35 RxFrame, 35..38 TxFrame, 38..41 Animation, 41..46 Watch
const VAL_POOL: &[u8] = b"\
Dual\0Mono\0Triple\0Scope\0DX / CW\0\
Modern\0Classic\0Slashed\0Heavy\0Narrow\0Compact\0Terminus\0Rounded\07-Seg\0\
Freq\0Name\0Name+Freq\0Freq+Name\0Name+#\0#+Freq\0\
Center\0Left\0Right\0\
Plain\0Bold\0Pill\0Box\0\
Segments\0Blocks\0Solid\0Slim\0\
Border\0Dither\0Invert\0Clean\0\
Invert\0Border\0Clean\0\
Roll\0Slide\0Off\0\
Off\0Dual\0Priority\0Adaptive\0Triple\0";
const VAL_BASE: [u8; 15] = [0, 5, 0, 14, 20, 23, 27, 31, 35, 38, 41, 0, 0, 0, 0];
// Byte offset inside `VfoCfg` for simple u8 settings (0xFF = special/toggle)
const CFG_OFF: [u8; 15] = [12, 15, 0xFF, 0xFF, 0xFF, 16, 13, 56, 57, 58, 18, 0xFF, 0xFF, 0xFF, 0xFF];
// For toggle rows, CFG_MAX holds the CFG_FLAG_* bit index (0=Halo, 1=SQL Caret, 2=AFC Pip, 4=Live Tone, 3=Auto DX).
const CFG_MAX: [u8; 15] = [LAYOUT_COUNT, FONT_COUNT, 0, CH_DISP_COUNT, CH_ALIGN_COUNT, NAME_STYLE_COUNT, METER_COUNT, RX_STYLE_COUNT, TX_STYLE_COUNT, ANIM_COUNT, 5, 1, 2, 4, 3];

#[inline(never)]
fn nth(tbl: &'static [u8], i: u8) -> &'static [u8] {
    nth_packed_slice(tbl, i)
}

#[inline(never)]
fn q(st: &mut VfoState, b: u8, c: u8, a: u8) {
    queue_blk(st, b, c, a);
}

#[inline(always)]
fn tog_mask(idx: u8) -> u16 {
    1u16 << unsafe { *CFG_MAX.as_ptr().add(idx as usize) }
}

#[inline(never)]
fn item_val(st: &VfoState, idx: u8) -> &'static [u8] {
    let cfg_ptr = &st.cfg as *const VfoCfg as *const u8;
    let off = unsafe { *CFG_OFF.as_ptr().add(idx as usize) };
    let v = if off != 0xFF {
        unsafe { *cfg_ptr.add(off as usize) }
    } else if idx == 3 {
        ch_disp(st.cfg.ch_display_mode)
    } else {
        ch_align(st.cfg.ch_display_mode)
    };
    nth(VAL_POOL, unsafe { *VAL_BASE.as_ptr().add(idx as usize) } + v)
}

#[inline(never)]
fn put_io(dst: *mut u8, s: &[u8]) -> *mut u8 {
    let mut i = 0usize;
    while i < s.len() {
        unsafe { *dst.add(i) = *s.as_ptr().add(i); }
        i += 1;
    }
    unsafe {
        *dst.add(i) = 0;
        dst.add(i + 1)
    }
}

fn render_settings(api: &KrxApiTable, st: &mut VfoState) {
    if st.op_arg == 1 {
        let sel = st.set_sel;
        let p = put_io(st.io_buf.as_mut_ptr(), nth(ITEM_LABELS, sel));
        let _ = put_io(p, item_val(st, sel));
        st.menu_x_q4 = 0;
        q(st, PAGE_POPOVER, CMD_MENU_RENDER, 1);
        return;
    }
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
            flags |= ROW_TOGGLE | if (st.cfg.flags & tog_mask(idx)) != 0 { ROW_TOGGLE_ON } else { 0 };
            b""
        } else {
            item_val(st, idx)
        };
        api.draw_menu_item(y, nth(ITEM_LABELS, idx), val, 0xFF, flags);
        row += 1;
    }
    api.fill_rect(126, 10, 1, 52, COLOR_FILL);
    api.fill_rect(125, 10 + (((st.set_top as i16) * 55) >> 4), 3, 14, COLOR_FILL);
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
    } else if idx == 3 || idx == 4 {
        let m = st.cfg.ch_display_mode;
        let mut d = ch_disp(m);
        let mut a = ch_align(m);
        if idx == 3 {
            d = wrap(d, dir, CH_DISP_COUNT);
        } else {
            a = wrap(a, dir, CH_ALIGN_COUNT);
        }
        st.cfg.ch_display_mode = pack_ch_disp(d, a);
        st.marquee_px = 0;
    } else {
        let off = unsafe { *CFG_OFF.as_ptr().add(idx as usize) };
        let max = unsafe { *CFG_MAX.as_ptr().add(idx as usize) };
        let p = unsafe { (&mut st.cfg as *mut VfoCfg as *mut u8).add(off as usize) };
        unsafe { *p = wrap(*p, dir, max); }
        if idx == 1 {
            q(st, PAGE_FONTS, 0, 0);
        } else if idx == 10 {
            select_vfo_watch(api, st.active_slot, st.cfg.watch_mode);
        }
    }
    q(st, PAGE_STORAGE, CMD_STO_SAVE_CFG, 0);
}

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
            st.set_top = st.set_top.min(st.set_sel).max(st.set_sel.saturating_sub(3));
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
        q(st, PAGE_OPS, CMD_OPS_SYNC_SB, 0);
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
            st.set_sel = if st.op_arg == 1 { 1 } else { 0 };
            st.set_top = 0;
            st.menu_editing = 0;
            api.set_status_title(b"VFO Setup");
        }
        _ => {}
    }
    1
}

krx_entry!(entry);
