//! P1 v2 Block 2 (`PAGE_STORE`): Append VFO Channel, Zone CRUD, Curated Band Preset Seeder,
//! Save VFO as Band Preset, and Promote Scan Hit -> Channel.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, KrxFsReq, Op, krx_entry, sub};
use shared::*;

const FACTORY_BANDS: [(u32, u32, u16, u8, [u8; 8]); 10] = [
    (118_000_000, 136_975_000, 833, 1, *b"AIR BAND"),
    (144_000_000, 148_000_000, 1250, 0, *b"2M HAM  "),
    (145_800_000, 146_000_000, 1250, 0, *b"SAT/ISS "),
    (156_000_000, 163_000_000, 2500, 0, *b"MARINE  "),
    (162_400_000, 162_550_000, 2500, 0, *b"NOAA WX "),
    (400_000_000, 406_000_000, 1250, 0, *b"SONDE   "),
    (430_000_000, 440_000_000, 1250, 0, *b"70CM HAM"),
    (433_075_000, 434_775_000, 2500, 0, *b"LPD 433 "),
    (446_000_000, 446_200_000, 1250, 0, *b"PMR 446 "),
    (462_550_000, 467_725_000, 1250, 0, *b"GMRS/FRS"),
];

#[inline(never)]
fn zero(buf: &mut [u8]) {
    let mut i = 0usize;
    while i < buf.len() { buf[i] = 0; i += 1; }
}

#[inline(never)]
fn write_hdr(api: &KrxApiTable, path: &[u8], ident: [u8; 4], shift: u8, count: u16) -> bool {
    let nc = count.to_le_bytes();
    let mut hdr = [ident[0], ident[1], ident[2], ident[3], 1, shift, 0, 0, nc[0], nc[1], nc[0], nc[1], 0, 0, 0, 0];
    let c = api.crc32(&hdr[0..12]).to_le_bytes();
    hdr[12] = c[0]; hdr[13] = c[1]; hdr[14] = c[2]; hdr[15] = c[3];
    api.write_file(path, &hdr)
}

#[inline(never)]
fn append_ch(api: &KrxApiTable, st: &mut ChState, rec_ptr: *mut ChannelRec, msg: &[u8]) {
    let mut hdr = [0u8; 16];
    if !(api.read_file_at(CH_PATH, 0, &mut hdr) == 16 && &hdr[0..4] == b"CHAN") {
        let _ = write_hdr(api, CH_PATH, *b"CHAN", 6, 0);
        st.ch_total = 0;
    }
    let rec = unsafe { &mut *rec_ptr };
    rec.uid = st.ch_total.saturating_add(1);
    if rec.zone_mask == 0 { rec.zone_mask = 1; }
    let raw = unsafe { core::slice::from_raw_parts_mut(rec_ptr as *mut u8, 64) };
    let rc = crc16_ccitt(&raw[0..62]).to_le_bytes();
    raw[62] = rc[0]; raw[63] = rc[1];
    if api.append_file(CH_PATH, raw) {
        st.ch_total = st.ch_total.saturating_add(1);
        st.sel = st.ch_total.saturating_sub(1);
        st.top = st.sel.saturating_sub(2);
        queue_blk(st, PAGE_IO, CMD_IO_SCAN, 0);
        api.show_toast(msg, 800);
    } else {
        api.show_toast(b"Save Failed", 800);
    }
}

#[inline(never)]
fn seed_bands(api: &KrxApiTable, st: &mut ChState) {
    if !write_hdr(api, RNG_PATH, *b"RFSC", 5, FACTORY_BANDS.len() as u16) { return; }
    let mut i = 0usize;
    while i < FACTORY_BANDS.len() {
        let b = &FACTORY_BANDS[i];
        let mut r_u: core::mem::MaybeUninit<RangeRec> = core::mem::MaybeUninit::uninit();
        let raw = unsafe { core::slice::from_raw_parts_mut(r_u.as_mut_ptr() as *mut u8, 32) };
        zero(raw);
        let r = unsafe { &mut *r_u.as_mut_ptr() };
        r.start_freq_hz = b.0;
        r.end_freq_hz = b.1;
        r.step_x10 = b.2;
        r.modulation = b.3;
        let mut j = 0usize;
        while j < 8 { r.name[j] = b.4[j]; j += 1; }
        let c = crc16_ccitt(&raw[0..30]).to_le_bytes();
        raw[30] = c[0]; raw[31] = c[1];
        let _ = api.append_file(RNG_PATH, raw);
        i += 1;
    }
    st.band_count = FACTORY_BANDS.len() as u8;
}

