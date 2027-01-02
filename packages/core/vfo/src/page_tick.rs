//! P1 v2 Block 13 (`PAGE_TICK`): Boot Start, Kinetic Physics Engine, Radio Polling,
//! and Deep Plugin TX/RX Pipeline Dispatch (`SVC_VFO_PTT`, `SVC_VFO_RX`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KrxApiTable, KrxRadioState, Op, VFO_PIPE_ACTIVE_TX, VFO_PIPE_POST_TX, VFO_PIPE_PRE_TX,
    VFO_PIPE_RX_CLOSE, VFO_PIPE_RX_OPEN, VFO_PIPE_RX_TICK, VfoPipeCtx, krx_entry, prop, sub,
};
use shared::*;

#[inline(never)]
fn dispatch_pipe(api: &KrxApiTable, st: &mut VfoState, svc: kern_sdk::svc::Service, kind: u8) {
    if !svc.available(api) {
        return;
    }
    let ch = active_ch(st);
    let (rx_hz, tx_hz, rx_sub, tx_sub, uid, mod_mode, pwr_mw, sc0, sc1, sc2) = (
        ch.rx_frequency_hz,
        ch.tx_frequency_hz,
        ch.rx_subaudible,
        ch.tx_subaudible,
        ch.uid,
        ch.modulation,
        ch.power_mw,
        ch.scram_mode,
        ch.scram_param,
        ch.scram_hop,
    );
    let ctx = unsafe { &mut *(st.io_buf.as_mut_ptr() as *mut VfoPipeCtx) };
    *ctx = VfoPipeCtx {
        rx_freq_hz: rx_hz,
        tx_freq_hz: tx_hz,
        duration_ms: 0,
        rx_subaudible: rx_sub,
        tx_subaudible: tx_sub,
        ch_uid: uid,
        rssi_dbm: st.radio.rssi_dbm,
        vfo_slot: st.active_slot,
        mod_mode,
        power_lvl: if pwr_mw >= 4000 { 2 } else if pwr_mw >= 1500 { 1 } else { 0 },
        event_kind: kind,
        step_dir: st.hold_dir,
        flags: st.radio.squelch_open | (st.radio.ptt_active << 1),
        aux: [sc0, sc1, sc2, 0, 0, 0],
    };
    let _ = svc.call_with(api, kind as u32, ctx);
}

#[inline(never)]
fn q(st: &mut VfoState, b: u8, c: u8, a: u8) {
    queue_blk(st, b, c, a);
}

#[inline(never)]
fn sp_step(cur: i16, tgt: i16, sp: u8) -> i16 {
    spring_step(cur, tgt, sp)
}

#[inline(never)]
fn tick_rep(api: &KrxApiTable, st: &mut VfoState) -> u8 {
    if st.rep.held_key == 0 {
        return 0;
    }
    if st.rep.rem_ms == 0xFFFF {
        st.rep.rem_ms = 200 + (api.prop_get(prop::HOLD_DELAY).min(3) as u16) * 110;
        return 0;
    }
    let dt = st.tick_dt;
    if st.rep.rem_ms > dt {
        st.rep.rem_ms -= dt;
        return 0;
    }
    let mut ms = 60u16 + ((api.prop_get(prop::REPEAT_RATE).min(3) as u16) << 5);
    if st.rep.steps >= 5 && api.prop_get(prop::FAST_SCROLL) != 0 {
        ms = (ms >> 1).max(35);
    }
    st.rep.steps = st.rep.steps.saturating_add(1);
    st.rep.rem_ms = ms;
    st.rep.held_key
}

#[inline(never)]
fn mic_to_seg(af_db: u8) -> u8 {
    // Non-linear logarithmic mic meter curve over (afDB - 26)
    const TH: [u8; 12] = [1, 2, 4, 7, 11, 16, 23, 32, 43, 57, 75, 95];
    let v = af_db.saturating_sub(26);
    let mut s = 0u8;
    while (s as usize) < 12 && v >= TH[s as usize] {
        s += 1;
    }
    s
}

#[inline(never)]
fn update_peak(seg: u8, peak: &mut u8, hold: &mut u8, tick_div: u16) -> bool {
    if seg >= *peak {
        let chg = seg != *peak;
        *peak = seg;
        *hold = 48;
        chg
    } else if *hold > 0 {
        *hold -= 1;
        false
    } else if *peak > 0 && (tick_div & 3) == 0 {
        *peak -= 1;
        true
    } else {
        false
    }
}

