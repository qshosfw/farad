//! P1 v2 Block 19 (`PAGE_BOOT`): Cold-Start Hook/Shortcut Dispatcher (`KRX_OP_START`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry, prop};
use shared::*;

fn entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    let sa = st.start_arg;
    let hflag = (sa >> 16) as u8;
    let hval = (sa & 0xFFFF) as u16;
    st.anim_speed = api.prop_get(prop::UI_ANIMATIONS).min(3);
    queue_blk(st, PAGE_STORAGE, CMD_STO_BOOT, 0);
    queue_blk(st, PAGE_OPS, CMD_OPS_DISCOVER, 0);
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
        let mut push = false;
        match sa {
            1 => st.sniffing_tone = 1,
            2 => st.cfg.layout_id = LAYOUT_SPLIT_SCOPE,
            3 => {
                let lim = if st.cfg.watch_mode == 4 { 3 } else { 2 };
                st.active_slot = if st.active_slot + 1 >= lim { 0 } else { st.active_slot + 1 };
                select_vfo_watch(api, st.active_slot, st.cfg.watch_mode);
            }
            4 => queue_blk(st, PAGE_MEMORY, CMD_STO_TOGGLE_VM, 0),
            5 => queue_blk(st, PAGE_TUNING, CMD_TUN_BAND, 0),
            6 => {
                let ch = active_ch_mut(st);
                let next = if ch.power_mw >= 4000 { 0 } else if ch.power_mw >= 1500 { 2 } else { 1 };
                ch.power_mw = [500, 2000, 5000][next as usize];
                let _ = api.prop_set(prop::RF_TX_POWER, next);
            }
            7 => { active_ch_mut(st).flags ^= CH_FLAG_REVERSE; push = true; }
            8 => st.scanning = 1,
            9 => { active_ch_mut(st).rx_frequency_hz = 162_400_000; push = true; }
            10 => { st.ui_mode = UI_DSP; queue_blk(st, PAGE_DSP, CMD_SET_OPEN, 0); }
            _ => {}
        }
        if push { push_channel_to_radio(api, st, st.active_slot); }
        queue_blk(st, PAGE_OPS, CMD_OPS_SYNC_SB, 0);
    }
    1
}

krx_entry!(entry);
