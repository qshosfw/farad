//! P1 v2 Block 10 (`PAGE_MENU_OPS`): Morphing Side/Full Menu Input with Full Key Repeat,
//! `#` Expand/Collapse Toggle, `nav_prev` Stack Preservation & Safe `EXIT`.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, VFO_MENU_OP_ADJUST, VFO_MENU_OP_OPEN, key, krx_entry, prop};
use shared::*;

const BASE_ITEMS: u8 = 17;

#[inline(always)]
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
fn adjust_base(api: &KrxApiTable, st: &mut VfoState, idx: u8, dir: i8) {
    let s = (st.active_slot & 3).min(2) as usize;
    match idx {
        0 => {
            let cur = if st.channels[s].power_mw >= 4000 { 2 } else if st.channels[s].power_mw >= 1500 { 1 } else { 0 };
            let next = wrap(cur, dir, 3);
            const MW: [u16; 3] = [500, 2000, 5000];
            st.channels[s].power_mw = MW[next as usize];
            let _ = api.prop_set(prop::RF_TX_POWER, next);
        }
        1 => {
            let next = (st.channels[s].squelch_level as i8 + dir).clamp(0, 9) as u8;
            st.channels[s].squelch_level = next;
            let _ = api.prop_set(prop::RF_SQUELCH, next);
        }
        2 => {
            let next = wrap(st.channels[s].modulation, dir, 11);
            st.channels[s].modulation = next;
            let _ = api.prop_set(prop::RF_MODULATION, next);
        }
        3 => {
            st.step_idx[s] = wrap(st.step_idx[s], dir, 16);
            st.channels[s].step_hz_x10 = STEPS_10HZ[st.step_idx[s] as usize];
        }
        4 => { st.channels[s].flags ^= CH_FLAG_WIDE; push_channel_to_radio(api, st, st.active_slot); }
        5 => {
            st.cfg.watch_mode = wrap(st.cfg.watch_mode, dir, 5);
            select_vfo_watch(api, st.active_slot, st.cfg.watch_mode);
            queue_blk(st, PAGE_STORAGE, CMD_STO_SAVE_CFG, 0);
        }
        12 => {
            st.cfg.layout_id = wrap(st.cfg.layout_id, dir, LAYOUT_COUNT);
            queue_blk(st, PAGE_STORAGE, CMD_STO_SAVE_CFG, 0);
        }
        13 => {
            st.cfg.digit_font_id = wrap(st.cfg.digit_font_id, dir, FONT_COUNT);
            queue_blk(st, PAGE_FONTS, 0, 0);
            queue_blk(st, PAGE_STORAGE, CMD_STO_SAVE_CFG, 0);
        }
        14 => {
            st.cfg.meter_style = wrap(st.cfg.meter_style, dir, METER_COUNT);
            queue_blk(st, PAGE_STORAGE, CMD_STO_SAVE_CFG, 0);
        }
        15 => st.scanning ^= 1,
        _ => {}
    }
    st.dirty_vfo_ticks = 60;
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    if cmd as u8 == CMD_MENU_APPLY_SHIFT {
        let s = (st.active_slot & 3).min(2) as usize;
        let ch = &mut st.channels[s];
        let f = ch.rx_frequency_hz;
        ch.flags &= !(CH_FLAG_REVERSE | CH_FLAG_TALKAROUND);
        const OFF_KHZ: [i16; 7] = [0, -600, 600, -5000, 5000, -7600, 7600];
        let pv = st.pop_val.clamp(0, 8) as usize;
        ch.tx_frequency_hz = if pv < 7 {
            f.saturating_add_signed(OFF_KHZ[pv] as i32 * 1000)
        } else if pv == 7 {
            ch.flags |= CH_FLAG_REVERSE;
            ch.tx_frequency_hz
        } else {
            ch.flags |= CH_FLAG_TALKAROUND;
            f
        };
        push_channel_to_radio(api, st, st.active_slot);
        return 1;
    }
    let packed = st.op_arg;
    let k = packed & 0x3F;
    let state = (packed >> 6) as u32;
    if state == key::STATE_RELEASED { return 1; }
    if state == key::STATE_HELD {
        if k == key::EXIT { return 0; }
        if k == key::UP || k == key::DOWN || k == key::KEY4 || k == key::KEY6 {
            st.hold_dir = if k == key::UP || k == key::KEY6 { 1 } else { -1 };
            st.hold_key = k;
        }
        return 1;
    }
    if state != key::STATE_PRESSED { return 1; }
    let total = BASE_ITEMS + st.plugin_menu_count.min(6) + st.hook_count.min(3);
    match k {
        key::UP | key::KEY2 => st.menu_sel = wrap(st.menu_sel, -1, total),
        key::DOWN | key::KEY8 => st.menu_sel = wrap(st.menu_sel, 1, total),
        key::HASH | key::F | key::KEY0 => {
            st.menu_expanded ^= 1;
            let tx = if st.menu_expanded != 0 { 0 } else { 46 << 4 };
            st.menu_target_x_q4 = tx;
            if st.anim_speed == 0 { st.menu_x_q4 = tx; }
        }
        key::KEY4 | key::KEY6 | key::STAR => {
            let dir: i8 = if k == key::KEY4 { -1 } else { 1 };
            if st.menu_sel < BASE_ITEMS { adjust_base(api, st, st.menu_sel, dir); }
            else if st.menu_sel < BASE_ITEMS + st.plugin_menu_count {
                let a = ((st.menu_sel - BASE_ITEMS) as usize) | ((u8::from(dir > 0) as usize) << 16);
                let _ = SVC_MENU.call(api, VFO_MENU_OP_ADJUST, a as *const ());
            }
        }
        key::MENU => {
            st.nav_prev = UI_FLOAT_MENU;
            let slide = if st.anim_speed == 0 { 0 } else { 30 << 4 };
            if st.menu_sel == 6 {
                st.ui_mode = UI_TONE_DCS;
                st.menu_x_q4 = slide;
                queue_blk(st, PAGE_TONE_DCS, CMD_MENU_OPEN, 0);
            } else if st.menu_sel == 7 {
                st.ui_mode = UI_POPOVER; st.pop_kind = POP_OFFSET; st.pop_val = 0; st.menu_x_q4 = slide;
            } else if st.menu_sel == 8 {
                st.ui_mode = UI_DSP;
                queue_blk(st, PAGE_DSP, CMD_SET_OPEN, 0);
            } else if st.menu_sel == 9 {
                st.ui_mode = UI_POPOVER; st.pop_kind = POP_SAVE_CH; st.menu_x_q4 = slide;
                st.save_slot = st.ch_total.min(254);
            } else if st.menu_sel == 10 {
                st.ui_mode = UI_POPOVER; st.pop_kind = POP_ZONE; st.menu_x_q4 = slide;
                st.pop_val = st.active_zone as i32;
            } else if st.menu_sel == 11 {
                st.ui_mode = UI_POPOVER; st.pop_kind = POP_CONTACT; st.menu_x_q4 = slide;
                st.pop_val = 0;
            } else if st.menu_sel == 13 {
                st.ui_mode = UI_POPOVER; st.pop_kind = POP_FONT; st.menu_x_q4 = slide;
                st.pop_val = st.cfg.digit_font_id as i32;
            } else if st.menu_sel == 16 {
                st.ui_mode = UI_SETTINGS;
                queue_blk(st, PAGE_SETTINGS, CMD_SET_OPEN, 0);
            } else if st.menu_sel < BASE_ITEMS {
                adjust_base(api, st, st.menu_sel, 1);
            } else if st.menu_sel < BASE_ITEMS + st.plugin_menu_count {
                let _ = SVC_MENU.call(api, VFO_MENU_OP_OPEN, (st.menu_sel - BASE_ITEMS) as usize as *const ());
            } else {
                let hi = (st.menu_sel - BASE_ITEMS - st.plugin_menu_count) as usize;
                if hi < st.hook_count as usize { let _ = st.hooks[hi].invoke(api); }
            }
        }
        key::EXIT => {
            if st.menu_expanded != 0 {
                st.menu_expanded = 0;
                st.menu_target_x_q4 = 46 << 4;
                if st.anim_speed == 0 { st.menu_x_q4 = 46 << 4; }
            } else {
                st.ui_mode = UI_VFO;
                st.exit_swallow = 1;
            }
        }
        _ if k >= key::KEY1 && k <= key::KEY9 => {
            st.menu_sel = (k - key::KEY1).min(total.saturating_sub(1));
        }
        _ => {}
    }
    let vis = if st.menu_expanded != 0 { 4u8 } else { 5u8 };
    if st.menu_sel < st.menu_top { st.menu_top = st.menu_sel; }
    else if st.menu_sel >= st.menu_top + vis { st.menu_top = st.menu_sel - (vis - 1); }
    1
}

krx_entry!(entry);
