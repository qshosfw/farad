//! P1 v2 Block 7 (`PAGE_CTRL`): Key Event Router — Full Quansheng `F + Key` Printed Silkscreen
//! Chords (`1:Band 2:A/B 3:V/M 4:FC 5:WX 6:H/L 7:DSP 8:R 9:Call 0:Scope *:Scan`) + K10 Pro Buttons.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, Op, key, krx_entry, prop};
use shared::*;

#[inline(always)]
fn inc_wrap(v: u8, lim: u8) -> u8 {
    let n = v + 1;
    if n >= lim { 0 } else { n }
}

#[inline(never)]
fn q(st: &mut VfoState, p: u8, c: u8, a: u8) {
    queue_blk(st, p, c, a);
}

#[inline(always)]
fn push_ch(api: &KrxApiTable, st: &mut VfoState) {
    push_channel_to_radio(api, st, st.active_slot);
    st.dirty_vfo_ticks = 60;
}

#[inline(always)]
fn open_sq(st: &mut VfoState) {
    st.nav_prev = UI_VFO;
    st.ui_mode = UI_POPOVER;
    st.pop_kind = POP_SLIDER;
    let v = active_ch(st).squelch_level as i32;
    st.pop_val = v;
    st.sel_y_q4 = if st.anim_speed == 0 { ((v as i16) * 13 + ((v as i16) >> 3)) << 4 } else { 0 };
    st.menu_x_q4 = if st.anim_speed == 0 { 0 } else { 30 << 4 };
}

#[inline(always)]
fn cycle_layout(st: &mut VfoState) {
    st.cfg.layout_id = inc_wrap(st.cfg.layout_id, LAYOUT_COUNT);
    q(st, PAGE_STORAGE, CMD_STO_SAVE_CFG, 0);
}

#[inline(always)]
fn toggle_rev(api: &KrxApiTable, st: &mut VfoState) {
    active_ch_mut(st).flags ^= CH_FLAG_REVERSE;
    push_ch(api, st);
}

#[inline(never)]
fn cycle_power(api: &KrxApiTable, st: &mut VfoState) {
    let ch = active_ch_mut(st);
    let cur = if ch.power_mw >= 4000 { 2 } else if ch.power_mw >= 1500 { 1 } else { 0 };
    let next = inc_wrap(cur, 3);
    const MW: [u16; 3] = [500, 2000, 5000];
    ch.power_mw = MW[next as usize];
    let _ = api.prop_set(prop::RF_TX_POWER, next);
    st.dirty_vfo_ticks = 60;
}

#[inline(never)]
fn roll_digit(st: &mut VfoState, idx: usize) {
    if st.anim_speed != 0 && st.cfg.anim_style == ANIM_ROLL {
        st.digit_roll[idx] = 3;
        st.digit_roll_dir = 1;
    }
}

#[inline(always)]
fn swap_vfo(api: &KrxApiTable, st: &mut VfoState) {
    st.entry_len = 0;
    let lim = if st.cfg.watch_mode == 4 || st.cfg.layout_id == LAYOUT_TRIPLE { 3 } else { 2 };
    st.active_slot = inc_wrap(st.active_slot, lim);
    st.dirty_vfo_ticks = 60;
    if st.anim_speed != 0 && st.cfg.anim_style != ANIM_NONE { st.vfo_slide_q4 = 3 << 4; }
    st.dirty_mask = DIRTY_ALL;
    select_vfo_watch(api, st.active_slot, st.cfg.watch_mode);
    q(st, PAGE_OPS, CMD_OPS_SYNC_SB, 0);
}

#[inline(always)]
fn handle_f_chord(st: &mut VfoState, k: u8) -> u32 {
    st.f_mod = 0;
    chain_page(PAGE_BOOT, 1, k)
}

