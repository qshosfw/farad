//! P1 v2 Block 4 (`PAGE_TUNING`): Precision Tuning Engine, Exact 3-Phase 8.33 kHz Airband,
//! 0.1 Hz BK4829 Vernier Sub-PLL, BandPlan Cycle, Keypad Auto-Complete & `SVC_VFO_TUNE`.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KrxApiTable, Op, TUNER_OP_TUNE, VFO_PIPE_TUNE_SET, VFO_PIPE_TUNE_STEP, VfoPipeCtx,
    krx_entry, sub,
};
use shared::*;

const BAND_DEFAULTS: [u32; 8] = [
    27_185_000, 50_100_000, 118_500_000, 145_500_000, 162_400_000, 223_500_000, 433_500_000, 446_006_250,
];

const DECADES: [u32; 8] = [
    100_000_000, 10_000_000, 1_000_000, 100_000, 10_000, 1_000, 100, 10,
];

#[inline(never)]
fn apply_freq(api: &KrxApiTable, st: &mut VfoState, next_hz: u32, dir: i8) {
    let s = (st.active_slot & 3) as usize;
    let cur = st.channels[s].rx_frequency_hz;
    let tx_off = if st.channels[s].tx_frequency_hz != 0 {
        st.channels[s].tx_frequency_hz.wrapping_sub(cur)
    } else {
        0
    };
    if cur != next_hz { st.last_freq_hz = cur; }
    st.channels[s].rx_frequency_hz = next_hz;
    st.dirty_vfo_ticks = 60;

    if next_hz < MIN_FREQ_HZ && SVC_TUNER.available(api) {
        let f10k = api.udivmod(next_hz, 10_000) as usize;
        let _ = SVC_TUNER.call(api, TUNER_OP_TUNE, f10k as *const ());
    } else {
        let hz = next_hz.clamp(MIN_FREQ_HZ, MAX_FREQ_HZ);
        if cur != hz && st.anim_speed != 0 && st.rep.steps == 0 {
            if st.cfg.anim_style == ANIM_ROLL {
                st.digit_roll_dir = if hz > cur { 1 } else { -1 };
                let mut k = 0usize;
                while k < 6 {
                    if api.udivmod(cur, DECADES[k]) != api.udivmod(hz, DECADES[k]) {
                        st.digit_roll[k] = 3;
                    }
                    k += 1;
                }
            } else if st.cfg.anim_style == ANIM_SLIDE {
                st.vfo_slide_q4 = if hz > cur { 3 << 4 } else { -(3 << 4) };
            }
        }
        st.channels[s].rx_frequency_hz = hz;
        st.channels[s].tx_frequency_hz = hz.wrapping_add(tx_off);
        if (st.cfg.flags & CFG_FLAG_AUTO_DX) != 0 && dir == 0 {
            if hz >= 108_000_000 && hz <= 137_000_000 {
                st.channels[s].modulation = 1; // AM Airband
                st.step_idx[s] = 9; // 8.33 kHz
            } else if hz >= 144_000_000 && st.channels[s].modulation == 1 {
                st.channels[s].modulation = 0; // FM
                st.step_idx[s] = 12; // 12.5 kHz
            }
        }
        let step = step_hz_for(st.step_idx[s]);
        let bw = usize::from((st.channels[s].flags & CH_FLAG_WIDE) != 0);
        let _ = api.call_op(Op::RfTune, hz as usize, bw, step as usize);
    }

    if SVC_TUNE.available(api) {
        let ch = st.channels[s];
        let ctx = unsafe { &mut *(st.io_buf.as_mut_ptr() as *mut VfoPipeCtx) };
        *ctx = VfoPipeCtx {
            rx_freq_hz: ch.rx_frequency_hz, tx_freq_hz: ch.tx_frequency_hz, duration_ms: 0,
            rx_subaudible: ch.rx_subaudible, tx_subaudible: ch.tx_subaudible, ch_uid: ch.uid,
            rssi_dbm: st.radio.rssi_dbm, vfo_slot: st.active_slot, mod_mode: ch.modulation,
            power_lvl: 0, event_kind: if dir != 0 { VFO_PIPE_TUNE_STEP } else { VFO_PIPE_TUNE_SET },
            step_dir: dir, flags: st.radio.squelch_open, aux: [0; 6],
        };
        let _ = SVC_TUNE.call_with(api, ctx.event_kind as u32, ctx);
    }
}

#[inline(never)]
fn step_freq(api: &KrxApiTable, st: &mut VfoState, up: bool) {
    st.entry_len = 0;
    st.scan_hang = 0;
    st.scan_dir = u8::from(!up);
    let s = (st.active_slot & 3) as usize;
    let cur = st.channels[s].rx_frequency_hz;
    let step_x10 = unsafe { *STEPS_10HZ.get_unchecked((st.step_idx[s] as usize).min(15)) };
    let delta: u32 = if step_x10 == 833 {
        if up {
            let d = if st.air_phase == 2 { 8_334 } else { 8_333 };
            st.air_phase = if st.air_phase >= 2 { 0 } else { st.air_phase + 1 };
            d
        } else {
            st.air_phase = if st.air_phase == 0 { 2 } else { st.air_phase - 1 };
            if st.air_phase == 2 { 8_334 } else { 8_333 }
        }
    } else {
        (step_x10 as u32) * 10
    };
    let min_f = if SVC_TUNER.available(api) { 150_000 } else { MIN_FREQ_HZ };
    let next = if up { cur.saturating_add(delta).min(MAX_FREQ_HZ) } else { cur.saturating_sub(delta).max(min_f) };
    apply_freq(api, st, next, if up { 1 } else { -1 });
}

