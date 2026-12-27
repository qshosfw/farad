//! Block 19: `/user/channels.ch` CPX v1.0 Channel-Scan & Saved-Channel Overlay Cache.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry};
use shared::*;

#[inline(always)]
fn u32_le(b: &[u8], off: usize) -> u32 {
    unsafe { core::ptr::read_unaligned(b.as_ptr().add(off) as *const u32) }
}

#[inline(always)]
fn u16_le(b: &[u8], off: usize) -> u16 {
    unsafe { core::ptr::read_unaligned(b.as_ptr().add(off) as *const u16) }
}

#[inline(always)]
fn set_mask_bit(mask: &mut u64, bit: usize) {
    let p = (mask as *mut u64) as *mut u32;
    let b = bit & 63;
    unsafe { *p.add(b >> 5) |= 1u32 << (b & 31) };
}

#[inline(always)]
fn has_mask_bit(mask: &u64, bit: usize) -> bool {
    let p = (mask as *const u64) as *const u32;
    let b = bit & 63;
    ((unsafe { *p.add(b >> 5) } >> (b & 31)) & 1) != 0
}

#[inline(never)]
fn sync_channels(api: &KrxApiTable, st: &mut State, names_only: bool) {
    st.cur_ch_name = [0; 10];
    if !names_only {
        st.ch_mask = 0;
        st.ch_count = 0;
    }
    let mem_mode = st.cfg.scan_mode == SCAN_MEM;
    if names_only && !mem_mode && !has_mask_bit(&st.ch_mask, st.cur_bin as usize) {
        return;
    }

    let mut buf = [0u8; 64];
    if api.read_file_at(CH_PATH, 0, &mut buf[..16]) != 16
        || buf[0] != b'C'
        || buf[1] != b'H'
        || buf[2] != b'A'
        || buf[3] != b'N'
    {
        return;
    }
    let total = (u16_le(&buf, 6) as usize).min(128);
    let sp = span_hz(st);
    let lo = start_hz(st);
    let hi = lo.saturating_add(sp);
    let step = (sp >> 6).max(1);
    let cur = st.cur_bin as usize;

    let mut cnt = 0usize;
    let mut i = 0usize;
    while i < total {
        if api.read_file_at(CH_PATH, (16 + (i << 6)) as u32, &mut buf) == 64 {
            let rx = u32_le(&buf, 0);
            let fl = u16_le(&buf, 20);
            if rx >= 18_000_000 && (fl & 2) == 0 {
                if mem_mode {
                    if cnt < NUM_BINS {
                        if !names_only {
                            unsafe { st.aux.mem_freqs[cnt] = rx };
                        }
                        if cnt == cur {
                            let _ = copy_bytes(&mut st.cur_ch_name, 0, &buf[38..48]);
                            if names_only {
                                return;
                            }
                        }
                        cnt += 1;
                    }
                } else if rx >= lo && rx <= hi {
                    let bin = (api.udivmod(rx - lo, step) as usize).min(NUM_BINS - 1);
                    if !names_only {
                        set_mask_bit(&mut st.ch_mask, bin);
                    }
                    if bin == cur && st.cur_ch_name[0] == 0 {
                        let _ = copy_bytes(&mut st.cur_ch_name, 0, &buf[38..48]);
                        if names_only {
                            return;
                        }
                    }
                }
            }
        }
        i += 1;
    }
    if mem_mode && !names_only {
        st.ch_count = cnt as u8;
        if cnt > 0 && (st.cur_bin as usize) >= cnt {
            st.cur_bin = (cnt - 1) as u8;
        }
        let mut z = cnt;
        while z < NUM_BINS {
            let zb = z & 63;
            st.raw[zb] = 0;
            st.smooth_q4[zb] = 0;
            st.peak[zb] = 0;
            z += 1;
        }
    }
}

fn block_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    sync_channels(api, st, (cmd & 0xFF) == CMD_BAND_CUR);
    0
}

krx_entry!(block_entry);
