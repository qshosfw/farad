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
            let next = wrap(st.channels[s].squelch_level.min(9), dir, 10);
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
            q(st, PAGE_STORAGE, CMD_STO_SAVE_CFG);
        }
        12 => {
            st.cfg.layout_id = wrap(st.cfg.layout_id, dir, LAYOUT_COUNT);
            q(st, PAGE_STORAGE, CMD_STO_SAVE_CFG);
        }
        13 => {
            st.cfg.digit_font_id = wrap(st.cfg.digit_font_id, dir, FONT_COUNT);
            q(st, PAGE_FONTS, 0);
            q(st, PAGE_STORAGE, CMD_STO_SAVE_CFG);
        }
        14 => {
            st.cfg.meter_style = wrap(st.cfg.meter_style, dir, METER_COUNT);
            q(st, PAGE_STORAGE, CMD_STO_SAVE_CFG);
        }
        15 => st.scanning ^= 1,
        _ => {}
    }
    st.dirty_vfo_ticks = 60;
}

#[inline(never)]
fn q(st: &mut VfoState, p: u8, c: u8) {
    queue_blk(st, p, c, 0);
}

#[inline(never)]
fn open_pop(st: &mut VfoState, kind: u8, val: i32) {
    st.ui_mode = UI_POPOVER;
    st.pop_kind = kind;
    st.pop_val = val;
    st.sel_y_q4 = 0;
    st.menu_x_q4 = if st.anim_speed == 0 { 0 } else { 30 << 4 };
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
            let dir: i8 = if k == key::KEY4 || k == key::STAR { -1 } else { 1 };
            if st.menu_sel < BASE_ITEMS { adjust_base(api, st, st.menu_sel, dir); }
            else if st.menu_sel < BASE_ITEMS + st.plugin_menu_count {
                let a = ((st.menu_sel - BASE_ITEMS) as usize) | ((u8::from(dir > 0) as usize) << 16);
                let _ = SVC_MENU.call(api, VFO_MENU_OP_ADJUST, a as *const ());
            }
        }
        key::MENU => {
            st.nav_prev = UI_FLOAT_MENU;
            match st.menu_sel {
                1 => open_pop(st, POP_SLIDER, active_ch(st).squelch_level as i32),
                6 => {
                    st.ui_mode = UI_TONE_DCS;
                    st.menu_x_q4 = if st.anim_speed == 0 { 0 } else { 30 << 4 };
                    q(st, PAGE_TONE_DCS, CMD_MENU_OPEN);
                }
                7 => open_pop(st, POP_OFFSET, 0),
                8 => { st.ui_mode = UI_DSP; q(st, PAGE_DSP, CMD_SET_OPEN); }
                9 => { st.save_slot = st.ch_total.min(254); open_pop(st, POP_SAVE_CH, 0); }
                10 => open_pop(st, POP_ZONE, st.active_zone as i32),
                11 => open_pop(st, POP_CONTACT, 0),
                13 => open_pop(st, POP_FONT, st.cfg.digit_font_id as i32),
                16 => { st.ui_mode = UI_SETTINGS; q(st, PAGE_SETTINGS, CMD_SET_OPEN); }
                m if m < BASE_ITEMS => adjust_base(api, st, m, 1),
                m if m < BASE_ITEMS + st.plugin_menu_count => {
                    let _ = SVC_MENU.call(api, VFO_MENU_OP_OPEN, (m - BASE_ITEMS) as usize as *const ());
                }
                m => {
                    let hi = (m - BASE_ITEMS - st.plugin_menu_count) as usize;
                    if hi < st.hook_count as usize { let _ = st.hooks[hi].invoke(api); }
                }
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
