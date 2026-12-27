//! `gnss.dmn` — Platform-Agnostic Resident GNSS Service (`SVC_GNSS`, 0 B Internal Flash).
//!
//! Runs in Zone A (`< 4 KiB` total footprint) from external SPI NOR Flash and publishes
//! [`SVC_GNSS`] (`0x474E`) on the unified `ServiceRegistry` so any `.krx` app (APRS, Foxhunt,
//! VFO overlay, Clock/RTC, Diagnostics) reads live 32 B [`KrxGnssFix`] and 16 B
//! [`KrxGnssSatSummary`] records with zero kernel Flash overhead.
#![no_std]
#![no_main]

use kern_sdk::util::subslice;
use kern_sdk::{
    GNSS_CONST_BEIDOU, GNSS_CONST_GLONASS, GNSS_CONST_GPS, GNSS_CONST_QZSS, GNSS_CONST_SBAS,
    GNSS_OP_COLD_START, GNSS_OP_GET_FIX, GNSS_OP_GET_INFO, GNSS_OP_GET_LAST_LINE, GNSS_OP_GET_SATS,
    GNSS_OP_GET_SKY, GNSS_OP_SEND_RAW, GNSS_OP_SET_CONSTELLATION, GNSS_OP_SET_RATE, KRX_EV_TICK,
    KRX_OP_EVENT, KRX_OP_EXIT, KRX_OP_START, KRX_SYS_INFO_FLAG_HAS_GNSS, KrxApiTable, KrxEvent,
    KrxGnssFix, KrxGnssSat, KrxGnssSatSummary, KrxSysInfo, Op, SVC_GNSS, ext_port, krx_entry, prop,
    sub,
};

const LINE_CAP: usize = 96;
const INFO_CAP: usize = 64;
const SKY_CAP: usize = 12;

#[repr(C)]
struct GnssDaemon {
    active: u8,
    in_sentence: u8,
    line_len: u8,
    info_len: u8,
    sky_cnt: u8,
    _pad: [u8; 3],
    last_rtc_sync_s: u32,
    line_seq: u32,
    fix: KrxGnssFix,
    sats: KrxGnssSatSummary,
    sky: [KrxGnssSat; SKY_CAP],
    line: [u8; LINE_CAP],
    last_line: [u8; INFO_CAP],
    info: [u8; INFO_CAP],
}

static mut ST: GnssDaemon = unsafe { core::mem::zeroed() };

#[inline(always)]
fn st() -> &'static mut GnssDaemon {
    unsafe { &mut *core::ptr::addr_of_mut!(ST) }
}

#[inline(always)]
fn at(s: &[u8], i: usize) -> u8 {
    if i < s.len() {
        unsafe { *s.get_unchecked(i) }
    } else {
        0
    }
}

#[inline(always)]
fn udiv(api: &KrxApiTable, n: u32, d: u32) -> u32 {
    api.call_op(Op::SysDiv, n as usize, d as usize, 0) as u32
}

/// Frame `"PCAS..."` as `"$<body>*XX\r\n"` and transmit over `USART1`.
#[inline(never)]
fn send_nmea(api: &KrxApiTable, body: &[u8]) {
    let mut out_raw = core::mem::MaybeUninit::<[u8; 32]>::uninit();
    let out = out_raw.as_mut_ptr() as *mut u8;
    let n = body.len().min(25);
    let mut sum = 0u8;
    unsafe { *out = b'$' };
    let mut i = 0;
    while i < n {
        let c = at(body, i);
        sum ^= c;
        unsafe { *out.add(i + 1) = c };
        i += 1;
    }
    let hex = |v: u8| if v < 10 { b'0' + v } else { b'A' + v - 10 };
    unsafe {
        *out.add(n + 1) = b'*';
        *out.add(n + 2) = hex(sum >> 4);
        *out.add(n + 3) = hex(sum & 15);
        *out.add(n + 4) = b'\r';
        *out.add(n + 5) = b'\n';
    }
    let _ = api.call_op(
        Op::IoSerial,
        sub::io_serial::WRITE as usize,
        out as usize,
        n + 6,
    );
}

