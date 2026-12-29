//! P1 v2 Block 6 (`PAGE_OPS`): Inline Quick-Scanner, Instant Hardware CTCSS/DCS Sniffer,
//! 1750 Hz Repeater Burst, Live DTMF TX, Idle-Sliced 64-Bin Split-Scope & Status Bar Sync.
//! Uses `st.io_buf` so stack frames stay tiny (< 96 B) and code fits comfortably under 2048 B.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_STATUS_CUSTOM_TITLE, KRX_STATUS_DIVIDER, KRX_STATUS_HAS_SIGNAL, KRX_STATUS_VISIBLE,
    KrxApiTable, KrxStatusBar, KrxSweepReq, Op, hook_id, key, krx_entry, nth_packed_slice, prop,
    scan_hooks_buf, sub, util::copy_bytes,
};
use shared::*;

const SB_TITLES: &[u8] = b"Radio\0DW\0PRI\0ADW\0TW\0";
// Prefix byte controls status bar badge style:
// default = inverted rounded pill, \x01 = outlined/bracketed, \x02 = dithered capsule
const SB_BADGES: &[u8] = b"\0MON\0\x02SCN\0\x02FSK\0\x02THM\0LCK\0\x01PT\0\x01P2\0\x01P3\0F\0";

#[inline(never)]
fn sync_status_bar(api: &KrxApiTable, st: &mut VfoState) {
    let mut i = 0usize;
    while i < core::mem::size_of::<KrxStatusBar>() {
        st.io_buf[i] = 0;
        i += 1;
    }
    let sb = unsafe { &mut *(st.io_buf.as_mut_ptr() as *mut KrxStatusBar) };
    let mon = (st.radio._reserved & 1) != 0;
    let bars = if st.radio.squelch_open != 0 || mon {
        (((st.radio.rssi_dbm as i32 + 125).max(0) >> 4) as u8).clamp(1, 4)
    } else {
        0
    };
    sb.flags = KRX_STATUS_VISIBLE
        | KRX_STATUS_DIVIDER
        | KRX_STATUS_CUSTOM_TITLE
        | if bars > 0 { KRX_STATUS_HAS_SIGNAL } else { 0 };
    sb.signal_level = bars;
    let _ = copy_bytes(&mut sb.title, 0, nth_packed_slice(SB_TITLES, st.cfg.watch_mode.min(4)));
    let pm = api.prop_get(prop::PTT_MODE);
    let bi = if st.f_mod != 0 { 9 }
        else if (st.radio._reserved & 4) != 0 { 4 }
        else if (st.radio._reserved & 2) != 0 { 3 }
        else if api.prop_get(prop::TX_LOCK) != 0 { 5 }
        else if mon { 1 }
        else if st.scanning != 0 { 2 }
        else if pm == 1 || pm == 2 { 6 }
        else if pm == 3 { 7 }
        else if pm == 4 { 8 }
        else { 0 };
    let _ = copy_bytes(&mut sb.badge, 0, nth_packed_slice(SB_BADGES, bi));
    let mut lic = 0usize;
    if st.scanning != 0 {
        sb.left_icons[lic] = kern_sdk::icon::SCAN;
        lic += 1;
    }
    if mon {
        sb.left_icons[lic] = kern_sdk::icon::MONITOR;
        lic += 1;
    }
    sb.left_icon_count = lic as u8;
    api.set_status_bar(sb);
}

#[inline(never)]
fn scope_sweep_slice(api: &KrxApiTable, st: &mut VfoState) -> u32 {
    if st.radio.ptt_active != 0 || st.radio.lock_active != 0 {
        return 0;
    }
    let center = active_ch(st).rx_frequency_hz;
    let step = 12_500u32;
    let base = center.saturating_sub(32 * step);
    let idx = (st.scope_idx & 63) as usize;
    let rssi_ptr = st.io_buf.as_mut_ptr() as *mut i16;
    let req = KrxSweepReq {
        out_rssi: rssi_ptr,
        start_hz: base.saturating_add((idx as u32) * step),
        step_hz: step,
        count: 8,
        _pad: 0,
    };
    let got = api
        .call_op(Op::RfBulk, sub::rf_bulk::SWEEP as usize, &req as *const KrxSweepReq as usize, 0)
        .min(8);
    let mut i = 0usize;
    while i < got {
        let rv = unsafe { *rssi_ptr.add(i) };
        let norm = ((rv as i32 + 127).clamp(0, 85) * 3) as u8;
        st.scope_bins[(idx + i) & 63] = norm;
        i += 1;
    }
    let _ = api.call_op(Op::RfTune, center as usize, 0, step as usize);
    st.scope_idx = (st.scope_idx + 8) & 63;
    1
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    match cmd as u8 {
        CMD_OPS_SNIFF_TONE => {
            let ctcss = api.prop_get32(prop::RF_CTCSS_SCAN) as u16;
            if ctcss >= 600 && ctcss <= 2600 && ctcss != st.sniffed_ctcss {
                st.sniffed_ctcss = ctcss;
                return 1;
            }
            return 0;
        }
        CMD_OPS_BURST => {
            let dur = if st.op_arg != 0 { 500usize } else { 0usize };
            let _ = api.call_op(Op::RfTune, sub::rf_tune::BURST as usize, 0, dur);
        }
        CMD_OPS_DTMF => {
            let k = st.op_arg;
            let code: u8 = if k >= key::KEY0 && k <= key::KEY9 {
                k - key::KEY0
            } else if k == key::STAR {
                14
            } else {
                15
            };
            let _ = api.call_op(Op::RfTune, sub::rf_tune::DTMF as usize, code as usize, 80);
        }
        CMD_OPS_DISCOVER => {
            st.has_slot_plugin = u8::from(SVC_SLOT.available(api));
            if st.hook_scanned == 0 {
                st.hook_count = scan_hooks_buf(
                    api,
                    hook_id(b"vfo.menu"),
                    0,
                    &mut st.hooks,
                    &mut st.io_buf[..64],
                    false,
                )
                .0 as u8;
                st.hook_scanned = 1;
            }
        }
        CMD_OPS_SCOPE_STEP => return scope_sweep_slice(api, st),
        CMD_OPS_SYNC_SB => sync_status_bar(api, st),
        _ => {}
    }
    1
}

krx_entry!(entry);
