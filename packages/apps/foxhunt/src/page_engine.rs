//! P1 v2 Block 5 (`page_engine`): RF RSSI Sampling, Multipath Smoothing, Peak/Null & Geiger Audio.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KrxApiTable, KrxRfProfile, Op, krx_entry, prop, sub,
    types::{RF_AGC_AUTO_FM, RF_AGC_MANUAL_0, RF_PROF_SILENT_PA, RF_ROUTE_MUTED},
};
use shared::*;

fn median3(a: i16, b: i16, c: i16) -> i16 {
    if a <= b {
        if b <= c { b } else if a <= c { c } else { a }
    } else if a <= c {
        a
    } else if b <= c {
        c
    } else {
        b
    }
}

fn read_rf(api: &KrxApiTable, st: &mut State) {
    let f = api.prop_get32(prop::RF_FREQ);
    if f > 0 {
        st.freq_hz = f;
        if st.detune_mode == 0 {
            st.base_freq_hz = f;
        }
    }
    if st.att_settle > 0 {
        st.att_settle -= 1;
        return;
    }
    let raw_i32 = api.prop_get32(prop::RF_RSSI) as i32;
    if raw_i32 == 0 {
        return;
    }
    let raw = raw_i32.clamp(-145, -20) as i16;
    st.raw_dbm = raw;
    st.snr = (api.prop_get32(prop::RF_SNR) & 0xFF) as u8;
    st.noise = (api.prop_get32(prop::RF_NOISE) & 0xFF) as u8;
    st.carrier = u8::from(api.prop_get32(prop::RF_CARRIER) == 1);

    // Smart Auto-ATT: automatically step BK4829 hardware attenuation as transmitter gets close
    // so RSSI never saturates at S9+40, with hysteresis to prevent gain-step chatter.
    if st.cfg.agc_lock == 0 {
        if raw >= -60 && st.att_step < 4 {
            st.att_hold = st.att_hold.saturating_add(1);
            if st.att_hold >= 3 {
                st.att_step += 1;
                st.att_hold = 0;
                st.att_settle = 2;
                apply_rf_mode(api, st);
                return;
            }
        } else if raw <= -98 && st.att_step > 0 {
            st.att_hold = st.att_hold.saturating_add(1);
            if st.att_hold >= 12 {
                st.att_step -= 1;
                st.att_hold = 0;
                st.att_settle = 2;
                apply_rf_mode(api, st);
                return;
            }
        } else {
            st.att_hold = 0;
        }
    }

    // Compensate active BK4829 hardware attenuation only when an actual signal is present
    let att_db = if st.att_step == 0 || raw <= -118 {
        0
    } else {
        unsafe { *ATT_DB.get_unchecked(st.att_step as usize) }
    };
    let comp = (raw as i32 + att_db as i32).clamp(-145, 30) as i16;

    // 3-sample median pre-filter kills multipath spike glitches
    let idx = if st.med_idx < 3 { st.med_idx as usize } else { 0 };
    unsafe { *st.med_buf.get_unchecked_mut(idx) = comp };
    st.med_idx = if idx >= 2 { 0 } else { (idx + 1) as u8 };
    let med = if st.med_fill < 3 {
        st.med_fill += 1;
        comp
    } else {
        median3(st.med_buf[0], st.med_buf[1], st.med_buf[2])
    };

    // Snappy EMA multipath damping: Fast (raw median), Balanced (>>1), Heavy (>>2)
    let shift = st.cfg.smooth_mode.min(2) as i32;
    let target = (med as i32) << 4;
    if st.ema_x16 == 0 || shift == 0 {
        st.ema_x16 = target;
    } else {
        st.ema_x16 += (target - st.ema_x16) >> shift;
    }
    st.cur_dbm = ((st.ema_x16 + 8) >> 4) as i16;
}