#[inline(never)]
fn parse_num(s: &[u8], scale: u8, max_int: u8) -> (u32, bool) {
    if s.is_empty() {
        return (0, false);
    }
    let mut v = 0u32;
    let mut id = 0u8;
    let mut fd = 0u8;
    let mut dot = false;
    let mut i = 0;
    while i < s.len() {
        let c = at(s, i);
        if c == b'.' {
            if scale == 0 {
                break;
            }
            dot = true;
        } else if c >= b'0' && c <= b'9' {
            if !dot {
                if id < max_int {
                    v = v.wrapping_mul(10).wrapping_add((c - b'0') as u32);
                    id += 1;
                }
            } else if fd < scale {
                v = v.wrapping_mul(10).wrapping_add((c - b'0') as u32);
                fd += 1;
            }
        } else {
            return (0, false);
        }
        i += 1;
    }
    while fd < scale {
        v = v.wrapping_mul(10);
        fd += 1;
    }
    (v, id > 0 || fd > 0)
}

#[inline(never)]
fn parse_coord(api: &KrxApiTable, coord: &[u8], hemi: u8) -> (i32, bool) {
    let mut dot = 0usize;
    while dot < coord.len() && at(coord, dot) != b'.' {
        dot += 1;
    }
    if dot < 4 || dot >= coord.len() {
        return (0, false);
    }
    let neg = match hemi {
        b'N' | b'E' => false,
        b'S' | b'W' => true,
        _ => return (0, false),
    };
    let (deg, ok_d) = parse_num(subslice(coord, 0, dot - 2), 0, 3);
    let (min_e5, ok_m) = parse_num(subslice(coord, dot - 2, coord.len()), 5, 2);
    if !ok_d || !ok_m || min_e5 >= 6_000_000 {
        return (0, false);
    }
    let total = deg * 10_000_000 + udiv(api, min_e5 * 10, 6);
    (if neg { -(total as i32) } else { total as i32 }, true)
}

#[inline(never)]
fn field(body: &[u8], idx: usize) -> &[u8] {
    let mut cur = 0usize;
    let mut start = 0usize;
    let mut i = 0usize;
    while i <= body.len() {
        if i == body.len() || at(body, i) == b',' {
            if cur == idx {
                return subslice(body, start, i);
            }
            cur += 1;
            start = i + 1;
        }
        i += 1;
    }
    b""
}

#[inline(never)]
fn sync_rtc(api: &KrxApiTable, s: &mut GnssDaemon) {
    if s.fix.valid == 0 || s.fix.date_ddmmyy == 0 || (api.prop_get(prop::RTC_SYNC) & 2) == 0 {
        return;
    }
    let d = s.fix.date_ddmmyy;
    let day = udiv(api, d, 10_000);
    let r = d - day * 10_000;
    let mon = udiv(api, r, 100);
    let yr = 2000 + (r - mon * 100);
    let t = s.fix.utc_hhmmss;
    let hr = udiv(api, t, 10_000);
    let rt = t - hr * 10_000;
    let mn = udiv(api, rt, 100);
    let sc = rt - mn * 100;
    if mon < 1 || mon > 12 || day < 1 || day > 31 || hr > 23 || mn > 59 || sc > 59 {
        return;
    }
    // O(1) civil-to-days (2000..=2099): 2000-03-01 = Unix day 11017
    let y = yr as i32 - i32::from(mon <= 2);
    let m = if mon > 2 { mon - 3 } else { mon + 9 };
    let doy = udiv(api, 153 * m + 2, 5) as i32 + day as i32 - 1;
    let y0 = y - 2000;
    let days = (11_017 + y0 * 365 + (y0 >> 2) + doy) as u32;
    let unix = days * 86_400 + hr * 3600 + mn * 60 + sc;
    if unix.saturating_sub(s.last_rtc_sync_s) >= 60
        && api.call_op(
            Op::SysQuery,
            sub::sys_query::RTC_SET as usize,
            unix as usize,
            0,
        ) == 0
    {
        s.last_rtc_sync_s = unix;
    }
}

