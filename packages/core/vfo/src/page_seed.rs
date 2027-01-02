//! P1 v2 Block 20 (`PAGE_SEED`): First-Boot 132-Channel / 7-Zone Provisioner (`PMR446`,
//! `LPD433`, `FRS/GMRS`, `Amateur`, `Weather`, `Marine`, `Airband`) & `save_ch` Writer
//! (`/user/channels.ch` + `/user/zones.zn`, CPX v1.0 CRC-16/CCITT-FALSE, 0 B resident RAM).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, KrxFsReq, Op, div_rem_10, krx_entry, nth_packed_slice, sub, util::copy_bytes};
use shared::*;

const ZONE_PATH: &[u8] = b"/user/zones.zn";
const ZONE_NAMES: &[u8] = b"PMR446\0LPD433\0FRS/GMRS\0Amateur\0Weather\0Marine\0Airband\0";
const BAND_PFX: &[u8] = b"PMR \0LPD \0FRS \0NOAA WX\0";

// Packed meta bits: [2:0]=zbit, [3]=AM, [5:4]=step(0=12.5k,1=25k,2=8.33k), [6]=WIDE, [7]=TX_INH, [8]=2W, [9]=FAV
const M_WIDE: u16 = 1 << 6;
const M_RXONLY: u16 = 1 << 7;
const M_2W: u16 = 1 << 8;
const M_FAV: u16 = 1 << 9;
const M_25K: u16 = 1 << 4;
const M_833: u16 = 2 << 4;
const M_AM: u16 = 1 << 3;

#[repr(C)]
struct BandSpec {
    base_hz: u32,
    step_hz: u16,
    meta: u16,
    count: u8,
    pfx_idx: u8,
    num0: u8,
    _pad: u8,
}

const BANDS: [BandSpec; 6] = [
    BandSpec { base_hz: 446_006_250, step_hz: 12_500, meta: 0, count: 16, pfx_idx: 0, num0: 1, _pad: 0 },
    BandSpec { base_hz: 433_075_000, step_hz: 25_000, meta: 1 | M_25K, count: 69, pfx_idx: 1, num0: 1, _pad: 0 },
    BandSpec { base_hz: 462_562_500, step_hz: 25_000, meta: 2 | M_2W, count: 7, pfx_idx: 2, num0: 1, _pad: 0 },
    BandSpec { base_hz: 467_562_500, step_hz: 25_000, meta: 2, count: 7, pfx_idx: 2, num0: 8, _pad: 0 },
    BandSpec { base_hz: 462_550_000, step_hz: 25_000, meta: 2 | M_2W, count: 8, pfx_idx: 2, num0: 15, _pad: 0 },
    BandSpec { base_hz: 162_400_000, step_hz: 25_000, meta: 4 | M_25K | M_WIDE | M_RXONLY, count: 7, pfx_idx: 3, num0: 1, _pad: 0 },
];

// Curated Amateur (8), Marine (6), Airband (4) = 18 channels
const SPECIAL_HZ: [u32; 18] = [
    145_500_000, 146_520_000, 144_800_000, 433_500_000,
    446_000_000, 145_800_000, 145_825_000,  51_500_000,
    156_800_000, 156_450_000, 156_300_000, 156_650_000, 156_425_000, 156_625_000,
    121_500_000, 122_200_000, 122_800_000, 123_000_000,
];
const SPECIAL_NAMES: &[u8] =
    b"2m Call\02m Simplex\02m APRS\070cm Call\070cm Simplex\0ISS Voice\0ISS APRS\06m Call\0\
Marine 16\0Marine 09\0Marine 06\0Marine 13\0Marine 68\0Marine 72\0\
Air Guard\0Air FSS\0Air CTAF\0Air Unicom\0";