#[inline(never)]
fn apply_rf_mode(api: &KrxApiTable, st: &mut State) {
    // Isolate from VFO dual-watch/cross-band hopping so frequency & RSSI never jump
    let _ = api.prop_set32(prop::RF_WATCH_MODE, 0xFF00_00FF);
    let agc_mode = st.cfg.agc_lock.min(6);
    let agc = if agc_mode == 1 || (agc_mode == 0 && st.att_step == 0) {
        st.att_step = 0;
        RF_AGC_AUTO_FM
    } else {
        if agc_mode >= 2 {
            st.att_step = (agc_mode - 2).min(4);
        }
        // att_step 0 = 0dB (MANUAL_0+4) .. att_step 4 = -70dB (MANUAL_0+0)
        RF_AGC_MANUAL_0 + (4 - st.att_step.min(4))
    };
    let station = st.cfg.audio_mode == 1;
    let mut prof_raw = core::mem::MaybeUninit::<KrxRfProfile>::uninit();
    let prof = unsafe {
        let p = prof_raw.as_mut_ptr() as *mut u8;
        let mut i = 0usize;
        while i < 16 {
            core::ptr::write_volatile(p.add(i), 0);
            i += 1;
        }
        let r = &mut *prof_raw.as_mut_ptr();
        r.mode = 0xFF; // RF_MODE_KEEP
        r.agc = agc;
        if !station {
            r.audio_route = RF_ROUTE_MUTED;
            r.flags = RF_PROF_SILENT_PA;
        }
        r
    };
    let _ = api.prop_set(prop::RF_MONITOR, u8::from(station));
    let _ = api.call_op(
        Op::RfTune,
        sub::rf_tune::PROFILE as usize,
        (prof as *const KrxRfProfile) as usize,
        0,
    );
}

#[inline(never)]
fn reset_hunt(api: &KrxApiTable, st: &mut State) {
    read_rf(api, st);
    st.peak_dbm = st.cur_dbm;
    st.min_dbm = st.cur_dbm;
    st.trend_ref = st.cur_dbm;
    st.trend_delta = 0;
    st.trend_tick = 0;
    st.bar_tgt = pinpoint_permille(api, st);
    st.bar_cur = st.bar_tgt;
    st.hist_n = 0;
    st.hist_tick = 0;
    st.polar_has_data = 0;
    st.polar_peak_sec = 0;
    st.polar_null_sec = 6;
    let mut i = 0usize;
    while i < POLAR_SECTORS {
        unsafe { *st.polar.get_unchecked_mut(i) = DBM_FLOOR as i16 };
        i += 1;
    }
}

#[inline(never)]
fn update_polar(st: &mut State) {
    let sec = ((((st.heading_deg as u32) * 2185) >> 16) as usize).min(POLAR_SECTORS - 1);
    let cur = st.cur_dbm;
    if unsafe { *st.polar.get_unchecked(sec) } < cur {
        unsafe { *st.polar.get_unchecked_mut(sec) = cur };
    }
    st.polar_has_data = 1;
    let mut p_sec = 0usize;
    let mut n_sec = 0usize;
    let mut p_val = -200i16;
    let mut n_val = 0i16;
    let mut i = 0usize;
    while i < POLAR_SECTORS {
        let v = unsafe { *st.polar.get_unchecked(i) };
        if v > DBM_FLOOR as i16 {
            if v > p_val {
                p_val = v;
                p_sec = i;
            }
            if v < n_val {
                n_val = v;
                n_sec = i;
            }
        }
        i += 1;
    }
    st.polar_peak_sec = p_sec as u8;
    st.polar_null_sec = n_sec as u8;
}

/// Composite pinpoint score (`0..=1000`):
/// - When `pinpoint_zoom` is active and close/attenuated (`cur_dbm >= -70 || att_step > 0`),
///   zooms into the live local `[peak - 18 .. peak]` window so 1 dB body-fade turns visibly
///   swing the bar, Geiger tone, and RGB gradient even right next to a 5W transmitter!
/// - At max `-70 dB` ATT if raw silicon RSSI still saturates (`raw_dbm >= -56`), blends
///   inverted BK4829 ex-noise (`127 - noise`) so close-in nulls still read cleanly.
#[inline(never)]
fn pinpoint_permille(api: &KrxApiTable, st: &mut State) -> i16 {
    let cur = st.cur_dbm as i32;
    let (lo, span) = if st.cfg.pinpoint_zoom != 0 && (cur >= -70 || st.att_step > 0) {
        let hi = (st.peak_dbm as i32).max(cur);
        let lo = (st.min_dbm as i32).max(hi - 20).min(hi - 10);
        (lo, (hi - lo).max(10))
    } else {
        (DBM_FLOOR, DBM_SPAN)
    };
    st.peak_x = (5 + udiv32(api, ((st.peak_dbm as i32 - lo).clamp(0, span) as u32) * 117, span as u32).min(117)) as u8;
    st.min_x = (5 + udiv32(api, ((st.min_dbm as i32 - lo).clamp(0, span) as u32) * 117, span as u32).min(117)) as u8;
    if st.att_step >= 4 && st.raw_dbm >= -56 {
        return (1007 - (st.noise.min(127) as i16)).clamp(0, 1000);
    }
    udiv32(api, ((cur - lo).clamp(0, span) as u32) * 1000, span as u32).min(1000) as i16
}

