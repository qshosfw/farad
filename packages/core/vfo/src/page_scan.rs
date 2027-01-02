//! P1 v2 Block 25 (`PAGE_SCAN`): Ultra-Fast Time-Budgeted Burst RF Scanner for VFO & Memory/Zone Modes.
//!
//! Uses `Op::RfBulk` (`SWEEP` -> `Bk4829::sweep_rssi_fast`, ~550 µs in-band / ~1.6 ms VCO recal):
//! - **VFO mode**: Single-syscall 32-step burst sweep (~1,200–1,500 steps/s) with directional
//!   nearest-hit matching (ascending when scanning up, descending when scanning down).
//! - **Memory/Zone mode**: Time-budgeted burst up to 32 channels or 16 ms per UI tick
//!   (~500–1,200+ ch/s) with 2-record DMA Flash buffering and lazy demod lock.
//! - **UX**: Instant status-bar `SCAN` badge/icon sync on start/stop, short 5-tick (~100 ms)
//!   demod/CTCSS confirm window that promotes to 48-tick carrier hang once hardware squelch
//!   opens, and clean radio convergence when scanning stops mid-burst.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, KrxSweepReq, Op, krx_entry, prop, sub};
use shared::*;

const VFO_BURST: usize = 8;
const MEM_BURST_MAX: u8 = 32;
const MEM_BUDGET_MS: u32 = 16;
const SCAN_CONFIRM_HANG: u8 = 5;
const SCAN_ACTIVE_HANG: u8 = 48;

const SCAN_FLAG_TUNE: u8 = 1 << 0;
const SCAN_FLAG_SB: u8 = 1 << 1;

#[inline(never)]
fn tune_active(api: &KrxApiTable, st: &mut VfoState, s: usize) {
    push_channel_to_radio(api, st, st.active_slot);
    if st.op_modes[s] != 0 {
        queue_blk(st, PAGE_SCOPE_HUD, 2, s as u8);
    }
    st.dirty_mask = DIRTY_ALL;
    st.dirty_vfo_ticks = 60;
}

#[inline(never)]
fn copy_rec_to_slot(st: &mut VfoState, s: usize, idx: u16, off: usize) {
    st.mem_idx[s] = idx;
    let dst = &mut st.channels[s] as *mut ChannelRec as *mut u32;
    let src = unsafe { st.io_buf.as_ptr().add(off) as *const u32 };
    let mut w = 0usize;
    while w < 16 {
        unsafe {
            *dst.add(w) = *src.add(w);
        }
        w += 1;
    }
    st.marquee_px = 0;
    st.vfo_slide_q4 = 0;
}

#[inline(never)]
fn vfo_burst_scan(api: &KrxApiTable, st: &mut VfoState, s: usize) {
    let fwd = st.scan_dir == 0;
    let step = step_hz_for(st.step_idx[s]);
    let span = step.saturating_mul(VFO_BURST as u32);
    let cur = st.channels[s].rx_frequency_hz;
    let start = if fwd {
        let f = cur.saturating_add(step);
        if f > MAX_FREQ_HZ { MIN_FREQ_HZ } else { f }
    } else if cur > MIN_FREQ_HZ.saturating_add(span) {
        cur - span
    } else {
        MAX_FREQ_HZ.saturating_sub(span)
    };
    let rssi_ptr = st.io_buf.as_mut_ptr() as *mut i16;
    let req = KrxSweepReq {
        out_rssi: rssi_ptr,
        start_hz: start,
        step_hz: step,
        count: VFO_BURST as u16,
        _pad: 0,
    };
    let got = api
        .call_op(
            Op::RfBulk,
            sub::rf_bulk::SWEEP as usize,
            &req as *const KrxSweepReq as usize,
            0,
        )
        .min(VFO_BURST);
    if got == 0 {
        return;
    }
    let thresh = -124i16 + ((st.channels[s].squelch_level.min(9) as i16) * 6);
    let mut hit = got;
    if fwd {
        let mut i = 0usize;
        while i < got {
            if unsafe { *rssi_ptr.add(i) } >= thresh {
                hit = i;
                break;
            }
            i += 1;
        }
    } else {
        let mut i = got;
        while i > 0 {
            i -= 1;
            if unsafe { *rssi_ptr.add(i) } >= thresh {
                hit = i;
                break;
            }
        }
    }
    let adv = if hit < got { hit } else if fwd { got - 1 } else { 0 };
    let next_f = start.saturating_add((adv as u32).saturating_mul(step)).clamp(MIN_FREQ_HZ, MAX_FREQ_HZ);
    st.channels[s].rx_frequency_hz = next_f;
    st.channels[s].tx_frequency_hz = next_f;
    if hit < got {
        st.scan_dirty &= !SCAN_FLAG_TUNE;
        st.scan_hang = SCAN_CONFIRM_HANG;
        st.dirty_mask = DIRTY_ALL;
        let _ = api.call_op(Op::RfTune, next_f as usize, 0, step as usize);
    } else {
        st.scan_dirty |= SCAN_FLAG_TUNE;
    }
}