#[inline(never)]
fn save_zones(api: &KrxApiTable, st: &mut ChState, add: bool) {
    let z_idx = if add { st.zone_count } else { st.zone_sel.saturating_sub(FILTER_ZONE_BASE) };
    if (add && st.zone_count >= 16) || (!add && z_idx >= st.zone_count) { return; }
    let mut i = 0usize;
    while i < 12 {
        st.zone_names[z_idx as usize][i] = if i < st.modal_len as usize { st.modal_buf[i] } else { 0 };
        i += 1;
    }
    let new_cnt = if add { st.zone_count + 1 } else { st.zone_count };
    if !write_hdr(api, ZONE_TMP_PATH, *b"ZONE", 5, new_cnt as u16) { return; }
    let mut zi = 0u8;
    while zi < new_cnt {
        let mut zbuf = [0u8; 32];
        zbuf[0] = zi + 1;
        let mut j = 0usize;
        while j < 12 { zbuf[14 + j] = st.zone_names[zi as usize][j]; j += 1; }
        let c = crc16_ccitt(&zbuf[0..30]).to_le_bytes();
        zbuf[30] = c[0]; zbuf[31] = c[1];
        if !api.append_file(ZONE_TMP_PATH, &zbuf) { return; }
        zi += 1;
    }
    let req = KrxFsReq {
        path: ZONE_TMP_PATH.as_ptr(),
        path_len: ZONE_TMP_PATH.len() as u8,
        extra: 0,
        len: ZONE_PATH.len() as u16,
        buf: ZONE_PATH.as_ptr() as *mut u8,
        offset: 0,
    };
    if api.call_op(Op::FsMeta, sub::fs_meta::RENAME as usize, &req as *const KrxFsReq as usize, 0) == 0 {
        st.zone_count = new_cnt;
        api.show_toast(if add { b"Zone Added" } else { b"Zone Renamed" }, 750);
    }
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    match cmd as u8 {
        CMD_STO_ADD_VFO => {
            let mut rec_u: core::mem::MaybeUninit<ChannelRec> = core::mem::MaybeUninit::uninit();
            zero(unsafe { core::slice::from_raw_parts_mut(rec_u.as_mut_ptr() as *mut u8, 64) });
            let rec = unsafe { &mut *rec_u.as_mut_ptr() };
            let _ = api.call_op(Op::RfVfo, sub::rf_vfo::GET_CHANNEL as usize, 0, rec as *mut ChannelRec as usize);
            if rec.rx_frequency_hz < 18_000_000 { rec.rx_frequency_hz = 145_500_000; rec.tx_frequency_hz = 145_500_000; }
            st.filter = FILTER_ALL;
            append_ch(api, st, rec, b"Saved to Channels");
        }
        CMD_STO_ADD_ZONE => save_zones(api, st, true),
        CMD_STO_RENAME_ZONE => save_zones(api, st, false),
        CMD_STO_SEED_BANDS => seed_bands(api, st),
        CMD_STO_ADD_BAND_VFO => {
            let mut ch_u: core::mem::MaybeUninit<ChannelRec> = core::mem::MaybeUninit::uninit();
            zero(unsafe { core::slice::from_raw_parts_mut(ch_u.as_mut_ptr() as *mut u8, 64) });
            let ch = unsafe { &mut *ch_u.as_mut_ptr() };
            let _ = api.call_op(Op::RfVfo, sub::rf_vfo::GET_CHANNEL as usize, 0, ch as *mut ChannelRec as usize);
            if ch.rx_frequency_hz < 18_000_000 { ch.rx_frequency_hz = 145_500_000; }
            let mut r_u: core::mem::MaybeUninit<RangeRec> = core::mem::MaybeUninit::uninit();
            let raw = unsafe { core::slice::from_raw_parts_mut(r_u.as_mut_ptr() as *mut u8, 32) };
            zero(raw);
            let r = unsafe { &mut *r_u.as_mut_ptr() };
            r.start_freq_hz = ch.rx_frequency_hz.saturating_sub(1_000_000);
            r.end_freq_hz = ch.rx_frequency_hz.saturating_add(1_000_000);
            r.step_x10 = ch.step_hz_x10;
            r.modulation = ch.modulation;
            r.name[0] = b'U'; r.name[1] = b'S'; r.name[2] = b'E'; r.name[3] = b'R';
            let c = crc16_ccitt(&raw[0..30]).to_le_bytes();
            raw[30] = c[0]; raw[31] = c[1];
            if api.append_file(RNG_PATH, raw) {
                api.show_toast(b"Band Saved", 750);
            }
        }
        CMD_STO_PROMOTE_HIT => {
            let mut h_u: core::mem::MaybeUninit<HitRec> = core::mem::MaybeUninit::uninit();
            let hraw = unsafe { core::slice::from_raw_parts_mut(h_u.as_mut_ptr() as *mut u8, 32) };
            if api.read_file_at(HIT_PATH, 16u32 + ((st.op_arg as u32) << 5), hraw) == 32 {
                let h = unsafe { &*h_u.as_ptr() };
                let mut rec_u: core::mem::MaybeUninit<ChannelRec> = core::mem::MaybeUninit::uninit();
                zero(unsafe { core::slice::from_raw_parts_mut(rec_u.as_mut_ptr() as *mut u8, 64) });
                let rec = unsafe { &mut *rec_u.as_mut_ptr() };
                rec.rx_frequency_hz = h.freq_hz;
                rec.tx_frequency_hz = h.freq_hz;
                rec.modulation = h.modulation;
                rec.rx_subaudible = h.subaudible;
                rec.power_mw = 2000;
                append_ch(api, st, rec, b"Hit -> Channel");
            }
        }
        CMD_STO_COMMIT_WIZ => {
            st.filter = FILTER_ALL;
            st.search_len = 0;
            let p = &mut st.cur as *mut ChannelRec;
            append_ch(api, st, p, b"Channel Created");
        }
        _ => {}
    }
    1
}

krx_entry!(entry);
