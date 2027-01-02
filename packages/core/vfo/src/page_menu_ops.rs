//! P1 v2 Block 10 (`PAGE_MENU_OPS`): Morphing Side/Full Menu Input with Settings-Style Outline
//! Edit Mode, Standardized `NAV_LAYOUT` + Fast Key-Hold Repeat, Fast Zone Toggling & Safe `EXIT`.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KrxApiTable, VFO_MENU_OP_ADJUST, VFO_MENU_OP_COUNT, VFO_MENU_OP_OPEN, key, krx_entry,
    nav::nav_dir, prop,
};
use shared::*;

const BASE_ITEMS: u8 = 15;
// Bitmask of inline-editable items in BASE_ITEMS: 1=Power, 2=Mode, 3=Step, 4=BW, 7=Watch
// (0=Squelch, 6=Zone, 8=Tone/DCS, 9=TX Shift, 11=Save Ch, 12=Contacts morph to inverted-tab sheets!)
const EDITABLE_MASK: u16 = 0b0000_0000_1001_1110;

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
fn q(st: &mut VfoState, p: u8, c: u8, a: u8) {
    queue_blk(st, p, c, a);
}

#[inline(never)]
fn adjust_base(api: &KrxApiTable, st: &mut VfoState, idx: u8, dir: i8) {
    let s = (st.active_slot & 3).min(2) as usize;
    match idx {
        1 => {
            let cur = if st.channels[s].power_mw >= 4000 { 2 } else if st.channels[s].power_mw >= 1500 { 1 } else { 0 };
            let next = wrap(cur, dir, 3);
            const MW: [u16; 3] = [500, 2000, 5000];
            st.channels[s].power_mw = MW[next as usize];
            let _ = api.prop_set(prop::RF_TX_POWER, next);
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
        4 => {
            let next = wrap(ch_bw_idx(&st.channels[s]), dir, BW_COUNT);
            set_ch_bw(&mut st.channels[s], next);
            push_channel_to_radio(api, st, st.active_slot);
        }
        5 => q(st, PAGE_MEMORY, CMD_STO_TOGGLE_VM, 0),
        7 => {
            st.cfg.watch_mode = wrap(st.cfg.watch_mode, dir, 5);
            select_vfo_watch(api, st.active_slot, st.cfg.watch_mode);
            q(st, PAGE_STORAGE, CMD_STO_SAVE_CFG, 0);
        }
        10 => st.scanning ^= 1,
        _ => {}
    }
    st.dirty_vfo_ticks = 60;
}

#[inline(never)]
fn open_pop(st: &mut VfoState, kind: u8, val: i32) {
    st.menu_editing = 0;
    st.ui_mode = UI_POPOVER;
    st.pop_kind = kind;
    st.pop_val = val;
    st.sel_y_q4 = 0;
    st.menu_x_q4 = if st.anim_speed == 0 { 0 } else { 30 << 4 };
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    if cmd as u8 == CMD_MENU_OPEN {
        st.menu_editing = 0;
        st.plugin_menu_count =
            SVC_MENU.call(api, VFO_MENU_OP_COUNT, core::ptr::null()).unwrap_or(0).min(6) as u8;
        let tx = if st.menu_expanded != 0 { 0 } else { 46 << 4 };
        st.menu_target_x_q4 = tx;
        st.menu_x_q4 = if st.anim_speed == 0 { tx } else { 96 << 4 };
        return 1;
    }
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
    if state == key::STATE_RELEASED {
        return 1;
    }
    if state == key::STATE_HELD {
        return u32::from(k != key::EXIT);
    }
    if state != key::STATE_PRESSED {
        return 1;
    }
    let total = BASE_ITEMS + st.plugin_menu_count.min(6) + st.hook_count.min(3);
    let d = nav_dir(k, st.nav_layout, st.menu_editing != 0);
    if d != 0 {
        if st.menu_editing != 0 || k == key::KEY4 || k == key::KEY6 {
            if st.menu_sel < BASE_ITEMS {
                adjust_base(api, st, st.menu_sel, d);
            } else if st.menu_sel < BASE_ITEMS + st.plugin_menu_count {
                let a = ((st.menu_sel - BASE_ITEMS) as usize) | ((u8::from(d > 0) as usize) << 16);
                let _ = SVC_MENU.call(api, VFO_MENU_OP_ADJUST, a as *const ());
            }
        } else if st.rep.steps == 0 {
            st.menu_sel = wrap(st.menu_sel, d, total);
        } else if d < 0 {
            st.menu_sel = st.menu_sel.saturating_sub(1);
        } else if st.menu_sel + 1 < total {
            st.menu_sel += 1;
        }
    } else {
        match k {
            key::HASH | key::F | key::KEY0 => {
                st.menu_editing = 0;
                st.menu_expanded ^= 1;
                let tx = if st.menu_expanded != 0 { 0 } else { 46 << 4 };
                st.menu_target_x_q4 = tx;
                if st.anim_speed == 0 {
                    st.menu_x_q4 = tx;
                }
            }
            key::STAR => {
                if st.menu_sel < BASE_ITEMS {
                    adjust_base(api, st, st.menu_sel, -1);
                }
            }
            key::MENU | key::KEY5 => {
                if st.menu_editing != 0 {
                    st.menu_editing = 0;
                    let s = (st.active_slot & 3).min(2) as usize;
                    if st.menu_sel == 2 && st.channels[s].modulation == 5 {
                        st.ui_mode = UI_VFO;
                        q(st, PAGE_BOOT, 3, 0);
                    }
                } else if st.menu_sel < BASE_ITEMS && ((EDITABLE_MASK >> st.menu_sel) & 1) != 0 {
                    st.menu_editing = 1;
                } else {
                    st.nav_prev = UI_FLOAT_MENU;
                    let s = (st.active_slot & 3).min(2) as usize;
                    match st.menu_sel {
                        0 => open_pop(st, POP_SLIDER, active_ch(st).squelch_level as i32),
                        5 => {
                            q(st, PAGE_MEMORY, CMD_STO_TOGGLE_VM, 0);
                            st.ui_mode = UI_VFO;
                        }
                        6 => open_pop(st, POP_ZONE, st.active_zone[s] as i32),
                        8 => {
                            st.ui_mode = UI_TONE_DCS;
                            st.menu_x_q4 = if st.anim_speed == 0 { 0 } else { 30 << 4 };
                            q(st, PAGE_TONE_DCS, CMD_MENU_OPEN, 0);
                        }
                        9 => open_pop(st, POP_OFFSET, 0),
                        10 => st.scanning ^= 1,
                        11 => {
                            st.save_slot = st.ch_total.min(254);
                            open_pop(st, POP_SAVE_CH, 0);
                        }
                        12 => open_pop(st, POP_CONTACT, 0),
                        13 => {
                            st.ui_mode = UI_DSP;
                            q(st, PAGE_DSP, CMD_SET_OPEN, 0);
                        }
                        14 => {
                            st.ui_mode = UI_SETTINGS;
                            q(st, PAGE_SETTINGS, CMD_SET_OPEN, 0);
                        }
                        m if m < BASE_ITEMS + st.plugin_menu_count => {
                            let _ = SVC_MENU.call(
                                api,
                                VFO_MENU_OP_OPEN,
                                (m - BASE_ITEMS) as usize as *const (),
                            );
                        }
                        m => {
                            let hi = (m - BASE_ITEMS - st.plugin_menu_count) as usize;
                            if hi < st.hook_count as usize {
                                let _ = st.hooks[hi].invoke(api);
                            }
                        }
                    }
                }
            }
            key::EXIT => {
                if st.menu_editing != 0 {
                    st.menu_editing = 0;
                } else if st.menu_expanded != 0 {
                    st.menu_expanded = 0;
                    st.menu_target_x_q4 = 46 << 4;
                    if st.anim_speed == 0 {
                        st.menu_x_q4 = 46 << 4;
                    }
                } else {
                    st.ui_mode = UI_VFO;
                    st.exit_swallow = 1;
                }
            }
            _ => {}
        }
    }
    let vis = if st.menu_expanded != 0 { 4u8 } else { 5u8 };
    if st.menu_sel < st.menu_top {
        st.menu_top = st.menu_sel;
    } else if st.menu_sel >= st.menu_top + vis {
        st.menu_top = st.menu_sel - (vis - 1);
    }
    1
}

krx_entry!(entry);
