//! P1 v2 Block 12 (`PAGE_MEMORY`): Zone-Filtered $O(1)$ Channel Stepping & Shadow-Preserving
//! `VFO <-> MR` Toggle (uses `st.io_buf` for near-zero stack).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, KrxFsReq, Op, krx_entry, sub};
use shared::*;

#[inline(never)]
fn probe_ch_total(api: &KrxApiTable) -> (bool, u16) {
    let mut hdr = [0u8; 16];
    if api.read_file_at(CH_PATH, 0, &mut hdr) != 16 || &hdr[0..4] != b"CHAN" {
        return (false, 0);
    }
    let hcnt = if hdr[4] == 1 {
        u16::from_le_bytes([hdr[10], hdr[11]])
    } else {
        u16::from_le_bytes([hdr[6], hdr[7]])
    };
    let req = KrxFsReq {
        path: CH_PATH.as_ptr(),
        buf: core::ptr::null_mut(),
        offset: 0,
        len: 0,
        path_len: CH_PATH.len() as u8,
        extra: 0,
    };
    let sz = api.call_op(Op::FsMeta, sub::fs_meta::SIZE as usize, &req as *const KrxFsReq as usize, 0);
    let fcnt = if sz >= 16 { ((sz - 16) >> 6).min(2048) as u16 } else { 0 };
    (true, if fcnt > 0 { fcnt } else { hcnt })
}

#[inline(never)]
fn read_ch_io(api: &KrxApiTable, st: &mut VfoState, idx: u16) -> bool {
    api.read_file_at(CH_PATH, 16u32 + ((idx as u32) << 6), &mut st.io_buf[..64]) == 64
}

#[inline(never)]
fn no_ch(api: &KrxApiTable) {
    api.show_toast(b"No Channels", 900);
}

#[inline(never)]
fn apply_mem_io(api: &KrxApiTable, st: &mut VfoState, idx: u16, off: usize, slide_dir: i8) {
    let s = (st.active_slot & 3).min(2) as usize;
    st.mem_idx[s] = idx;
    let dst = &mut st.channels[s] as *mut ChannelRec as *mut u32;
    let src = unsafe { st.io_buf.as_ptr().add(off) as *const u32 };
    let mut w = 0usize;
    while w < 16 {
        unsafe { *dst.add(w) = *src.add(w); }
        w += 1;
    }
    queue_blk(st, PAGE_SCOPE_HUD, 2, s as u8);
    st.marquee_px = 0;
    st.vfo_slide_q4 = if slide_dir != 0 && st.rep.steps == 0 && st.anim_speed != 0 && st.cfg.anim_style == ANIM_SLIDE {
        if slide_dir > 0 { 3 << 4 } else { -(3 << 4) }
    } else {
        0
    };
    push_channel_to_radio(api, st, st.active_slot);
    st.dirty_vfo_ticks = 60;
}

#[inline(never)]
fn step_ch(api: &KrxApiTable, st: &mut VfoState, up: bool) {
    if st.ch_total == 0 {
        st.ch_total = probe_ch_total(api).1;
    }
    if st.ch_total == 0 {
        no_ch(api);
        return;
    }
    let s = (st.active_slot & 3).min(2) as usize;
    let total = st.ch_total;
    let mut idx = st.mem_idx[s];
    let mut tries = 0u16;
    let az = st.active_zone[s];
    if az > 0 && az <= 16 {
        let off = 16u32 + (((az - 1) as u32) << 5) + 14;
        if api.read_file_at(ZONE_PATH, off, &mut st.zone_name) != 12 {
            st.zone_name[0] = 0;
        }
    } else {
        st.zone_name[0] = 0;
    }
    let zmask = if az > 0 && az <= 16 {
        1u16 << (az - 1)
    } else {
        0xFFFFu16
    };
    let mut cache_base = 0xFFFFu16;
    let mut cache_n = 0u16;
    while tries < total {
        idx = if up {
            if idx + 1 >= total { 0 } else { idx + 1 }
        } else if idx == 0 {
            total - 1
        } else {
            idx - 1
        };
        if idx < cache_base || idx >= cache_base.saturating_add(cache_n) {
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
            if rec.rx_frequency_hz >= MIN_FREQ_HZ
                && rec.rx_frequency_hz <= MAX_FREQ_HZ
                && (az == 0 || (rec.zone_mask & zmask) != 0)
                && (st.scanning == 0 || (rec.flags & CH_FLAG_SKIP) == 0)
            {
                apply_mem_io(api, st, idx, off, if up { 1 } else { -1 });
                return;
            }
        }
        tries += 1;
    }
}