fn tick_geiger(api: &KrxApiTable, st: &mut State) {
    if st.pulse_ttl > 0 {
        st.pulse_ttl -= 1;
    }
    let gate = st.cfg.gate_dbm as i32;
    let now = api.ticks_ms();
    // Gate against smoothed compensated RSSI so Geiger stops the instant the fox unkeys
    if (st.cur_dbm as i32) < gate {
        st.last_geiger_ms = now;
        return;
    }
    // In pinpoint zoom mode `bar_tgt` is already normalized to 0..=1000 over the local window
    let zoomed = st.cfg.pinpoint_zoom != 0 && ((st.cur_dbm as i32) >= -70 || st.att_step > 0);
    let frac_permille = if zoomed {
        st.bar_tgt.clamp(0, 1000) as i32
    } else {
        let g_lo = dbm_to_permille(api, gate) as i32;
        udiv32(
            api,
            ((st.bar_tgt as i32 - g_lo).max(0) as u32) * 1000,
            (1000 - g_lo).max(1) as u32,
        )
        .min(1000) as i32
    };

    // Modes: 0=Both (rate+pitch), 1=Rate (880 Hz ref pip), 2=Pitch (steady 220 ms musical tone),
    //        3=Click (authentic 1 ms / 240 Hz single-edge Geiger-Muller transient snap + organic jitter)
    let tm = st.cfg.tone_mode & 3;
    let base_ms: u32 = if tm == 2 {
        220
    } else if tm == 3 {
        (750 - ((frac_permille * 695) >> 10)).clamp(55, 750) as u32
    } else {
        (680 - ((frac_permille * 610) >> 10)).clamp(70, 680) as u32
    };
    // Subtle organic jitter on Click mode so it sounds like a real Geiger tube, not a metronome
    let interval_ms = if tm == 3 && base_ms > 90 {
        base_ms.wrapping_add((now & 0x3F).saturating_sub(32))
    } else {
        base_ms
    };
    if now.wrapping_sub(st.last_geiger_ms) >= interval_ms {
        st.last_geiger_ms = now;
        st.pulse_ttl = 3;
        if st.cfg.audio_mode == 0 {
            let (freq, dur): (u32, usize) = match tm {
                1 => (880, 15),
                2 => ((420 + ((frac_permille * 1380) >> 10)).clamp(420, 1800) as u32, 32),
                3 => (240, 1),
                _ => ((440 + ((frac_permille * 1210) >> 10)).clamp(440, 1650) as u32, 14),
            };
            let a0 = (sub::aud::DAC_TONE as usize) | ((freq as usize) << 8);
            let _ = api.call_op(Op::Aud, a0, dur, 0);
            st.tone_wait_ticks = 1;
        }
    }
}