#[inline(never)]
fn on_key(api: &KrxApiTable, st: &mut VfoState, packed: u8) -> u32 {
    let k = packed & 0x3F;
    let state = (packed >> 6) as u32;
    if (k == key::SIDE1 || k == key::SIDE2) && (state == key::STATE_PRESSED || state == key::STATE_RELEASED) {
        let pm = api.prop_get(prop::PTT_MODE);
        if (k == key::SIDE1 && pm >= 3) || (k == key::SIDE2 && pm == 4) {
            return 0;
        }
    }
    if state == key::STATE_PRESSED {
        st.exit_swallow = 0;
    } else if k == key::EXIT && st.exit_swallow != 0 {
        if state == key::STATE_RELEASED { st.exit_swallow = 0; }
        return 1;
    }
    if state == key::STATE_RELEASED {
        st.rep.clear();
        if st.ui_mode == UI_VFO && st.pending_num != 0 {
            let d = st.pending_num - 1;
            st.pending_num = 0;
            roll_digit(st, 0);
            q(st, PAGE_TUNING, CMD_TUN_DIGIT, d);
            return 1;
        }
    }
    if state == key::STATE_PRESSED && !st.rep.is_active() {
        const REP_MASK: u32 = (1 << key::UP)
            | (1 << key::DOWN)
            | (1 << key::KEY2)
            | (1 << key::KEY4)
            | (1 << key::KEY6)
            | (1 << key::KEY8);
        if ((REP_MASK >> (k & 31)) & 1) != 0 {
            st.rep.held_key = k + 1;
            st.rep.steps = 0;
            st.rep.rem_ms = 0xFFFF;
        }
    }
    if st.ui_mode == UI_SETTINGS { return chain_page(PAGE_SETTINGS, CMD_SET_KEY, packed); }
    if st.ui_mode == UI_DSP { return chain_page(PAGE_DSP, CMD_SET_KEY, packed); }
    if st.ui_mode == UI_TONE_DCS { return chain_page(PAGE_TONE_DCS, CMD_MENU_KEY, packed); }
    if st.ui_mode == UI_POPOVER { return chain_page(PAGE_POP_KEY, CMD_MENU_KEY, packed); }
    if st.ui_mode == UI_FLOAT_MENU { return chain_page(PAGE_MENU_OPS, CMD_MENU_KEY, packed); }

    if st.radio.ptt_active != 0 && state == key::STATE_PRESSED {
        if k == key::SIDE1 { q(st, PAGE_OPS, CMD_OPS_BURST, 1); return 1; }
        if (k >= key::KEY0 && k <= key::KEY9) || k == key::STAR || k == key::HASH {
            q(st, PAGE_OPS, CMD_OPS_DTMF, k);
            return 1;
        }
    }
    if state == key::STATE_RELEASED { return 0; }
    if state == key::STATE_HELD {
        if k >= key::KEY0 && k <= key::KEY9 {
            st.pending_num = 0;
            return handle_f_chord(st, k);
        }
        match k {
            key::MENU => { st.nav_prev = UI_VFO; st.ui_mode = UI_SETTINGS; q(st, PAGE_SETTINGS, CMD_SET_OPEN, 0); }
            key::STAR => st.cursor_pos = if st.cursor_pos == 0 { 6 } else { 0 },
            key::HASH | key::AB => {
                st.cfg.watch_mode = inc_wrap(st.cfg.watch_mode, 5);
                select_vfo_watch(api, st.active_slot, st.cfg.watch_mode);
                q(st, PAGE_STORAGE, CMD_STO_SAVE_CFG, 0);
            }
            key::BAND => cycle_layout(st),
            key::VM => {
                st.nav_prev = UI_VFO;
                st.ui_mode = UI_POPOVER;
                st.pop_kind = POP_FONT;
                st.pop_val = st.cfg.digit_font_id as i32;
                st.menu_x_q4 = if st.anim_speed == 0 { 0 } else { 30 << 4 };
            }
            key::EXIT => {
                if st.entry_len > 0 {
                    st.entry_len = 0;
                    st.exit_swallow = 1;
                } else {
                    return 0;
                }
            }
            key::SIDE1 => { st.sniffing_tone ^= 1; st.sniffed_ctcss = 0; }
            key::SIDE2 => cycle_power(api, st),
            key::SIDE3 => st.scanning ^= 1,
            _ => return 0,
        }
        return 1;
    }
    if state != key::STATE_PRESSED { return 0; }
    if st.f_mod != 0 { return handle_f_chord(st, k); }
    if k == key::F {
        st.f_mod = 1;
        st.dirty_mask = DIRTY_ALL;
        q(st, PAGE_OPS, CMD_OPS_SYNC_SB, 0);
        return 1;
    }

    if st.cursor_pos > 0 && st.op_modes[st.active_slot as usize] == 0 {
        match k {
            key::KEY4 => { st.cursor_pos = st.cursor_pos.saturating_sub(1).max(1); return 1; }
            key::KEY6 => { st.cursor_pos = (st.cursor_pos + 1).min(10); return 1; }
            key::UP | key::DOWN => {
                q(st, PAGE_TUNING, CMD_TUN_VERNIER, u8::from((k == key::UP) ^ (st.nav_layout == 0)));
                return 1;
            }
            key::EXIT | key::MENU => {
                st.cursor_pos = 0;
                if k == key::EXIT { st.exit_swallow = 1; }
                return 1;
            }
            _ => {}
        }
    }
    if k >= key::KEY0 && k <= key::KEY9 {
        let d = k - key::KEY0;
        if st.entry_len > 0 {
            let idx = (st.entry_len as usize).min(5);
            roll_digit(st, idx);
            q(st, PAGE_TUNING, CMD_TUN_DIGIT, d);
        } else {
            // Defer first digit until short-release so long-press runs shortcut without changing freq!
            st.pending_num = d + 1;
        }
        return 1;
    }
    match k {
        key::UP | key::DOWN => {
            let up = u8::from((k == key::UP) ^ (st.nav_layout == 0));
            if st.op_modes[st.active_slot as usize] != 0 {
                q(st, PAGE_MEMORY, CMD_STO_STEP_CH, up);
            } else {
                q(st, PAGE_TUNING, CMD_TUN_STEP, up);
            }
        }
        key::MENU => {
            if st.entry_len > 0 {
                q(st, PAGE_TUNING, CMD_TUN_COMMIT_DIG, 0);
            } else if (st.sniffing_tone & 1) != 0 && st.sniffed_ctcss > 0 {
                let t = st.sniffed_ctcss;
                let ch = active_ch_mut(st);
                ch.rx_subaudible = t;
                ch.tx_subaudible = t;
                st.sniffing_tone &= !1;
                push_ch(api, st);
                api.show_toast(b"Tone Applied", 1000);
            } else {
                st.ui_mode = UI_FLOAT_MENU;
                q(st, PAGE_MENU_OPS, CMD_MENU_OPEN, 0);
            }
        }
        key::HASH | key::AB => swap_vfo(api, st),
        key::VM => q(st, PAGE_MEMORY, CMD_STO_TOGGLE_VM, 0),
        key::STAR => {
            if st.entry_len > 0 && st.entry_len < 3 {
                q(st, PAGE_TUNING, CMD_TUN_DIGIT, 10);
            } else {
                let s = st.active_slot as usize;
                st.step_idx[s] = (st.step_idx[s] + 1) & 15;
                let hz = step_hz_for(st.step_idx[s]);
                let f = active_ch(st).rx_frequency_hz;
                let _ = api.call_op(Op::RfTune, f as usize, 0, hz as usize);
                st.dirty_vfo_ticks = 60;
            }
        }
        key::BAND => q(st, PAGE_TUNING, CMD_TUN_BAND, 0),
        key::SIDE1 => {
            let _ = api.prop_set32(prop::RF_MONITOR, 2);
            st.dirty_mask = DIRTY_ALL;
            q(st, PAGE_OPS, CMD_OPS_SYNC_SB, 0);
        }
        key::PTT => return chain_page(PAGE_BOOT, 2, 0),
        key::SIDE2 => open_sq(st),
        key::SIDE3 => toggle_rev(api, st),
        key::EXIT => {
            if st.entry_len > 0 { st.entry_len -= 1; st.exit_swallow = 1; }
            else if st.scanning != 0 || st.sniffing_tone != 0 {
                st.scanning = 0; st.sniffing_tone = 0; st.exit_swallow = 1;
            }
            else { return 0; }
        }
        _ => return 0,
    }
    1
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() || cmd as u8 != CMD_CTRL_KEY { return 0; }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    on_key(api, st, st.op_arg)
}

krx_entry!(entry);
