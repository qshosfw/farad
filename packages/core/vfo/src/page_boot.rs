//! P1 v2 Block 18 (`PAGE_BOOT`): Cold-Start Dispatcher (`cmd=0`), `F + Key` Chords (`cmd=1`),
//! and TX-Gate / Multi-PTT / Toggle-PTT Handler (`cmd=2`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{HANDOFF_VFO, KrxApiTable, key, krx_entry, nth_packed_slice, prop};
use shared::*;

const TX_ERRS: &[u8] = b"TX Locked\0UpConv RX Only\0RX Only Mode\0Channel Busy\0";

#[inline(always)]
fn inc_wrap(v: u8, lim: u8) -> u8 {
    let n = v + 1;
    if n >= lim { 0 } else { n }
}

#[inline(never)]
fn handle_f_chord(api: &KrxApiTable, st: &mut VfoState, k: u8) -> u32 {
    st.f_mod = 0;
    st.dirty_mask = DIRTY_ALL;
    queue_blk(st, PAGE_OPS, CMD_OPS_SYNC_SB, 0);
    match k {
        key::KEY1 => queue_blk(st, PAGE_TUNING, CMD_TUN_BAND, 0),
        key::KEY2 => {
            st.entry_len = 0;
            let lim = if st.cfg.watch_mode == 4 || st.cfg.layout_id == LAYOUT_TRIPLE { 3 } else { 2 };
            st.active_slot = inc_wrap(st.active_slot, lim);
            if st.anim_speed != 0 && st.cfg.anim_style != ANIM_NONE { st.vfo_slide_q4 = 3 << 4; }
            select_vfo_watch(api, st.active_slot, st.cfg.watch_mode);
            queue_blk(st, PAGE_OPS, CMD_OPS_SYNC_SB, 0);
        }
        key::KEY3 => queue_blk(st, PAGE_MEMORY, CMD_STO_TOGGLE_VM, 0),
        key::KEY4 => { st.sniffing_tone ^= 1; st.sniffed_ctcss = 0; }
        key::KEY5 => {
            let ch = active_ch_mut(st);
            ch.rx_frequency_hz = 162_400_000;
            ch.tx_frequency_hz = 162_400_000;
            push_channel_to_radio(api, st, st.active_slot);
            st.dirty_vfo_ticks = 60;
        }
        key::KEY6 => {
            let ch = active_ch_mut(st);
            let next = if ch.power_mw >= 4000 { 0 } else if ch.power_mw >= 1500 { 2 } else { 1 };
            ch.power_mw = [500, 2000, 5000][next as usize];
            let _ = api.prop_set(prop::RF_TX_POWER, next);
            st.dirty_vfo_ticks = 60;
        }
        key::KEY7 => { st.nav_prev = UI_VFO; st.ui_mode = UI_DSP; queue_blk(st, PAGE_DSP, CMD_SET_OPEN, 0); }
        key::KEY8 => {
            active_ch_mut(st).flags ^= CH_FLAG_REVERSE;
            push_channel_to_radio(api, st, st.active_slot);
            st.dirty_vfo_ticks = 60;
        }
        key::KEY9 => {
            st.nav_prev = UI_VFO;
            st.ui_mode = UI_POPOVER;
            st.pop_kind = POP_SLIDER;
            st.pop_val = active_ch(st).squelch_level as i32;
            st.sel_y_q4 = 0;
            st.menu_x_q4 = if st.anim_speed == 0 { 0 } else { 30 << 4 };
        }
        key::KEY0 => {
            st.cfg.layout_id = inc_wrap(st.cfg.layout_id, LAYOUT_COUNT);
            queue_blk(st, PAGE_STORAGE, CMD_STO_SAVE_CFG, 0);
        }
        key::STAR => st.scanning ^= 1,
        key::HASH => {
            st.nav_prev = UI_VFO;
            st.ui_mode = UI_TONE_DCS;
            st.menu_x_q4 = if st.anim_speed == 0 { 0 } else { 30 << 4 };
            queue_blk(st, PAGE_TONE_DCS, CMD_MENU_OPEN, 0);
        }
        key::PTT | key::SIDE1 => {
            let next = inc_wrap(api.prop_get(prop::PTT_MODE), 5);
            st.cfg.ptt_mode = next;
            let _ = api.prop_set(prop::PTT_MODE, next);
            st.ptt_latched = 0;
            queue_blk(st, PAGE_OPS, CMD_OPS_SYNC_SB, 0);
        }
        key::SIDE2 => {
            st.cfg.lo_offset_khz = match st.cfg.lo_offset_khz {
                0 => 50_000,
                50_000 => 125_000,
                _ => 0,
            };
            queue_blk(st, PAGE_STORAGE, CMD_STO_SAVE_CFG, 0);
        }
        key::SIDE3 => {
            let d = inc_wrap(ch_disp(st.cfg.ch_display_mode), CH_DISP_COUNT);
            st.cfg.ch_display_mode = pack_ch_disp(d, ch_align(st.cfg.ch_display_mode));
            st.marquee_px = 0;
            queue_blk(st, PAGE_STORAGE, CMD_STO_SAVE_CFG, 0);
        }
        key::MENU => {
            st.nav_prev = UI_VFO;
            st.ui_mode = UI_POPOVER;
            st.pop_kind = POP_CONTACT;
            st.pop_val = 0;
            st.menu_x_q4 = if st.anim_speed == 0 { 0 } else { 30 << 4 };
        }
        key::EXIT => { st.exit_swallow = 1; queue_blk(st, PAGE_TUNING, CMD_TUN_COMMIT_DIG, 1); }
        _ => {}
    }
    1
}

