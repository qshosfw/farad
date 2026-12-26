//! P1 v2 Block 12 (`PAGE_MEMORY`): Exact CPX v1.0 `/user/channels.ch` (`TableFileHeader` 16 B +
//! `64 B` `ChannelRec` + CRC-16/CCITT-FALSE), Zone-Filtered $O(1)$ Stepping & Shadow-Preserving `VFO <-> MR`.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, Op, krx_entry, sub};
use shared::*;

/// Canonical CPX v1.0 CRC-16/CCITT-FALSE (poly `0x1021`, init `0xFFFF`).
#[inline(never)]
fn crc16_ccitt(data: &[u8]) -> u16 {
    let mut crc = 0xFFFFu16;
    let mut i = 0usize;
    while i < data.len() {
        crc ^= (data[i] as u16) << 8;
        let mut b = 0u8;
        while b < 8 {
            crc = if (crc & 0x8000) != 0 { (crc << 1) ^ 0x1021 } else { crc << 1 };
            b += 1;
        }
        i += 1;
    }
    crc
}

#[inline(never)]
fn read_ch(api: &KrxApiTable, idx: u16, dst: &mut ChannelRec) -> bool {
    let raw = unsafe { core::slice::from_raw_parts_mut(dst as *mut ChannelRec as *mut u8, 64) };
    api.read_file_at(CH_PATH, 16u32 + ((idx as u32) << 6), raw) == 64
}

#[inline(never)]
fn step_ch(api: &KrxApiTable, st: &mut VfoState, up: bool) {
    if st.ch_total == 0 {
        api.show_toast(b"No Channels", 900);
        return;
    }
    let s = (st.active_slot & 3).min(2) as usize;
    let mut idx = st.mem_idx[s];
    let mut tries = 0u16;
    let mut rec = st.channels[s];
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
        if read_ch(api, idx, &mut rec)
            && rec.rx_frequency_hz >= MIN_FREQ_HZ
            && rec.rx_frequency_hz <= MAX_FREQ_HZ
            && (rec.zone_mask == 0 || (rec.zone_mask & zmask) != 0)
            && (st.scanning == 0 || (rec.flags & CH_FLAG_SKIP) == 0)
        {
            st.mem_idx[s] = idx;
            st.channels[s] = rec;
            st.marquee_px = 0;
            st.vfo_slide_q4 = if up { 8 << 4 } else { -(8 << 4) };
            push_channel_to_radio(api, st, st.active_slot);
            st.dirty_vfo_ticks = 60;
            return;
        }
        tries += 1;
    }
}

#[inline(never)]
fn toggle_vm(api: &KrxApiTable, st: &mut VfoState) {
    let s = (st.active_slot & 3).min(2) as usize;
    if st.op_modes[s] == 0 {
        if st.ch_total == 0 {
            api.show_toast(b"No Channels", 900);
            return;
        }
        st.shadow_freqs[s] = st.channels[s].rx_frequency_hz;
        st.op_modes[s] = 1;
        let idx = st.mem_idx[s].min(st.ch_total - 1);
        let mut rec = st.channels[s];
        if read_ch(api, idx, &mut rec) {
            st.channels[s] = rec;
        }
    } else {
        st.op_modes[s] = 0;
        if st.shadow_freqs[s] >= MIN_FREQ_HZ {
            st.channels[s].rx_frequency_hz = st.shadow_freqs[s];
            st.channels[s].name = [0; 16];
        }
    }
    st.vfo_slide_q4 = 8 << 4;
    push_channel_to_radio(api, st, st.active_slot);
    st.dirty_vfo_ticks = 60;
}

#[inline(never)]
fn save_ch(api: &KrxApiTable, st: &mut VfoState) {
    let mut hdr = [0u8; 16];
    let has_hdr = api.read_file_at(CH_PATH, 0, &mut hdr) == 16
        && hdr[0] == b'C'
        && hdr[1] == b'H'
        && hdr[2] == b'A'
        && hdr[3] == b'N';
    let mut count = if has_hdr { u16::from_le_bytes([hdr[6], hdr[7]]) } else { 0 };
    if !has_hdr {
        hdr = [b'C', b'H', b'A', b'N', 0, 1, 0, 0, 0, 8, 64, 0, 0, 0, 0, 0];
        let c = crc16_ccitt(&hdr[0..14]).to_le_bytes();
        hdr[14] = c[0];
        hdr[15] = c[1];
        let _ = api.write_file(CH_PATH, &hdr);
        count = 0;
    }
    let mut rec = *active_ch(st);
    rec.uid = count.saturating_add(1);
    if rec.zone_mask == 0 { rec.zone_mask = 1; }
    let raw_mut = unsafe { core::slice::from_raw_parts_mut(&mut rec as *mut ChannelRec as *mut u8, 64) };
    let rcrc = crc16_ccitt(&raw_mut[0..62]).to_le_bytes();
    raw_mut[62] = rcrc[0];
    raw_mut[63] = rcrc[1];
    if api.append_file(CH_PATH, raw_mut) {
        st.ch_total = count.saturating_add(1);
        api.show_toast(b"Channel Saved", 1000);
    } else {
        api.show_toast(b"Save Failed", 1000);
    }
}

#[inline(never)]
fn call_contact(api: &KrxApiTable, st: &mut VfoState) {
    if st.ct_total == 0 {
        api.show_toast(b"No Contacts", 900);
        return;
    }
    let idx = (st.pop_val as u16).min(st.ct_total - 1);
    let mut raw = [0u8; 32];
    if api.read_file_at(CONTACT_PATH, 16u32 + ((idx as u32) << 5), &mut raw) != 32 {
        return;
    }
    // Transmit DTMF ID digits from ContactRecord.id[0..8] if present.
    let mut i = 0usize;
    while i < 8 && raw[i] != 0 {
        let ch = raw[i];
        let code: u8 = match ch {
            b'0'..=b'9' => ch - b'0',
            b'A'..=b'D' => 10 + (ch - b'A'),
            b'*' => 14,
            b'#' => 15,
            _ => 0xFF,
        };
        if code < 16 {
            let _ = api.call_op(Op::RfTune, sub::rf_tune::DTMF as usize, code as usize, 80);
        }
        i += 1;
    }
    let mut n = 0usize;
    while n < 14 && raw[18 + n] != 0 { n += 1; }
    api.show_toast(if n > 0 { &raw[18..18 + n] } else { b"Calling..." }, 1000);
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    match cmd as u8 {
        CMD_STO_STEP_CH => step_ch(api, st, st.op_arg != 0),
        CMD_STO_TOGGLE_VM => toggle_vm(api, st),
        CMD_STO_SAVE_CH => save_ch(api, st),
        CMD_STO_CALL_CT => call_contact(api, st),
        _ => {}
    }
    1
}

krx_entry!(entry);
