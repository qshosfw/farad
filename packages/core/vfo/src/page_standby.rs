//! P1 v2 Block 14 (`PAGE_STANDBY`): Zone A `SLOT_OPPOSITE_HALF` Plugin Compositor
//! + Watch-Aware Whole-Half TX Inversion & RX Border/Dither/Invert Post-Processor.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    COLOR_FILL, KrxApiTable, VFO_SLOT_ATTR_LINE, VFO_SLOT_OP_QUERY, VFO_SLOT_OP_RENDER,
    VFO_SLOT_OPPOSITE_HALF, VfoSlotCtx, krx_entry, prop,
};
use shared::*;

#[inline(never)]
fn apply_half_fx(api: &KrxApiTable, st: &VfoState, top: bool) {
    let fx: u8 = if st.radio.ptt_active != 0 {
        if st.cfg.tx_style == TX_STYLE_INVERT { 2 }
        else if st.cfg.tx_style == TX_STYLE_BORDER { 1 }
        else { 0 }
    } else if st.radio.squelch_open != 0 {
        match st.cfg.rx_style {
            RX_STYLE_BORDER => 1,
            RX_STYLE_INVERT => 2,
            RX_STYLE_DITHER => 3,
            _ => 0,
        }
    } else {
        0
    };
    if fx == 0 { return; }
    let y0 = if top { 8i16 } else { 40i16 };
    if fx == 2 {
        let fb = api.framebuffer_ptr();
        if fb.is_null() { return; }
        let (mut i, end) = if top { (128usize, 512usize) } else { (640usize, 1024usize) };
        while i < end {
            unsafe { *fb.add(i) ^= 0xFF; }
            i += 1;
        }
        api.clear_corners(0, y0, 128, 24);
    } else if fx == 1 {
        api.draw_rect(0, y0, 128, 24, COLOR_FILL);
        api.clear_corners(0, y0, 128, 24);
    } else {
        let ph = ((st.tick_div >> 2) & 1) as i16;
        api.draw_dotted_h(1 + ph, 126, y0, 2, COLOR_FILL);
        api.draw_dotted_h(2 - ph, 126, y0 + 23, 2, COLOR_FILL);
        api.fill_rect(0, y0 + 1, 1, 22, COLOR_FILL);
        api.fill_rect(127, y0 + 1, 1, 22, COLOR_FILL);
    }
}

#[inline(never)]
fn on_start(api: &KrxApiTable, st: &mut VfoState) {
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
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    if cmd as u8 == CMD_STO_START {
        on_start(api, unsafe { &mut *(arg as *mut VfoState) });
        return 1;
    }
    let st = unsafe { &*(arg as *const VfoState) };
    if st.has_slot_plugin != 0 {
        let ch = active_ch(st);
        let opp_y = if st.active_slot == 0 { 40i16 } else { 8i16 };
        let mut ctx = VfoSlotCtx {
            fb_ptr: api.framebuffer_ptr() as u32,
            active_freq_hz: ch.rx_frequency_hz,
            rssi_dbm: st.radio.rssi_dbm,
            afc_raw: api.prop_get32(prop::RF_AFC) as u16 as i16,
            x: 0, y: opp_y as u8, w: 128, h: 24,
            region_id: VFO_SLOT_OPPOSITE_HALF,
            active_slot: st.active_slot,
            mod_mode: ch.modulation,
            mic_af_db: (api.prop_get32(prop::AUD_MIC_LEVEL) & 0x7F) as u8,
            flags: st.radio.ptt_active | (st.radio.squelch_open << 1) | (u8::from(st.hold_dir != 0) << 2),
            tick_div: st.tick_div as u8,
            anim_progress: st.half_wipe,
            squelch_lvl: ch.squelch_level,
            key_event: 0,
            step_dir: st.hold_dir,
            priority: 0,
            aux: [0; 4],
        };
        if SVC_SLOT.call_with(api, VFO_SLOT_OP_QUERY, &ctx) == Some(1) {
            let _ = SVC_SLOT.call_with(api, VFO_SLOT_OP_RENDER, &ctx);
        }
        ctx.region_id = VFO_SLOT_ATTR_LINE;
        ctx.x = 24; ctx.y = if st.active_slot == 0 { 24 } else { 56 }; ctx.w = 76; ctx.h = 7;
        if SVC_SLOT.call_with(api, VFO_SLOT_OP_QUERY, &ctx) == Some(1) {
            let _ = SVC_SLOT.call_with(api, VFO_SLOT_OP_RENDER, &ctx);
        }
    }
    let on_top = if st.radio.ptt_active != 0 {
        st.radio.active_vfo == 0
    } else if st.cfg.watch_mode == 0 {
        st.active_slot == 0
    } else {
        st.radio.listening_vfo == 0
    };
    apply_half_fx(api, st, on_top);
    1
}

krx_entry!(entry);