#[inline(never)]
fn step_vernier(api: &KrxApiTable, st: &mut VfoState, up: bool) {
    let s = (st.active_slot & 3) as usize;
    if st.cursor_pos >= 9 {
        let d_dhz: i16 = if st.cursor_pos == 9 { 10 } else { 1 };
        let next = if up { st.fine_dhz[s].saturating_add(d_dhz).min(999) }
            else { st.fine_dhz[s].saturating_sub(d_dhz).max(-999) };
        st.fine_dhz[s] = next;
        let _ = api.call_op(Op::RfTune, sub::rf_tune::VERNIER as usize, s, next as u16 as usize);
        st.dirty_vfo_ticks = 60;
        return;
    }
    let delta = DECADES[(st.cursor_pos.saturating_sub(1) as usize).min(7)];
    let cur = st.channels[s].rx_frequency_hz;
    let next = if up { cur.saturating_add(delta).min(MAX_FREQ_HZ) } else { cur.saturating_sub(delta).max(MIN_FREQ_HZ) };
    apply_freq(api, st, next, if up { 1 } else { -1 });
}

#[inline(never)]
fn commit_digits(api: &KrxApiTable, st: &mut VfoState) {
    if st.entry_len == 0 { return; }
    let mut mhz_khz = 0u32;
    let mut i = 0usize;
    while i < 6 {
        let d = if i < st.entry_len as usize { st.entry_digits[i] } else { 0 };
        mhz_khz = mhz_khz * 10 + (d as u32);
        i += 1;
    }
    st.entry_len = 0;
    let hz = mhz_khz.saturating_mul(1_000);
    let min_f = if SVC_TUNER.available(api) { 150_000 } else { MIN_FREQ_HZ };
    if hz >= min_f && hz <= MAX_FREQ_HZ {
        apply_freq(api, st, hz, 0);
    } else {
        api.show_toast(b"Out of Range", 1000);
    }
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    let s = (st.active_slot & 3) as usize;
    match cmd as u8 {
        CMD_TUN_STEP => {
            if st.op_modes[s] != 0 {
                return chain_page(PAGE_MEMORY, CMD_STO_STEP_CH, st.op_arg);
            }
            step_freq(api, st, st.op_arg != 0);
        }
        CMD_TUN_DIGIT => {
            if st.op_modes[s] != 0 {
                if st.op_arg < 10 {
                    return chain_page(PAGE_SCOPE_HUD, 5, st.op_arg);
                }
            } else if st.op_arg == 10 && st.entry_len > 0 && st.entry_len < 3 {
                let d = &mut st.entry_digits;
                if st.entry_len == 1 { d[2] = d[0]; d[1] = 0; } else { d[2] = d[1]; d[1] = d[0]; }
                d[0] = 0;
                st.entry_len = 3;
            } else if st.op_arg < 10 && st.entry_len < 6 {
                st.entry_digits[st.entry_len as usize] = st.op_arg;
                st.entry_len += 1;
                if st.entry_len >= 6 { commit_digits(api, st); }
            }
        }
        CMD_TUN_COMMIT_DIG => {
            if st.op_arg != 0 {
                let step = step_hz_for(st.step_idx[s]);
                let f = st.channels[s].rx_frequency_hz;
                let snapped = api.udivmod(f + (step >> 1), step).saturating_mul(step);
                apply_freq(api, st, snapped, 0);
            } else if st.op_modes[s] != 0 {
                return chain_page(PAGE_MEMORY, CMD_STO_JUMP_CH, 0);
            } else {
                commit_digits(api, st);
            }
        }
        CMD_TUN_BAND => {
            st.entry_len = 0;
            if st.op_arg == 0xC0 {
                let mut bb = [0u8; 8];
                let bn = api.ipc_handoff_take(kern_sdk::HANDOFF_VFO, &mut bb);
                if bn >= 2 && bb[0] == 0x5A {
                    return chain_page(PAGE_MEMORY, CMD_STO_STEP_CH, 0x80 | (bb[1] & 0x1F));
                }
                if bn >= 8 && bb[0] == 0x42 {
                    let s = (st.active_slot & 3).min(2) as usize;
                    let hz = u32::from_le_bytes([bb[4], bb[5], bb[6], bb[7]]);
                    if hz >= MIN_FREQ_HZ {
                        st.op_modes[s] = 0;
                        st.shadow_freqs[s] = hz;
                        st.channels[s].rx_frequency_hz = hz;
                        st.channels[s].tx_frequency_hz = hz;
                        st.channels[s].modulation = bb[1];
                        let stp = u16::from_le_bytes([bb[2], bb[3]]);
                        if stp > 0 { st.channels[s].step_hz_x10 = stp; }
                        let mut k = 0usize;
                        while k < 16 { st.channels[s].name[k] = 0; k += 1; }
                        push_channel_to_radio(api, st, st.active_slot);
                        st.dirty_vfo_ticks = 48;
                    }
                }
            } else {
                let cur = active_ch(st).rx_frequency_hz;
                let mut next = BAND_DEFAULTS[0];
                let mut i = 0usize;
                while i < BAND_DEFAULTS.len() {
                    if BAND_DEFAULTS[i] > cur { next = BAND_DEFAULTS[i]; break; }
                    i += 1;
                }
                apply_freq(api, st, next, 0);
            }
        }
        CMD_TUN_VERNIER => step_vernier(api, st, st.op_arg != 0),
        CMD_TUN_SWAP_LAST => {
            if st.last_freq_hz >= MIN_FREQ_HZ {
                let prev = st.last_freq_hz;
                apply_freq(api, st, prev, 0);
            }
        }
        _ => {}
    }
    1
}

krx_entry!(entry);
