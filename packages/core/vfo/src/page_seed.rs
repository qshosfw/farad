//! P1 v2 Block 20 (`PAGE_SEED`): First-Boot Starter Channel Provisioner & `save_ch` Writer
//! (`/user/channels.ch`, CPX v1.0 CRC-16/CCITT-FALSE, 0 B resident RAM, < 120 B stack).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry, nth_packed_slice, util::copy_bytes};
use shared::*;

const STARTER_HZ: [u32; 8] = [
    145_500_000, 433_500_000, 446_006_250, 446_018_750,
    446_031_250, 446_043_750, 145_800_000, 162_400_000,
];
// bit 0: wide, bit 1: 2W (else 0.5W), bit 2: TX inhibit, bit 3: 25k step (else 12.5k)
const STARTER_META: [u8; 8] = [0x03, 0x03, 0x00, 0x00, 0x00, 0x00, 0x03, 0x0D];
const STARTER_NAMES: &[u8] =
    b"2M CALL\070CM CALL\0PMR CH1\0PMR CH2\0PMR CH3\0PMR CH4\0ISS RPT\0NOAA WX\0";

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
fn write_hdr(api: &KrxApiTable, st: &mut VfoState, count: u16) -> bool {
    let nc = count.to_le_bytes();
    let hdr = &mut st.io_buf[..16];
    let _ = copy_bytes(hdr, 0, &[b'C', b'H', b'A', b'N', 0, 1, nc[0], nc[1], 0, 8, 64, 0, 0, 0, 0, 0]);
    let hc = crc16_ccitt(&hdr[0..14]).to_le_bytes();
    hdr[14] = hc[0];
    hdr[15] = hc[1];
    api.write_file(CH_PATH, hdr)
}

#[inline(never)]
fn save_ch(api: &KrxApiTable, st: &mut VfoState) {
    let mut hdr = [0u8; 16];
    let has_hdr = api.read_file_at(CH_PATH, 0, &mut hdr) == 16 && &hdr[0..4] == b"CHAN";
    let mut count = if has_hdr { u16::from_le_bytes([hdr[6], hdr[7]]) } else { 0 };
    if !has_hdr {
        let _ = write_hdr(api, st, 0);
        count = 0;
    } else {
        let mut probe = [0u8; 4];
        while count < 512 && api.read_file_at(CH_PATH, 16u32 + ((count as u32) << 6), &mut probe) == 4 {
            count += 1;
        }
    }
    let s = (st.active_slot & 3).min(2) as usize;
    let ch_raw = unsafe {
        core::slice::from_raw_parts(&st.channels[s] as *const ChannelRec as *const u8, 64)
    };
    let _ = copy_bytes(&mut st.io_buf, 0, ch_raw);
    let rec = unsafe { &mut *(st.io_buf.as_mut_ptr() as *mut ChannelRec) };
    let uid = count.saturating_add(1);
    rec.uid = uid;
    if rec.zone_mask == 0 {
        rec.zone_mask = 1;
    }
    let rcrc = crc16_ccitt(&st.io_buf[0..62]).to_le_bytes();
    st.io_buf[62] = rcrc[0];
    st.io_buf[63] = rcrc[1];
    if api.append_file(CH_PATH, &st.io_buf[..64]) {
        st.ch_total = uid;
        api.show_toast(b"Channel Saved", 1000);
    } else {
        api.show_toast(b"Save Failed", 1000);
    }
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    if cmd == 1 {
        save_ch(api, st);
        return 1;
    }
    if !write_hdr(api, st, 8) {
        return 1;
    }
    let mut i = 0usize;
    while i < 8 {
        let mut j = 0usize;
        while j < 64 {
            st.io_buf[j] = 0;
            j += 1;
        }
        let m = unsafe { *STARTER_META.get_unchecked(i) };
        let hz = unsafe { *STARTER_HZ.get_unchecked(i) };
        let rec = unsafe { &mut *(st.io_buf.as_mut_ptr() as *mut ChannelRec) };
        rec.rx_frequency_hz = hz;
        rec.tx_frequency_hz = hz;
        rec.step_hz_x10 = if (m & 8) != 0 { 2500 } else { 1250 };
        rec.bandwidth_50hz = if (m & 1) != 0 { 500 } else { 250 };
        rec.squelch_level = 3;
        rec.zone_mask = 1;
        rec.flags = if (m & 1) != 0 { CH_FLAG_WIDE } else { 0 }
            | if (m & 4) != 0 { CH_FLAG_TX_INHIBIT } else { 0 };
        rec.power_mw = if (m & 2) != 0 { 2000 } else { 500 };
        rec.uid = (i as u16) + 1;
        let _ = copy_bytes(&mut rec.name, 0, nth_packed_slice(STARTER_NAMES, i as u8));
        let rc = crc16_ccitt(&st.io_buf[0..62]).to_le_bytes();
        st.io_buf[62] = rc[0];
        st.io_buf[63] = rc[1];
        if !api.append_file(CH_PATH, &st.io_buf[..64]) {
            break;
        }
        i += 1;
    }
    st.ch_total = i as u16;
    if st.op_arg != 0 {
        return chain_page(PAGE_MEMORY, CMD_STO_TOGGLE_VM, 0);
    }
    1
}

krx_entry!(entry);