#[inline(never)]
fn parse_sentence(api: &KrxApiTable, s: &mut GnssDaemon) {
    let n = s.line_len as usize;
    if n < 9 {
        return;
    }
    let star = n - 3;
    if at(&s.line, star) != b'*' {
        return;
    }
    let nib = |c: u8| {
        if c >= b'0' && c <= b'9' {
            c - b'0'
        } else if (c | 0x20) >= b'a' && (c | 0x20) <= b'f' {
            (c | 0x20) - b'a' + 10
        } else {
            0xFF
        }
    };
    let hi = nib(at(&s.line, star + 1));
    let lo = nib(at(&s.line, star + 2));
    if hi > 15 || lo > 15 {
        return;
    }
    let mut sum = 0u8;
    let mut k = 0;
    while k < star {
        sum ^= at(&s.line, k);
        k += 1;
    }
    if sum != ((hi << 4) | lo) {
        return;
    }
    let b: &[u8] = unsafe { core::slice::from_raw_parts(s.line.as_ptr(), star) };
    // Snapshot latest valid sentence for live shell/terminal viewers
    let copy_n = star.min(INFO_CAP - 1);
    let mut ci = 0;
    while ci < copy_n {
        unsafe { *s.last_line.get_unchecked_mut(ci) = at(b, ci) };
        ci += 1;
    }
    unsafe { *s.last_line.get_unchecked_mut(copy_n) = 0 };
    s.line_seq = s.line_seq.wrapping_add(1);
    let tag = ((at(b, 2) as u32) << 16) | ((at(b, 3) as u32) << 8) | (at(b, 4) as u32);

    if tag == 0x524D43 {
        // RMC
        let (t, ok) = parse_num(field(b, 1), 0, 6);
        if ok {
            s.fix.utc_hhmmss = t;
        }
        let (d, ok) = parse_num(field(b, 9), 0, 6);
        if ok {
            s.fix.date_ddmmyy = d;
        }
        if at(field(b, 2), 0) == b'A' {
            let (lat, ok1) = parse_coord(api, field(b, 3), at(field(b, 4), 0));
            let (lon, ok2) = parse_coord(api, field(b, 5), at(field(b, 6), 0));
            if ok1 && ok2 {
                s.fix.lat_e7 = lat;
                s.fix.lon_e7 = lon;
                s.fix.valid = 1;
                let (kn, ok_k) = parse_num(field(b, 7), 2, 4);
                if ok_k {
                    s.fix.speed_cms = udiv(api, kn.saturating_mul(5144), 10_000).min(65535) as u16;
                }
                let (cog, ok_c) = parse_num(field(b, 8), 2, 3);
                if ok_c {
                    s.fix.course_cdeg = cog.min(35_999) as u16;
                }
                sync_rtc(api, s);
            }
        } else {
            s.fix.valid = 0;
        }
    } else if tag == 0x474741 {
        // GGA
        let q = at(field(b, 6), 0).saturating_sub(b'0');
        s.fix.fix_quality = q;
        let (sats, ok_s) = parse_num(field(b, 7), 0, 2);
        if ok_s {
            s.fix.sats = sats.min(99) as u8;
        }
        let (hdop, ok_h) = parse_num(field(b, 8), 2, 2);
        if ok_h {
            s.fix.hdop_e2 = hdop.min(9999) as u16;
            s.sats.hdop_e2 = s.fix.hdop_e2;
        }
        if q == 0 {
            s.fix.valid = 0;
        } else {
            let (lat, ok1) = parse_coord(api, field(b, 2), at(field(b, 3), 0));
            let (lon, ok2) = parse_coord(api, field(b, 4), at(field(b, 5), 0));
            if ok1 && ok2 {
                s.fix.lat_e7 = lat;
                s.fix.lon_e7 = lon;
                s.fix.valid = 1;
            }
            let af = field(b, 9);
            let neg = at(af, 0) == b'-';
            let (alt, ok_a) = parse_num(if neg { subslice(af, 1, af.len()) } else { af }, 1, 5);
            if ok_a {
                s.fix.alt_dm = if neg { -(alt as i32) } else { alt as i32 };
            }
        }
    } else if tag == 0x475356 {
        // GSV
        let base_idx: usize = match at(b, 1) {
            b'P' => 0,
            b'D' | b'B' => 1,
            b'L' => 2,
            b'A' => 3,
            b'Q' => 4,
            _ => return,
        };
        if at(field(b, 2), 0) == b'1' {
            unsafe {
                *s.sats.tracked.get_unchecked_mut(base_idx) = 0;
                *s.sats.peak_cn0_db.get_unchecked_mut(base_idx) = 0;
            }
            if base_idx == 0 {
                s.sats.tracked[5] = 0;
                s.sats.peak_cn0_db[5] = 0;
            }
        }
        let mut fi = 4usize;
        while fi < 20 {
            let (prn, ok_p) = parse_num(field(b, fi), 0, 3);
            let (el, _) = parse_num(field(b, fi + 1), 0, 2);
            let (az, _) = parse_num(field(b, fi + 2), 0, 3);
            let (snr, ok_s) = parse_num(field(b, fi + 3), 0, 2);
            if ok_p && ok_s && snr > 0 {
                let snr_u8 = snr.min(99) as u8;
                let idx = if base_idx == 0 {
                    if prn >= 193 {
                        4
                    } else if prn >= 65 && prn <= 96 {
                        2
                    } else if prn >= 33 && prn <= 51 {
                        5
                    } else {
                        0
                    }
                } else {
                    base_idx
                };
                // Normalize PRN to unambiguous constellation range for 4 B KrxGnssSat
                let norm_prn = match idx {
                    1 if prn <= 52 => (140 + prn) as u8,
                    3 if prn <= 36 => (100 + prn) as u8,
                    2 if prn <= 32 => (64 + prn) as u8,
                    _ => prn.min(255) as u8,
                };
                // Upsert into 12-slot skyplot table (prefer strongest satellites)
                let mut slot = SKY_CAP;
                let mut weakest = 0usize;
                let mut weakest_snr = 100u8;
                let mut si = 0usize;
                while si < SKY_CAP {
                    let cur = unsafe { *s.sky.get_unchecked(si) };
                    if cur.prn == norm_prn || cur.prn == 0 {
                        slot = si;
                        break;
                    }
                    if cur.snr_db < weakest_snr {
                        weakest_snr = cur.snr_db;
                        weakest = si;
                    }
                    si += 1;
                }
                let dst_i = if slot < SKY_CAP {
                    slot
                } else if snr_u8 > weakest_snr {
                    weakest
                } else {
                    SKY_CAP
                };
                if dst_i < SKY_CAP {
                    let sat = KrxGnssSat {
                        prn: norm_prn,
                        elev_deg: el.min(90) as u8,
                        azim_2deg: (az.min(359) >> 1) as u8,
                        snr_db: snr_u8,
                    };
                    unsafe { *s.sky.get_unchecked_mut(dst_i) = sat };
                    if dst_i >= s.sky_cnt as usize {
                        s.sky_cnt = (dst_i + 1) as u8;
                    }
                }
                unsafe {
                    let tr = s.sats.tracked.get_unchecked_mut(idx);
                    *tr = tr.saturating_add(1);
                    let pk = s.sats.peak_cn0_db.get_unchecked_mut(idx);
                    if snr_u8 > *pk {
                        *pk = snr_u8;
                    }
                }
                if snr_u8 > s.fix.peak_cn0_db {
                    s.fix.peak_cn0_db = snr_u8;
                }
                let bit = 1u8 << idx;
                s.fix.constellations |= bit;
                if snr_u8 >= 25 {
                    s.sats.healthy_mask |= bit;
                }
            }
            fi += 4;
        }
    } else if tag == 0x545854 {
        // TXT (IC=/SW=/MO=)
        let txt = field(b, 4);
        if txt.len() >= 4 && at(txt, 2) == b'=' {
            let mut pos = s.info_len as usize;
            if pos > 0 && pos < INFO_CAP - 2 {
                unsafe { *s.info.get_unchecked_mut(pos) = b' ' };
                pos += 1;
            }
            let mut j = 0;
            while j < txt.len() && pos < INFO_CAP - 1 {
                unsafe { *s.info.get_unchecked_mut(pos) = at(txt, j) };
                pos += 1;
                j += 1;
            }
            unsafe { *s.info.get_unchecked_mut(pos) = 0 };
            s.info_len = pos as u8;
        }
    }
}

