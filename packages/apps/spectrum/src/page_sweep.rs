//! Block 0: Configurable Chunked RF Sweep Engine, Multi-Peak Cycling & Live CTCSS Monitor.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, KrxSweepReq, Op, krx_entry, prop, sub};
use shared::*;

fn sql_thr(st: &State) -> i16 {
    if st.cfg.sql_dbm > -128 {
        st.cfg.sql_dbm as i16
    } else {
        val_to_dbm(st.nf_val.saturating_add(10))
    }
}

#[inline(never)]
fn set_p(api: &KrxApiTable, id: u8, v: u8) {
    let _ = api.prop_set(id, v);
}

#[inline(never)]
fn update_monitor(api: &KrxApiTable, st: &mut State, mode: u8) {
    let enable = mode != 0;
    if enable {
        let bw_code = ((0x3102u16 >> ((st.cfg.bw_idx & 3) << 2)) & 3) as usize;
        set_p(api, prop::RF_AGC, st.cfg.agc_on);
        let _ = api.call_op(Op::RfTune, bin_freq_hz(st, st.cur_bin) as usize, bw_code, active_tune_step(st) as usize);
        set_p(api, prop::RF_MODULATION, st.cfg.mod_mode);
        st.mon_ctcss = 0;
        st.sweep_cnt = 0;
    }
    let mon = u8::from(enable && st.muted == 0);
    set_p(api, prop::RF_AF_MODE, mon);
    set_p(api, prop::RF_MONITOR, mon);
    st.monitoring = mode;
}

fn tick_monitor(api: &KrxApiTable, st: &mut State) {
    let rssi = api.prop_get32(prop::RF_RSSI) as i32 as i16;
    st.mon_rssi = rssi;
    if (st.frame & 3) == 0 {
        let ct = api.prop_get32(prop::RF_CTCSS_SCAN) as u16;
        if ct.wrapping_sub(600) <= 2000 {
            st.mon_ctcss = ct;
            if st.cfg.auto_log != 0 {
                record_hit(st, bin_freq_hz(st, st.cur_bin), rssi, ct);
            }
        }
    }

    let v = dbm_to_val(rssi);
    let idx = (st.cur_bin & 63) as usize;
    st.raw[idx] = v;
    st.smooth_q4[idx] = (v as u16) << 4;
    if v > st.peak[idx] {
        st.peak[idx] = v;
    }

    if st.muted == 0 && st.cfg.sql_dbm > -128 {
        set_p(api, prop::RF_MONITOR, u8::from(rssi >= st.cfg.sql_dbm as i16));
    }
    if st.monitoring == 2 && st.cfg.auto_listen == 1 {
        if rssi >= sql_thr(st) - 3 {
            st.sweep_cnt = 0;
        } else {
            st.sweep_cnt = st.sweep_cnt.saturating_add(1);
            if st.sweep_cnt > 12 {
                update_monitor(api, st, 0);
            }
        }
    }
}

#[inline(never)]
fn push_waterfall_row(api: &KrxApiTable, st: &mut State) {
    let mask = (1u8 << (st.cfg.wf_div & 3)) - 1;
    st.sweep_cnt = st.sweep_cnt.wrapping_add(1);
    if (st.sweep_cnt & mask) != 0 {
        return;
    }
    let head = if st.wf_head == 0 {
        (WF_ROWS - 1) as u8
    } else {
        st.wf_head - 1
    };
    st.wf_head = head;
    let nf = st.nf_val as i16;
    let rng = ((st.dyn_rng as i16) >> 1).max(20) as u32;
    let gamma = st.cfg.wf_gamma;
    let mut b = 0usize;
    while b < NUM_BINS {
        let v = (st.smooth_q4[b] >> 4) as i16;
        let rel = (v - nf - 3).clamp(0, rng as i16) as u32;
        let raw_lvl = api.udivmod(rel * 15, rng) as u8;
        let lvl = wf_apply_gamma(raw_lvl, gamma);
        wf_set_nibble(st, head as usize, b, lvl);
        b += 1;
    }
}

#[inline(never)]
fn record_hit(st: &mut State, freq_hz: u32, dbm: i16, ctcss: u16) {
    let cnt = (st.hit_cnt as usize).min(MAX_HITS);
    let mut i = 0usize;
    while i < cnt {
        let h = unsafe { st.hits.get_unchecked_mut(i) };
        if freq_hz.abs_diff(h.freq_hz) <= 10_000 {
            if dbm > h.peak_dbm {
                h.peak_dbm = dbm;
            }
            if ctcss >= 600 {
                h.ctcss = ctcss;
            }
            h.count = h.count.saturating_add(1);
            return;
        }
        i += 1;
    }
    let slot = if cnt < MAX_HITS {
        st.hit_cnt = (cnt + 1) as u8;
        cnt
    } else {
        (st.frame as usize) & 7
    };
    let h = unsafe { st.hits.get_unchecked_mut(slot) };
    h.freq_hz = freq_hz;
    h.peak_dbm = dbm;
    h.ctcss = ctcss;
    h.count = 1;
    h.mod_mode = st.cfg.mod_mode;
    h.bw_idx = st.cfg.bw_idx;
}

