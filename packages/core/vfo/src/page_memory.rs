//! P1 v2 Block 12 (`PAGE_MEMORY`): Zone-Filtered $O(1)$ Channel Stepping & Shadow-Preserving
//! `VFO <-> MR` Toggle (uses `st.io_buf` for near-zero stack).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry};
use shared::*;

#[inline(never)]
fn probe_ch_total(api: &KrxApiTable) -> (bool, u16) {
    let mut hdr = [0u8; 16];
    if api.read_file_at(CH_PATH, 0, &mut hdr) != 16 || &hdr[0..4] != b"CHAN" {
        return (false, 0);
    }
    let mut cnt = if hdr[4] == 1 {
        u16::from_le_bytes([hdr[10], hdr[11]])
    } else {
        u16::from_le_bytes([hdr[6], hdr[7]])
    };
    let mut probe = [0u8; 4];
    while cnt < 512 && api.read_file_at(CH_PATH, 16u32 + ((cnt as u32) << 6), &mut probe) == 4 {
        cnt += 1;
    }
    (true, cnt)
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
fn step_ch(api: &KrxApiTable, st: &mut VfoState, up: bool) {
    if st.ch_total == 0 {
        st.ch_total = probe_ch_total(api).1;
    }
    if st.ch_total == 0 {
        no_ch(api);
        return;
    }
    let s = (st.active_slot & 3).min(2) as usize;
    let mut idx = st.mem_idx[s];
    let mut tries = 0u16;
    let zmask = if st.active_zone > 0 && st.active_zone <= 16 {
        1u16 << (st.active_zone - 1)
    } else {
        0xFFFFu16
    };
    while tries < st.ch_total {
        idx = if up {
            if idx + 1 >= st.ch_total { 0 } else { idx + 1 }
        } else if idx == 0 {
            st.ch_total - 1
        } else {
            idx - 1
        };
        if read_ch_io(api, st, idx) {
            let rec = unsafe { *(st.io_buf.as_ptr() as *const ChannelRec) };
            if rec.rx_frequency_hz >= MIN_FREQ_HZ
                && rec.rx_frequency_hz <= MAX_FREQ_HZ
                && (rec.zone_mask == 0 || (rec.zone_mask & zmask) != 0)
                && (st.scanning == 0 || (rec.flags & CH_FLAG_SKIP) == 0)
            {
                st.mem_idx[s] = idx;
                st.channels[s] = rec;
                st.marquee_px = 0;
                st.vfo_slide_q4 = if st.rep.steps == 0 && st.anim_speed != 0 && st.cfg.anim_style == ANIM_SLIDE {
                    if up { 3 << 4 } else { -(3 << 4) }
                } else {
                    0
                };
                push_channel_to_radio(api, st, st.active_slot);
                st.dirty_vfo_ticks = 60;
                return;
            }
        }
        tries += 1;
    }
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
            st.channels[s] = unsafe { *(st.io_buf.as_ptr() as *const ChannelRec) };
        }
        st.marquee_px = 0;
    } else {
        st.op_modes[s] = 0;
        if st.shadow_freqs[s] >= MIN_FREQ_HZ {
            st.channels[s].rx_frequency_hz = st.shadow_freqs[s];
            st.channels[s].name = [0; 16];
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
        CMD_STO_STEP_CH => step_ch(api, st, st.op_arg != 0),
        CMD_STO_TOGGLE_VM => return toggle_vm(api, st),
        CMD_STO_SAVE_CH => return chain_page(PAGE_SEED, 1, 0),
        CMD_STO_SEED_CH => {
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