#[inline(never)]
fn tick_kinetic(api: &KrxApiTable, st: &mut VfoState, rx_live: bool) -> bool {
    let mut dirty = false;
    let s1 = u8::from(st.anim_speed != 0);
    if st.ui_mode == UI_FLOAT_MENU && st.menu_x_q4 != st.menu_target_x_q4 {
        st.menu_x_q4 = sp_step(st.menu_x_q4, st.menu_target_x_q4, s1);
        dirty = true;
    }
    if st.ui_mode == UI_POPOVER || st.ui_mode == UI_TONE_DCS {
        if st.menu_x_q4 != 0 {
            st.menu_x_q4 = sp_step(st.menu_x_q4, 0, s1);
            dirty = true;
        }
        if st.ui_mode == UI_POPOVER
            && (st.pop_kind == POP_SLIDER || st.pop_kind == POP_MIC_GAIN || st.pop_kind == POP_RF_AFC)
        {
            let tgt: i16 = if st.pop_kind == POP_SLIDER {
                let v = st.pop_val.min(9) as i16;
                (v * 13 + (v >> 3)) << 4
            } else if st.pop_kind == POP_MIC_GAIN {
                let v = st.pop_val.min(31) as i16;
                (v * 3 + ((v * 13) >> 4)).min(118) << 4
            } else {
                ((st.pop_val.min(8) as i16) * 15).min(118) << 4
            };
            if st.sel_y_q4 != tgt {
                st.sel_y_q4 = sp_step(st.sel_y_q4, tgt, s1);
                dirty = true;
            }
        }
        if (st.tick_div & 7) == 0 {
            dirty = true;
        }
    }
    let fast = st.rep.steps != 0;
    let mut ri = 0usize;
    while ri < 8 {
        if st.digit_roll[ri] > 0 {
            let step = if s1 == 0 || fast { 16 } else { ((st.digit_roll[ri] + 1) >> 1).max(1) };
            st.digit_roll[ri] = st.digit_roll[ri].saturating_sub(step);
            dirty = true;
        }
        ri += 1;
    }
    if st.ui_mode != UI_VFO {
        return dirty;
    }
    if st.vfo_slide_q4 != 0 {
        st.vfo_slide_q4 = if fast { 0 } else { sp_step(st.vfo_slide_q4, 0, s1) };
        dirty = true;
    }
    if (st.tick_div & 3) == 0 {
        if st.radio.squelch_open != 0 && st.cfg.rx_style == RX_STYLE_DITHER {
            dirty = true;
        }
        if s1 != 0 && (st.cfg.ch_display_mode & 7) != 0 && active_ch(st).name[8] != 0 {
            st.marquee_px = st.marquee_px.wrapping_add(1);
            dirty = true;
        }
    }

    if st.radio.ptt_active != 0 {
        let af = (api.prop_get32(prop::AUD_MIC_LEVEL) & 0x7F) as u8;
        let old_seg = (st.mic_q4 >> 4) as u8;
        let tgt = (mic_to_seg(af) as u16) << 4;
        let next = if tgt >= st.mic_q4 { tgt } else { st.mic_q4.saturating_sub(((st.mic_q4 - tgt) >> 1).max(4)) };
        st.mic_q4 = next;
        let seg = ((next >> 4) as u8).min(12);
        dirty |= (seg != old_seg) | update_peak(seg, &mut st.mic_peak, &mut st.mic_peak_hold, st.tick_div);
    } else if rx_live {
        let old_seg = (st.s_bar_q4 >> 4) as u8;
        let r = (st.radio.rssi_dbm as i32 + 127).clamp(0, 84) as u32;
        let tgt = ((r * 27) >> 4).min(192) as u16;
        let next = if tgt >= st.s_bar_q4 {
            st.s_bar_q4 + (((tgt - st.s_bar_q4) + 1) >> 1)
        } else {
            st.s_bar_q4.saturating_sub(((st.s_bar_q4 - tgt) >> 2).max(1))
        };
        st.s_bar_q4 = next;
        let seg = ((next >> 4) as u8).min(12);
        dirty |= (seg != old_seg) | update_peak(seg, &mut st.s_peak, &mut st.s_peak_hold, st.tick_div);
    } else if st.s_bar_q4 != 0 || st.s_peak != 0 {
        st.s_bar_q4 = 0;
        st.s_peak = 0;
        dirty = true;
    }
    dirty
}