#[inline(never)]
fn mem_burst_scan(api: &KrxApiTable, st: &mut VfoState, s: usize) {
    let total = st.ch_total;
    if total == 0 {
        return;
    }
    let up = st.scan_dir == 0;
    let az = st.active_zone[s];
    let zmask = if az > 0 && az <= 16 {
        1u16 << (az - 1)
    } else {
        0xFFFFu16
    };
    let mut idx = st.mem_idx[s];
    let mut cache_base = 0xFFFFu16;
    let mut cache_n = 0u16;
    let mut tries = 0u16;
    let mut checked = 0u8;
    let mut last_idx = 0xFFFFu16;
    let mut last_off = 0usize;
    let t0 = api.ticks_ms();
    let rssi_ptr = unsafe { st.io_buf.as_mut_ptr().add(128) as *mut i16 };

    while tries < total && checked < MEM_BURST_MAX {
        if checked != 0 && api.ticks_ms().wrapping_sub(t0) >= MEM_BUDGET_MS {
            break;
        }
        idx = if up {
            if idx + 1 >= total { 0 } else { idx + 1 }
        } else if idx == 0 {
            total - 1
        } else {
            idx - 1
        };
        if idx < cache_base || idx >= cache_base.saturating_add(cache_n) {
            if last_idx != 0xFFFF {
                copy_rec_to_slot(st, s, last_idx, last_off);
                last_idx = 0xFFFF;
            }
            let base = if up { idx } else { idx.saturating_sub(1) };
            let want = (total - base).min(2);
            let got = api.read_file_at(
                CH_PATH,
                16u32 + ((base as u32) << 6),
                &mut st.io_buf[..(want as usize) << 6],
            );
            cache_base = base;
            cache_n = (got >> 6) as u16;
        }
        if idx >= cache_base && idx < cache_base + cache_n {
            let off = ((idx - cache_base) as usize) << 6;
            let rec = unsafe { &*(st.io_buf.as_ptr().add(off) as *const ChannelRec) };
            let rx = rec.rx_frequency_hz;
            if rx >= MIN_FREQ_HZ
                && rx <= MAX_FREQ_HZ
                && (az == 0 || (rec.zone_mask & zmask) != 0)
                && (rec.flags & CH_FLAG_SKIP) == 0
            {
                let req = KrxSweepReq {
                    out_rssi: rssi_ptr,
                    start_hz: rx,
                    step_hz: 0,
                    count: 1,
                    _pad: 0,
                };
                if api.call_op(
                    Op::RfBulk,
                    sub::rf_bulk::SWEEP as usize,
                    &req as *const KrxSweepReq as usize,
                    0,
                ) == 0
                {
                    break;
                }
                checked += 1;
                let sq = if rec.squelch_level != 0 {
                    rec.squelch_level
                } else {
                    st.channels[s].squelch_level
                }
                .clamp(1, 9);
                let thresh = -130i16 + ((sq as i16) * 6);
                if unsafe { *rssi_ptr } >= thresh {
                    copy_rec_to_slot(st, s, idx, off);
                    st.scan_dirty &= !SCAN_FLAG_TUNE;
                    st.scan_hang = SCAN_CONFIRM_HANG;
                    tune_active(api, st, s);
                    return;
                }
                last_idx = idx;
                last_off = off;
                st.scan_dirty |= SCAN_FLAG_TUNE;
            }
        }
        tries += 1;
    }
    if last_idx != 0xFFFF {
        copy_rec_to_slot(st, s, last_idx, last_off);
    }
}