fn sweep_slice(api: &KrxApiTable, st: &mut State) {
    let mem = st.cfg.scan_mode == SCAN_MEM && st.ch_count > 0;
    let limit = if mem { (st.ch_count as usize).min(NUM_BINS) } else { NUM_BINS };
    let slice = 8usize << (st.cfg.sweep_spd & 3);
    let pos = (st.sweep_pos as usize).min(limit - 1);
    let count = slice.min(limit - pos);
    let mut rssi_buf = core::mem::MaybeUninit::<[i16; 64]>::uninit();
    let buf_ptr = rssi_buf.as_mut_ptr() as *mut i16;
    let mut k = 0usize;
    let step = if mem { 0 } else { bin_step_hz(st) };
    while k < count {
        let req = KrxSweepReq {
            start_hz: bin_freq_hz(st, (pos + k) as u8),
            step_hz: step,
            count: if mem { 1 } else { count as u16 },
            _pad: 0,
            out_rssi: unsafe { buf_ptr.add(k) },
        };
        let n = api.call_op(
            Op::RfBulk,
            sub::rf_bulk::SWEEP as usize,
            &req as *const KrxSweepReq as usize,
            0,
        );
        if n == 0 {
            break;
        }
        k += n.min(count - k);
        if !mem {
            break;
        }
    }
    let got = k;
    if got == 0 {
        return;
    }

    let sm = st.cfg.smooth_lvl.min(4);
    let sub_ref = st.ref_valid != 0 && st.cfg.ref_mode == REF_SUBTRACT;
    let mut i = 0usize;
    while i < got {
        let bin = (pos + i) & 63;
        let mut v = dbm_to_val(unsafe { *buf_ptr.add(i) });
        if sub_ref {
            v = st.nf_val.saturating_add(v.saturating_sub(st.ref_trace[bin])).min(160);
        }
        st.raw[bin] = v;

        let tgt = (v as u16) << 4;
        let cur = st.smooth_q4[bin];
        st.smooth_q4[bin] = if cur == 0 || sm == 0 {
            tgt
        } else if tgt >= cur {
            let atk = if sm >= 4 { 2 } else { 1 };
            cur + ((tgt - cur + ((1 << atk) - 1)) >> atk)
        } else {
            cur - ((cur - tgt + ((1 << sm) - 1)) >> sm)
        };

        let pm = st.cfg.peak_mode;
        if pm == PEAK_OFF || v >= st.peak[bin] {
            st.peak[bin] = v;
        } else if pm != PEAK_MAX && (st.frame & if pm == PEAK_FAST { 1 } else { 7 }) == 0 && st.peak[bin] > 0 {
            st.peak[bin] -= 1;
        }
        i += 1;
    }

    let next_pos = pos + got;
    if next_pos < limit {
        st.sweep_pos = next_pos as u8;
        return;
    }
    st.sweep_pos = 0;

    let mut sum = 0u32;
    let mut min_v = 255u8;
    let mut pk_v = 0u8;
    let mut pk_b = 0u8;
    let mask_ptr = (&raw const st.spur_mask) as *const u32;
    let mut b = 0usize;
    while b < limit {
        let v = st.raw[b & 63];
        sum += v as u32;
        if v < min_v {
            min_v = v;
        }
        let masked = ((unsafe { *mask_ptr.add((b >> 5) & 1) } >> (b & 31)) & 1) != 0;
        if !masked && v > pk_v {
            pk_v = v;
            pk_b = b as u8;
        }
        b += 1;
    }
    st.peak_bin = pk_b;
    st.peak_val = pk_v;

    let fm = st.cfg.floor_mode;
    if fm == 0 {
        let target_nf = ((min_v as u16 * 3 + (sum >> 6) as u16) >> 2) as u8;
        if target_nf > st.nf_val {
            st.nf_val += 1;
        } else if target_nf < st.nf_val {
            st.nf_val -= 1;
        }
    } else {
        st.nf_val = 25 + fm * 10;
    }
    st.dyn_rng = 32 + st.cfg.range_idx * 12;

    push_waterfall_row(api, st);

    // Auto-Peak Focus (`Track` / `AutoRX`), Adaptive Auto-Squelch & Auto-Log Hits
    let pk_dbm = val_to_dbm(st.peak_val);
    if pk_dbm >= sql_thr(st) {
        if st.cfg.auto_log != 0 {
            record_hit(st, bin_freq_hz(st, st.peak_bin), pk_dbm, 0);
        }
        if st.cfg.auto_listen != 0 {
            st.cur_bin = st.peak_bin;
            if st.cfg.auto_listen == 1 {
                update_monitor(api, st, 2);
            }
        }
    }
}

fn block_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    match cmd & 0xFF {
        CMD_SWEEP_SLICE => sweep_slice(api, st),
        CMD_MONITOR_TICK => tick_monitor(api, st),
        CMD_SET_MONITOR => {
            let next = match cmd >> 8 {
                2 => st.monitoring.max(1),
                1 => u8::from(st.monitoring == 0),
                _ => 0,
            };
            update_monitor(api, st, next);
        }
        _ => {}
    }
    0
}

krx_entry!(block_entry);