#[inline(never)]
fn send_constellation(api: &KrxApiTable, s: &mut GnssDaemon, mask: u8) {
    let m = mask & 0x0F;
    let hex = if m < 10 { b'0' + m } else { b'A' + m - 10 };
    let cmd = [b'P', b'C', b'A', b'S', b'0', b'4', b',', hex];
    send_nmea(api, &cmd);
    if (mask & GNSS_CONST_SBAS) != 0 {
        send_nmea(api, b"PCAS15,4,7FFFF");
    }
    if (mask & GNSS_CONST_QZSS) != 0 {
        send_nmea(api, b"PCAS15,5,1F");
    }
    s.sats.active_mask = mask;
}

#[inline(never)]
unsafe fn copy_u32(dst: *mut u32, src: *const u32, words: usize) {
    let mut i = 0;
    while i < words {
        unsafe { core::ptr::write_volatile(dst.add(i), *src.add(i)) };
        i += 1;
    }
}

unsafe extern "C" fn service(op: u32, api_ptr: *const KrxApiTable, arg: *const ()) -> u32 {
    if api_ptr.is_null() {
        return 1;
    }
    let api = unsafe { &*api_ptr };
    let s = st();
    match op {
        0 => 1,
        GNSS_OP_GET_FIX if !arg.is_null() => {
            unsafe {
                copy_u32(
                    arg as *mut u32,
                    &s.fix as *const KrxGnssFix as *const u32,
                    8,
                )
            };
            0
        }
        GNSS_OP_GET_SATS if !arg.is_null() => {
            unsafe {
                copy_u32(
                    arg as *mut u32,
                    &s.sats as *const KrxGnssSatSummary as *const u32,
                    4,
                )
            };
            0
        }
        GNSS_OP_SET_CONSTELLATION if s.active != 0 => {
            send_constellation(api, s, arg as usize as u8);
            0
        }
        GNSS_OP_SET_RATE if s.active != 0 => {
            send_nmea(
                api,
                match arg as usize {
                    10 => b"PCAS02,100",
                    5 => b"PCAS02,200",
                    _ => b"PCAS02,1000",
                },
            );
            0
        }
        GNSS_OP_COLD_START if s.active != 0 => {
            s.fix.valid = 0;
            send_nmea(api, b"PCAS10,2");
            0
        }
        GNSS_OP_GET_INFO if !arg.is_null() => {
            let len = (s.info_len as usize).min(INFO_CAP - 1);
            let dst = arg as *mut u8;
            let mut i = 0;
            while i < len {
                unsafe { *dst.add(i) = *s.info.get_unchecked(i) };
                i += 1;
            }
            unsafe { *dst.add(len) = 0 };
            len as u32
        }
        GNSS_OP_GET_SKY if !arg.is_null() => {
            unsafe { copy_u32(arg as *mut u32, s.sky.as_ptr() as *const u32, SKY_CAP) };
            s.sky_cnt as u32
        }
        GNSS_OP_SEND_RAW if s.active != 0 && !arg.is_null() => {
            let p = arg as *const u8;
            let mut len = 0usize;
            while len < 25 && unsafe { *p.add(len) } != 0 {
                len += 1;
            }
            if len > 0 {
                send_nmea(api, unsafe { core::slice::from_raw_parts(p, len) });
                0
            } else {
                1
            }
        }
        GNSS_OP_GET_LAST_LINE if !arg.is_null() => {
            let dst = arg as *mut u8;
            let mut i = 0;
            while i < INFO_CAP - 1 {
                let c = unsafe { *s.last_line.get_unchecked(i) };
                unsafe { *dst.add(i) = c };
                if c == 0 {
                    break;
                }
                i += 1;
            }
            unsafe { *dst.add(INFO_CAP - 1) = 0 };
            s.line_seq
        }
        _ => 1,
    }
}