#[inline(never)]
fn match_dcs23(raw: u32) -> u16 {
    let base = raw & 0x007F_FFFF;
    if base == 0 || base == 0x007F_FFFF {
        return 0;
    }
    let mut inv = 0u8;
    while inv < 2 {
        let mut rot = if inv != 0 { !base & 0x007F_FFFF } else { base };
        let mut b = 0u8;
        while b < 23 {
            if ((rot >> 9) & 7) == 4 {
                let code = (rot & 0x01FF) as u16;
                if code >= 0o023 {
                    let info = (4u32 << 9) | (code as u32);
                    let mut rem = info;
                    let mut j = 0u8;
                    while j < 12 {
                        rem = if (rem & 1) != 0 { (rem >> 1) ^ 0x0C75 } else { rem >> 1 };
                        j += 1;
                    }
                    if (((rem & 0x07FF) << 12) | info) == rot {
                        return SUBAUDIBLE_DCS_FLAG
                            | if inv != 0 { SUBAUDIBLE_DCS_INV_FLAG } else { 0 }
                            | code;
                    }
                }
            }
            rot = ((rot >> 1) | ((rot & 1) << 22)) & 0x007F_FFFF;
            b += 1;
        }
        inv += 1;
    }
    0
}

#[inline(never)]
fn poll_sniff(api: &KrxApiTable, st: &mut VfoState) -> u32 {
    let want = st.sniffing_tone & 1;
    let armed = (st.sniffing_tone >> 7) & 1;
    if want != armed {
        st.sniffing_tone = want | (want << 7);
        st.io_buf[120] = 0;
        if want != 0 {
            let _ = api.call_op(Op::RfTune, sub::rf_tune::SUBAUDIBLE as usize, 1, 0);
        } else {
            push_channel_to_radio(api, st, st.active_slot);
            return 0;
        }
    }
    let dcs_raw = api.prop_get32(prop::RF_SUBDATA_RX);
    let mut det: u16 = if (dcs_raw & 0x8000_0000) != 0 {
        match_dcs23(dcs_raw)
    } else {
        0
    };
    if det == 0 {
        let ct = api.prop_get32(prop::RF_CTCSS_SCAN) as u16;
        if ct >= 655 && ct <= 2560 {
            det = ct;
        }
    }
    if det != 0 {
        let prev = u16::from_le_bytes([st.io_buf[121], st.io_buf[122]]);
        if det.abs_diff(prev) <= 4 {
            if st.io_buf[120] < 2 {
                st.io_buf[120] += 1;
            }
            if st.io_buf[120] >= 2 && det != st.sniffed_ctcss {
                st.sniffed_ctcss = det;
                return 1;
            }
        } else {
            st.io_buf[120] = 1;
            let b = det.to_le_bytes();
            st.io_buf[121] = b[0];
            st.io_buf[122] = b[1];
        }
    }
    0
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 1;
    }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    if cmd as u8 == 1 {
        return poll_sniff(api, st);
    }
    let s = (st.active_slot & 3).min(2) as usize;
    if st.scanning == 0 {
        let flags = st.scan_dirty;
        st.scan_dirty = 0;
        if (flags & SCAN_FLAG_TUNE) != 0 {
            tune_active(api, st, s);
        }
        if (flags & SCAN_FLAG_SB) != 0 {
            queue_blk(st, PAGE_OPS, CMD_OPS_SYNC_SB, 0);
        }
        return 1;
    }
    if (st.scan_dirty & SCAN_FLAG_SB) == 0 {
        st.scan_dirty |= SCAN_FLAG_SB;
        queue_blk(st, PAGE_OPS, CMD_OPS_SYNC_SB, 0);
    }
    if st.radio.squelch_open != 0 {
        st.scan_hang = SCAN_ACTIVE_HANG;
        return 1;
    }
    if st.scan_hang > 0 {
        st.scan_hang -= 1;
        return 1;
    }
    if st.op_modes[s] != 0 {
        mem_burst_scan(api, st, s);
    } else {
        vfo_burst_scan(api, st, s);
    }
    1
}

krx_entry!(entry);