fn tick_50ms(api: &KrxApiTable, st: &mut State) {
    // Advance visual animation phase calmly (~10 Hz) to eliminate LCD/RigWire shimmer artifacts
    st.rx_fresh_cnt = st.rx_fresh_cnt.wrapping_add(1);
    if (st.rx_fresh_cnt & 3) == 0 {
        st.anim_phase = if st.anim_phase >= 11 { 0 } else { st.anim_phase + 1 };
    }

    // Never sample TX self-leakage or fire Geiger while transmitting on this radio
    if api.prop_get32(prop::RF_TX) == 1 {
        st.audio_tick = 0;
        return;
    }

    // Skip the single 25 ms tick that overlaps the 18 ms DAC1 click so BK4829 RSSI is
    // always sampled with TIM7 stopped and PA4 parked at quiet DC (zero EMI feedback).
    if st.tone_wait_ticks > 0 {
        st.tone_wait_ticks -= 1;
        if st.pulse_ttl > 0 {
            st.pulse_ttl -= 1;
        }
        return;
    }

    read_rf(api, st);
    if st.cur_dbm > st.peak_dbm {
        // Eyes-free new-peak confirmation chime on decoupled DAC1 (at least +2 dB jump above gate)
        if st.cfg.audio_mode == 0
            && (st.cur_dbm as i32) >= (st.cfg.gate_dbm as i32)
            && st.cur_dbm >= st.peak_dbm + 2
        {
            let a0 = (sub::aud::DAC_TONE as usize) | (2600usize << 8);
            let _ = api.call_op(Op::Aud, a0, 18, 0);
            st.tone_wait_ticks = 1;
        }
        st.peak_dbm = st.cur_dbm;
    }
    if st.cur_dbm < st.min_dbm {
        st.min_dbm = st.cur_dbm;
    }
    st.bar_tgt = pinpoint_permille(api, st);

    // 1-second trend delta + optional peak auto-decay + hands-free radar step (40 * 25ms)
    st.trend_tick = st.trend_tick.saturating_add(1);
    if st.trend_tick >= 40 {
        st.trend_tick = 0;
        st.trend_delta = st.cur_dbm - st.trend_ref;
        st.trend_ref = st.cur_dbm;
        if st.cfg.peak_decay != 0 && st.peak_dbm > st.cur_dbm {
            st.peak_dbm -= 1;
        }
        if st.view == VIEW_RADAR && st.cfg.auto_sweep != 0 {
            st.heading_deg = if st.heading_deg >= 330 { 0 } else { st.heading_deg + 30 };
        }
    }

    // Update polar radar sector automatically when on Radar page
    if st.view == VIEW_RADAR {
        update_polar(st);
    }

    // Push sample into Sweep history ring (hist_dbm stored as u8 offset from DBM_FLOOR)
    let decim = unsafe { *SPAN_TICKS.get_unchecked((st.cfg.span_idx & 3) as usize) };
    st.hist_tick = st.hist_tick.saturating_add(1);
    if st.hist_tick >= decim {
        st.hist_tick = 0;
        if (st.hist_n as usize) >= HIST_MAX {
            let mut i = 1usize;
            while i < HIST_MAX {
                unsafe {
                    *st.hist_dbm.get_unchecked_mut(i - 1) = *st.hist_dbm.get_unchecked(i);
                    *st.hist_snr.get_unchecked_mut(i - 1) = *st.hist_snr.get_unchecked(i);
                    *st.hist_noise.get_unchecked_mut(i - 1) = *st.hist_noise.get_unchecked(i);
                }
                i += 1;
            }
            st.hist_n = (HIST_MAX - 1) as u8;
        }
        let n = st.hist_n as usize;
        if n < HIST_MAX {
            let dbm_off = (st.cur_dbm as i32 - DBM_FLOOR).clamp(0, 120) as u8;
            unsafe {
                *st.hist_dbm.get_unchecked_mut(n) = dbm_off;
                *st.hist_snr.get_unchecked_mut(n) = st.snr;
                *st.hist_noise.get_unchecked_mut(n) = st.noise;
            }
            st.hist_n += 1;
        }
    }

    tick_geiger(api, st);
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };
    match cmd {
        ENG_INIT => {
            apply_rf_mode(api, st);
            reset_hunt(api, st);
            1
        }
        ENG_TICK_50MS => {
            tick_50ms(api, st);
            1
        }
        ENG_RESET_HUNT => {
            reset_hunt(api, st);
            1
        }
        ENG_SWEEP_RESET => {
            st.hist_n = 0;
            st.hist_tick = 0;
            st.scrub_on = 0;
            st.scrub_idx = 0;
            1
        }
        4 => {
            apply_rf_mode(api, st);
            1
        }
        5 => {
            update_polar(st);
            1
        }
        _ => 0,
    }
}

krx_entry!(page_entry);