#[inline(never)]
fn crc16(data: &[u8]) -> u16 {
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
fn zero(b: &mut [u8]) {
    let mut i = 0usize;
    while i < b.len() {
        b[i] = 0;
        i += 1;
    }
}

#[inline(never)]
fn cpy(dst: &mut [u8], off: usize, src: &[u8]) -> usize {
    copy_bytes(dst, off, src)
}

// mode: bit 0 = ZONE_PATH (else CH_PATH); bits 2..1 = 0:READ, 1:WRITE, 2:APPEND, 3:SIZE
#[inline(never)]
fn fs_io(api: &KrxApiTable, mode: u8, buf: *mut u8, len: usize) -> usize {
    let path: &[u8] = if (mode & 1) != 0 { ZONE_PATH } else { CH_PATH };
    let m = mode >> 1;
    let op = if m == 0 { Op::FsRead } else if m == 3 { Op::FsMeta } else { Op::FsWrite };
    let sub_op = if m == 2 { sub::fs_write::APPEND } else { 0 };
    let req = KrxFsReq {
        path: path.as_ptr(),
        path_len: path.len() as u8,
        extra: 0,
        len: len as u16,
        buf,
        offset: 0,
    };
    api.call_op(op, sub_op as usize, &req as *const KrxFsReq as usize, 0)
}

#[inline(never)]
fn write_hdr(api: &KrxApiTable, st: &mut VfoState, is_zone: bool, cnt: u16) -> bool {
    let nc = cnt.to_le_bytes();
    let hdr = &mut st.io_buf[..16];
    let _ = cpy(hdr, 0, if is_zone { b"ZONE" } else { b"CHAN" });
    let _ = cpy(hdr, 4, &[1, if is_zone { 5 } else { 6 }, 0, 0, nc[0], nc[1], nc[0], nc[1]]);
    let hc = api.crc32(&hdr[0..12]).to_le_bytes();
    let _ = cpy(hdr, 12, &hc);
    fs_io(api, u8::from(is_zone) | 2, hdr.as_mut_ptr(), 16) == 0
}

#[inline(never)]
fn emit(api: &KrxApiTable, st: &mut VfoState, hz: u32, meta: u16) {
    let mut bcnt = st.io_buf[132];
    let uid = u16::from_le_bytes([st.io_buf[134], st.io_buf[135]]).wrapping_add(1);
    let ub = uid.to_le_bytes();
    st.io_buf[134] = ub[0];
    st.io_buf[135] = ub[1];

    let b = bcnt & 1;
    let off = (b as usize) << 6;
    zero(&mut st.io_buf[off..off + 64]);
    let rec = unsafe { &mut *(st.io_buf.as_mut_ptr().add(off) as *mut ChannelRec) };
    rec.rx_frequency_hz = hz;
    rec.tx_frequency_hz = hz;
    let st_id = (meta >> 4) & 3;
    rec.step_hz_x10 = if st_id == 1 { 2500 } else if st_id == 2 { 833 } else { 1250 };
    rec.bandwidth_50hz = if (meta & M_WIDE) != 0 { 500 } else { 250 };
    rec.modulation = u8::from((meta & M_AM) != 0);
    rec.squelch_level = 3;
    rec.zone_mask = 1u16 << (meta & 7);
    rec.flags = if (meta & M_WIDE) != 0 { CH_FLAG_WIDE } else { 0 }
        | if (meta & M_RXONLY) != 0 { CH_FLAG_TX_INHIBIT } else { 0 }
        | if (meta & M_FAV) != 0 { CH_FLAG_FAVORITE } else { 0 };
    rec.power_mw = if (meta & M_2W) != 0 { 2000 } else { 500 };
    rec.uid = uid;
    let mut k = 0usize;
    while k < 12 {
        rec.name[k] = st.io_buf[136 + k];
        k += 1;
    }
    let rc = crc16(&st.io_buf[off..off + 62]).to_le_bytes();
    st.io_buf[off + 62] = rc[0];
    st.io_buf[off + 63] = rc[1];
    bcnt += 1;
    if bcnt >= 2 {
        bcnt = 0;
        let _ = fs_io(api, 4, st.io_buf.as_mut_ptr(), 128);
    }
    st.io_buf[132] = bcnt;
}

#[inline(never)]
fn seed_all(api: &KrxApiTable, st: &mut VfoState) {
    if write_hdr(api, st, true, 7) {
        let mut zi = 0u8;
        while zi < 7 {
            zero(&mut st.io_buf[..32]);
            st.io_buf[0] = zi + 1;
            let _ = cpy(&mut st.io_buf[14..26], 0, nth_packed_slice(ZONE_NAMES, zi));
            let c = crc16(&st.io_buf[..30]).to_le_bytes();
            st.io_buf[30] = c[0];
            st.io_buf[31] = c[1];
            let _ = fs_io(api, 5, st.io_buf.as_mut_ptr(), 32);
            zi += 1;
        }
    }

    if !write_hdr(api, st, false, 132) {
        return;
    }
    zero(&mut st.io_buf[132..148]);

    let mut bi = 0usize;
    while bi < BANDS.len() {
        let bs = &BANDS[bi];
        let pfx = nth_packed_slice(BAND_PFX, bs.pfx_idx);
        let mut i = 0u8;
        while i < bs.count {
            zero(&mut st.io_buf[136..148]);
            let p = cpy(&mut st.io_buf, 136, pfx).min(146);
            let mut n = bs.num0 + i;
            if bs.pfx_idx == 3 {
                st.io_buf[p] = b'0' + n;
            } else {
                let (d1, d0) = div_rem_10(n);
                st.io_buf[p] = b'0' + d1;
                st.io_buf[p + 1] = b'0' + d0;
            }
            emit(api, st, bs.base_hz + (i as u32) * (bs.step_hz as u32), bs.meta);
            i += 1;
        }
        bi += 1;
    }

    let mut i = 0u8;
    while i < 18 {
        zero(&mut st.io_buf[136..148]);
        let _ = cpy(&mut st.io_buf[136..148], 0, nth_packed_slice(SPECIAL_NAMES, i));
        let m = if i < 8 {
            3 | M_WIDE | M_2W | if i == 0 || i == 3 { M_FAV } else { 0 }
        } else if i < 14 {
            5 | M_25K | M_WIDE | M_RXONLY
        } else {
            6 | M_AM | M_833 | M_RXONLY
        };
        emit(api, st, unsafe { *SPECIAL_HZ.get_unchecked(i as usize) }, m);
        i += 1;
    }
    if st.io_buf[132] != 0 {
        let _ = fs_io(api, 4, st.io_buf.as_mut_ptr(), 64);
    }
    st.ch_total = u16::from_le_bytes([st.io_buf[134], st.io_buf[135]]);
}

#[inline(never)]
fn save_ch(api: &KrxApiTable, st: &mut VfoState) {
    let has_hdr = fs_io(api, 0, st.io_buf.as_mut_ptr(), 16) == 16 && &st.io_buf[0..4] == b"CHAN";
    let count = if has_hdr {
        let sz = fs_io(api, 6, core::ptr::null_mut(), 0);
        let fcnt = if sz >= 16 { ((sz - 16) >> 6).min(2048) as u16 } else { 0 };
        fcnt.max(st.ch_total)
    } else {
        let _ = write_hdr(api, st, false, 0);
        0
    };
    let s = (st.active_slot & 3).min(2) as usize;
    let ch_raw = unsafe {
        core::slice::from_raw_parts(&st.channels[s] as *const ChannelRec as *const u8, 64)
    };
    let _ = cpy(&mut st.io_buf, 0, ch_raw);
    let rec = unsafe { &mut *(st.io_buf.as_mut_ptr() as *mut ChannelRec) };
    if rec.tx_frequency_hz < MIN_FREQ_HZ {
        rec.tx_frequency_hz = rec.rx_frequency_hz;
    }
    let uid = count.saturating_add(1);
    rec.uid = uid;
    if rec.zone_mask == 0 {
        rec.zone_mask = 1;
    }
    let rcrc = crc16(&st.io_buf[0..62]).to_le_bytes();
    st.io_buf[62] = rcrc[0];
    st.io_buf[63] = rcrc[1];
    let ok = fs_io(api, 4, st.io_buf.as_mut_ptr(), 64) == 0;
    if ok {
        st.ch_total = uid;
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
        let prev = st.ch_total;
        save_ch(api, st);
        if st.ch_total > prev {
            return chain_page(PAGE_SCOPE_HUD, 3, 0);
        }
        return 1;
    }
    seed_all(api, st);
    if st.op_arg != 0 {
        return chain_page(PAGE_MEMORY, CMD_STO_TOGGLE_VM, 0);
    }
    1
}

krx_entry!(entry);