#[inline(never)]
fn handle_ptt(api: &KrxApiTable, st: &mut VfoState) -> u32 {
    let ch = active_ch(st);
    let err: u8 = if api.prop_get(prop::TX_LOCK) != 0 || (ch.flags & CH_FLAG_TX_INHIBIT) != 0 {
        0
    } else if st.cfg.lo_offset_khz != 0 {
        1
    } else if ((1u16 << ch.modulation.min(15)) & 0x0440) != 0 {
        2
    } else if (ch.flags & CH_FLAG_BCLO) != 0 && st.radio.squelch_open != 0 {
        3
    } else {
        4
    };
    if err < 4 {
        api.show_toast(nth_packed_slice(TX_ERRS, err), 800);
        return 1;
    }
    if ch.modulation == 5 && api.launch_pkg(b"/apps/cw_suite.mod") {
        return 1;
    }
    0
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    if cmd == 1 { return handle_f_chord(api, st, st.op_arg); }
    if cmd == 2 { return handle_ptt(api, st); }
    if cmd == 3 {
        let _ = api.launch_pkg(b"/apps/cw_suite.mod");
        return 1;
    }
    let sa = st.start_arg;
    let hflag = (sa >> 16) as u8;
    let hval = (sa & 0xFFFF) as u16;
    st.anim_speed = api.prop_get(prop::UI_ANIMATIONS).min(3);
    st.nav_layout = api.prop_get(prop::NAV_LAYOUT);
    queue_blk(st, PAGE_STORAGE, CMD_STO_BOOT, 0);
    let mut zb = [0u8; 4];
    if api.ipc_handoff_take(HANDOFF_VFO, &mut zb) >= 2 && zb[0] == 0x5A {
        queue_blk(st, PAGE_MEMORY, CMD_STO_STEP_CH, 0x80 | (zb[1] & 0x1F));
    }
    if hval == settings_radio_hook() || hval == settings_display_hook() || hflag == 1 || hflag == 2 {
        st.return_to_settings = 1;
        st.ui_mode = UI_SETTINGS;
        let sub_cat = u8::from(hflag == 2 || hval == settings_display_hook());
        queue_blk(st, PAGE_SETTINGS, CMD_SET_OPEN, sub_cat);
    } else {
        st.return_to_settings = 0;
        st.ui_mode = UI_VFO;
        st.center_wipe = 255;
        st.half_wipe = 255;
        st.f_mod = 0;
        match sa {
            1 => st.sniffing_tone = 1,
            2 => st.cfg.layout_id = LAYOUT_SPLIT_SCOPE,
            3 => { let _ = handle_f_chord(api, st, key::KEY2); }
            4 => { let _ = handle_f_chord(api, st, key::KEY3); }
            5 => { let _ = handle_f_chord(api, st, key::KEY1); }
            6 => { let _ = handle_f_chord(api, st, key::KEY6); }
            7 => { let _ = handle_f_chord(api, st, key::KEY8); }
            8 => st.scanning = 1,
            9 => { let _ = handle_f_chord(api, st, key::KEY5); }
            10 => { let _ = handle_f_chord(api, st, key::KEY7); }
            _ => {}
        }
        queue_blk(st, PAGE_OPS, CMD_OPS_SYNC_SB, 0);
    }
    1
}

krx_entry!(entry);