#[inline(never)]
fn jump_ch(api: &KrxApiTable, st: &mut VfoState) {
    let mut target = 0u16;
    let mut i = 0usize;
    while i < (st.entry_len as usize).min(4) {
        target = target.saturating_mul(10).saturating_add(st.entry_digits[i] as u16);
        i += 1;
    }
    st.entry_len = 0;
    if st.ch_total == 0 {
        st.ch_total = probe_ch_total(api).1;
    }
    if st.ch_total == 0 {
        no_ch(api);
        return;
    }
    if target == 0 || target > st.ch_total {
        api.show_toast(b"Out of Range", 800);
        return;
    }
    let idx = target - 1;
    if read_ch_io(api, st, idx) {
        let rec = unsafe { &*(st.io_buf.as_ptr() as *const ChannelRec) };
        if rec.rx_frequency_hz >= MIN_FREQ_HZ && rec.rx_frequency_hz <= MAX_FREQ_HZ {
            apply_mem_io(api, st, idx, 0, 0);
            return;
        }
    }
    api.show_toast(b"Empty Channel", 800);
}

#[inline(never)]
fn toggle_vm(api: &KrxApiTable, st: &mut VfoState) -> u32 {
    let s = (st.active_slot & 3).min(2) as usize;
    if st.op_modes[s] == 0 {
        if st.ch_total == 0 {
            let (has, cnt) = probe_ch_total(api);
            if !has {
                return chain_page(PAGE_SEED, 0, 1);
            }
            st.ch_total = cnt;
        }
        if st.ch_total == 0 {
            no_ch(api);
            return 1;
        }
        st.shadow_freqs[s] = st.channels[s].rx_frequency_hz;
        st.op_modes[s] = 1;
        let idx = st.mem_idx[s].min(st.ch_total - 1);
        st.mem_idx[s] = idx;
        if read_ch_io(api, st, idx) {
            apply_mem_io(api, st, idx, 0, 1);
            return 1;
        }
        st.marquee_px = 0;
    } else {
        st.op_modes[s] = 0;
        if st.shadow_freqs[s] >= MIN_FREQ_HZ {
            let f = st.shadow_freqs[s];
            st.channels[s].rx_frequency_hz = f;
            st.channels[s].tx_frequency_hz = f;
            st.channels[s].flags &= !(CH_FLAG_TX_INHIBIT | CH_FLAG_REVERSE | CH_FLAG_TALKAROUND);
            let mut k = 0usize;
            while k < 16 { st.channels[s].name[k] = 0; k += 1; }
        }
    }
    st.vfo_slide_q4 = if st.anim_speed != 0 && st.cfg.anim_style != ANIM_NONE { 3 << 4 } else { 0 };
    push_channel_to_radio(api, st, st.active_slot);
    st.dirty_vfo_ticks = 60;
    1
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    match cmd as u8 {
        CMD_STO_STEP_CH => {
            if (st.op_arg & 0x80) != 0 {
                let s = (st.active_slot & 3).min(2) as usize;
                let nz = (st.op_arg & 0x1F).min(16);
                st.active_zone[s] = nz;
                if nz > 0 {
                    st.op_modes[s] = 1;
                }
                step_ch(api, st, true);
            } else {
                st.scan_hang = 0;
                st.scan_dir = u8::from(st.op_arg == 0);
                step_ch(api, st, st.op_arg != 0);
            }
        }
        CMD_STO_TOGGLE_VM => return toggle_vm(api, st),
        CMD_STO_SAVE_CH => return chain_page(PAGE_SEED, 1, 0),
        CMD_STO_JUMP_CH => jump_ch(api, st),
        CMD_STO_SCAN => {
            if st.radio.squelch_open != 0 {
                st.scan_hang = 48;
            } else if st.scan_hang > 0 {
                st.scan_hang -= 1;
            } else {
                let s = (st.active_slot & 3).min(2) as usize;
                if st.op_modes[s] != 0 {
                    step_ch(api, st, st.scan_dir == 0);
                } else {
                    return chain_page(PAGE_SCOPE_HUD, 1, 0);
                }
            }
        }
        CMD_STO_SEED_CH => {
            queue_blk(st, PAGE_SCOPE_HUD, 2, 3);
            if st.hook_scanned == 0 {
                queue_blk(st, PAGE_OPS, CMD_OPS_DISCOVER, 0);
            }
            if st.ch_total == 0 {
                let (has, cnt) = probe_ch_total(api);
                if !has {
                    return chain_page(PAGE_SEED, 0, 0);
                }
                st.ch_total = cnt;
            }
        }
        _ => {}
    }
    1
}

krx_entry!(entry);
