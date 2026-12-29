//! P1 v2 Block 20 (`PAGE_FREQ_CTRL`): Frequency Input Controller with Auto-Dot,
//! Live Step Nudging, and Automatic Channel-Step Rounding.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, key, krx_entry};
use shared::*;

#[inline(never)]
fn has_dot(buf: &[u8; 24], len: u8) -> bool {
    let mut i = 0usize;
    let n = (len as usize).min(8);
    while i < n {
        if buf[i] == b'.' { return true; }
        i += 1;
    }
    false
}

/// Auto-round frequency to the channel's active step (`step_hz_x10 * 10 Hz`),
/// supporting 6.25 kHz (PMR446), 8.33 kHz (Airband), 12.5 kHz, 25 kHz, etc.
#[inline(never)]
fn snap_to_step(api: &KrxApiTable, hz: u32, step_x10: u16) -> u32 {
    if step_x10 <= 100 { return hz; }
    if step_x10 == 833 {
        let mut rem = 0u32;
        let blk = api.udivmod_rem(hz, 25_000, &mut rem);
        let sub = if rem < 4_167 { 0 } else if rem < 12_500 { 8_333 } else if rem < 20_833 { 16_667 } else { 25_000 };
        return blk * 25_000 + sub;
    }
    let step = (step_x10 as u32) * 10;
    api.udivmod(hz + (step >> 1), step) * step
}

#[inline(never)]
fn close_freq(api: &KrxApiTable, st: &mut ChState) {
    let wiz = (st.modal_val & 0x0F) as u8 == VIEW_WIZARD;
    st.modal_len = 0;
    st.view = if wiz { VIEW_WIZARD } else { VIEW_EDIT };
    st.slide_q4 = -12;
    st.exit_swallow = 1;
    api.set_status_title(if wiz { b"New Channel" } else { b"Edit Channel" });
}

#[inline(never)]
fn apply_freq(st: &mut ChState, hz: u32, is_tx: bool) {
    let ch = &mut st.cur;
    if is_tx {
        ch.tx_frequency_hz = hz;
    } else {
        let old_rx = ch.rx_frequency_hz;
        let old_tx = ch.tx_frequency_hz;
        ch.rx_frequency_hz = hz;
        if old_tx == 0 || old_tx == old_rx {
            ch.tx_frequency_hz = hz;
        } else if old_tx > old_rx {
            ch.tx_frequency_hz = hz.saturating_add(old_tx - old_rx).min(1_299_000_000);
        } else {
            ch.tx_frequency_hz = hz.saturating_sub(old_rx - old_tx).max(18_000_000);
        }
    }
    st.edit_dirty = 1;
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    if cmd as u8 == CMD_SUB_ACTION {
        st.modal_val = st.op_arg as u32;
        st.modal_len = 0;
        st.view = VIEW_FREQ;
        st.slide_q4 = 12;
        api.set_status_title(if (st.op_arg & 0x10) != 0 { b"TX Freq" } else { b"RX Freq" });
        return 1;
    }
    let k = st.op_arg & 0x3F;
    if ((st.op_arg >> 6) as u32) != key::STATE_PRESSED { return u32::from(k != key::EXIT); }
    let is_tx = (st.modal_val & 0x10) != 0;
    if k >= key::KEY0 && k <= key::KEY9 {
        let len = st.modal_len as usize;
        if len < 8 {
            st.modal_buf[len] = b'0' + (k - key::KEY0);
            st.modal_len = (len + 1) as u8;
            if st.modal_len == 3 && !has_dot(&st.modal_buf, 3) {
                st.modal_buf[3] = b'.';
                st.modal_len = 4;
            }
        }
        return 1;
    }
    match k {
        key::STAR => {
            let len = st.modal_len as usize;
            if len > 0 && len < 4 && !has_dot(&st.modal_buf, len as u8) {
                st.modal_buf[len] = b'.';
                st.modal_len = (len + 1) as u8;
            }
        }
        key::HASH => st.modal_len = 0,
        key::UP | key::DOWN if st.modal_len == 0 => {
            let step = if st.cur.step_hz_x10 >= 100 { (st.cur.step_hz_x10 as u32) * 10 } else { 12_500 };
            let cur_f = if is_tx && st.cur.tx_frequency_hz != 0 { st.cur.tx_frequency_hz } else { st.cur.rx_frequency_hz };
            let next_f = if nav_step(api, k) < 0 {
                cur_f.saturating_add(step).min(1_299_000_000)
            } else {
                cur_f.saturating_sub(step).max(18_000_000)
            };
            apply_freq(st, next_f, is_tx);
        }
        key::EXIT => {
            if st.modal_len > 0 {
                st.modal_len -= 1;
                if st.modal_len > 0 && st.modal_buf[(st.modal_len - 1) as usize] == b'.' {
                    st.modal_len -= 1;
                }
            } else {
                close_freq(api, st);
            }
        }
        key::MENU => {
            if st.modal_len == 0 { close_freq(api, st); return 1; }
            const MULT: [u32; 4] = [100_000, 10_000, 1_000, 100];
            let (mut mhz, mut frac, mut fi, mut in_f, mut i) = (0u32, 0u32, 0usize, false, 0usize);
            let n = (st.modal_len as usize).min(8);
            while i < n {
                let c = st.modal_buf[i];
                if c == b'.' { in_f = true; }
                else if c >= b'0' && c <= b'9' {
                    let d = (c - b'0') as u32;
                    if !in_f { if mhz < 1000 { mhz = mhz * 10 + d; } }
                    else if fi < 4 { frac += d * MULT[fi]; fi += 1; }
                }
                i += 1;
            }
            let raw_hz = mhz * 1_000_000 + frac;
            if raw_hz >= 18_000_000 && raw_hz <= 1_299_000_000 {
                let hz = snap_to_step(api, raw_hz, st.cur.step_hz_x10);
                apply_freq(st, hz, is_tx);
                close_freq(api, st);
            } else {
                api.show_toast(b"18-1299 MHz", 750);
            }
        }
        _ => {}
    }
    1
}

krx_entry!(entry);