fn on_tick(api: &KrxApiTable, st: &mut VfoState) -> u32 {
    st.tick_div = st.tick_div.wrapping_add(1);
    if st.tick_div == 1 {
        q(st, PAGE_MEMORY, CMD_STO_SEED_CH, 0);
    }
    let mut dirty = false;

    let mut next = st.radio;
    let _ = api.call_op(Op::RfVfo, sub::rf_vfo::STATE as usize, &mut next as *mut KrxRadioState as usize, 0);

    if next.ptt_active != st.prev_ptt {
        st.prev_ptt = next.ptt_active;
        st.tx_ticks = 0;
        st.center_wipe = 0;
        let saved = st.ptt_latched;
        if next.ptt_active != 0 {
            st.scanning = 0;
            if st.ui_mode != UI_VFO {
                st.ptt_latched = st.ui_mode;
                st.ui_mode = UI_VFO;
            }
        } else if saved != 0 {
            st.ui_mode = saved;
            st.ptt_latched = 0;
        }
        st.dirty_mask = DIRTY_ALL;
        dirty = true;
        dispatch_pipe(api, st, SVC_PTT, if next.ptt_active != 0 { VFO_PIPE_PRE_TX } else { VFO_PIPE_POST_TX });
    } else if next.ptt_active != 0 {
        st.tx_ticks = st.tx_ticks.saturating_add(1);
        if (st.tick_div & 3) == 0 {
            st.dirty_mask |= DIRTY_BAR;
            dirty = true;
            dispatch_pipe(api, st, SVC_PTT, VFO_PIPE_ACTIVE_TX);
        }
    }

    if next.squelch_open != st.prev_rx {
        st.prev_rx = next.squelch_open;
        dirty = true;
        dispatch_pipe(api, st, SVC_RX, if next.squelch_open != 0 { VFO_PIPE_RX_OPEN } else { VFO_PIPE_RX_CLOSE });
    } else if next.squelch_open != 0 && (st.tick_div & 3) == 0 {
        dispatch_pipe(api, st, SVC_RX, VFO_PIPE_RX_TICK);
    }

    let chg_full = next.squelch_open != st.radio.squelch_open
        || next.ptt_active != st.radio.ptt_active
        || next.active_vfo != st.radio.active_vfo
        || (next.listening_vfo != st.radio.listening_vfo && next.squelch_open != 0)
        || next.lock_active != st.radio.lock_active
        || next.subaudible_matched != st.radio.subaudible_matched
        || next._reserved != st.radio._reserved;
    let rx_live = next.squelch_open != 0 || (next._reserved & 1) != 0;
    let chg_rssi = st.ui_mode == UI_VFO && rx_live && next.rssi_dbm.abs_diff(st.radio.rssi_dbm) >= 3;
    st.radio = next;
    if chg_full {
        st.active_slot = next.active_vfo.min(2);
        st.dirty_mask = DIRTY_ALL;
        q(st, PAGE_OPS, CMD_OPS_SYNC_SB, 0);
        dirty = true;
    } else if chg_rssi {
        st.dirty_mask |= DIRTY_BAR;
        dirty = true;
    }

    let rk = tick_rep(api, st);
    let rf_free = st.radio.ptt_active == 0 && st.radio.lock_active == 0;
    if st.roger_phase != 0 {
        q(st, PAGE_PTT, 1, 0);
    } else if (st.scanning | st.scan_dirty) != 0 && rf_free {
        q(st, PAGE_SCAN, 0, 0);
        dirty = true;
    } else if st.sniffing_tone != 0 && rf_free && (st.tick_div & 3) == 0 {
        q(st, PAGE_OPS, CMD_OPS_SNIFF_TONE, 0);
    } else if st.ui_mode == UI_VFO && st.cfg.layout_id == LAYOUT_SPLIT_SCOPE
        && st.radio.squelch_open == 0 && rf_free && (st.tick_div & 3) == 0
    {
        q(st, PAGE_OPS, CMD_OPS_SCOPE_STEP, 0);
    }

    if st.dirty_vfo_ticks > 0 {
        st.dirty_vfo_ticks -= 1;
        if st.dirty_vfo_ticks == 0 {
            q(st, PAGE_STORAGE, CMD_STO_FLUSH_VFO, 0);
        }
    }
    if (st.entry_len > 0 || st.cursor_pos > 0) && (st.tick_div & 7) == 0 {
        dirty = true;
    }
    dirty |= tick_kinetic(api, st, rx_live);
    if rk != 0 {
        return chain_page(PAGE_CTRL, CMD_CTRL_KEY, (rk - 1) & 0x3F);
    }
    u32::from(dirty)
}

fn entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    on_tick(api, unsafe { &mut *(arg as *mut VfoState) })
}

krx_entry!(entry);