#[inline(never)]
fn has_gnss_hw(api: &KrxApiTable) -> bool {
    let mut si = core::mem::MaybeUninit::<KrxSysInfo>::uninit();
    api.sys_info(unsafe { si.assume_init_mut() })
        && (unsafe { si.assume_init_ref().flags } & KRX_SYS_INFO_FLAG_HAS_GNSS) != 0
}

fn entry(op: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    let s = st();
    match op {
        KRX_OP_START => {
            s.fix.hdop_e2 = 9999;
            s.sats.hdop_e2 = 9999;
            if has_gnss_hw(api) {
                let gnss_mode = ((ext_port::PORT_K1 << 4) | ext_port::MODE_GNSS_FEED) as u8;
                if api.prop_set(prop::EXT_PORT_MODE, gnss_mode) {
                    s.active = 1;
                    send_constellation(
                        api,
                        s,
                        GNSS_CONST_GPS | GNSS_CONST_BEIDOU | GNSS_CONST_GLONASS | GNSS_CONST_SBAS,
                    );
                    send_nmea(api, b"PCAS06,0");
                    send_nmea(api, b"PCAS06,1");
                    send_nmea(api, b"PCAS06,2");
                }
            }
            let wake = if s.active != 0 {
                1usize << (KRX_EV_TICK as usize)
            } else {
                0
            };
            let _ = api.call_op(Op::ProcCtl, sub::proc_ctl::WAIT_MASK as usize, wake, 0);
            u32::from(!api.register_hook(SVC_GNSS, 1, service))
        }
        KRX_OP_EVENT => {
            if s.active == 0 || arg.is_null() {
                return 0;
            }
            if unsafe { (*(arg as *const KrxEvent)).kind } == KRX_EV_TICK {
                let mut rx_raw = core::mem::MaybeUninit::<[u8; 32]>::uninit();
                let rx = rx_raw.as_mut_ptr() as *mut u8;
                let mut loops = 0u8;
                while loops < 4 {
                    let n =
                        api.call_op(Op::IoSerial, sub::io_serial::READ as usize, rx as usize, 32);
                    if n == 0 {
                        break;
                    }
                    let mut i = 0;
                    while i < n.min(32) {
                        let b = unsafe { *rx.add(i) };
                        if b == b'$' {
                            s.line_len = 0;
                            s.in_sentence = 1;
                        } else if s.in_sentence != 0 {
                            if b == b'\r' || b == b'\n' {
                                s.in_sentence = 0;
                                parse_sentence(api, s);
                            } else if (s.line_len as usize) < LINE_CAP {
                                unsafe { *s.line.get_unchecked_mut(s.line_len as usize) = b };
                                s.line_len += 1;
                            } else {
                                s.in_sentence = 0;
                            }
                        }
                        i += 1;
                    }
                    loops += 1;
                }
            }
            0
        }
        KRX_OP_EXIT => {
            if s.active != 0 {
                send_nmea(api, b"PCAS04,3");
                let rel = ((ext_port::PORT_K1 << 4) | ext_port::MODE_RIGWIRE) as u8;
                let _ = api.prop_set(prop::EXT_PORT_MODE, rel);
                s.active = 0;
            }
            let _ = api.release_hook(SVC_GNSS);
            0
        }
        _ => 0,
    }
}

krx_entry!(entry);
