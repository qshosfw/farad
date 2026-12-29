//! `gnss.dmn` — Platform-Agnostic Resident GNSS Service (`SVC_GNSS`, 0 B Internal Flash).
//!
//! Compact Zone A daemon (`<= 2.4 KiB` so it coexists live alongside P1 apps like `position.pkg`
//! and `foxhunt.pkg` inside the shared 6.5 KiB `TRANSIENT_ARENA`). Publishes [`SVC_GNSS`] (`0x474E`)
//! on the unified `ServiceRegistry`.
#![no_std]
#![no_main]

use kern_sdk::util::subslice;
use kern_sdk::{
    GNSS_CONST_BEIDOU, GNSS_CONST_GLONASS, GNSS_CONST_GPS, GNSS_CONST_SBAS, GNSS_OP_COLD_START,
    GNSS_OP_GET_FIX, GNSS_OP_GET_INFO, GNSS_OP_GET_LAST_LINE, GNSS_OP_GET_SATS, GNSS_OP_GET_SKY,
    GNSS_OP_SEND_RAW, GNSS_OP_SET_CONSTELLATION, GNSS_OP_SET_RATE, KRX_EV_TICK, KRX_OP_EVENT,
    KRX_OP_EXIT, KRX_OP_START, KRX_SYS_INFO_FLAG_HAS_GNSS, KrxApiTable, KrxEvent, KrxGnssFix,
    KrxGnssSat, KrxGnssSatSummary, KrxSysInfo, Op, SVC_GNSS, ext_port, krx_entry, prop, sub,
};

const LINE_CAP: usize = 72;
const LAST_CAP: usize = 32;
const INFO_CAP: usize = 32;
const SKY_CAP: usize = 12;

#[repr(C)]
struct GnssDaemon {
    active: u8,
    in_sentence: u8,
    line_len: u8,
    info_len: u8,
    sky_cnt: u8,
    fix_swapped: u8,
    _pad: [u8; 2],
    line_seq: u32,
    fix: KrxGnssFix,
    sats: KrxGnssSatSummary,
    sky: [KrxGnssSat; SKY_CAP],
    line: [u8; LINE_CAP],
    last_line: [u8; LAST_CAP],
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

#[inline(never)]
fn udiv(api: &KrxApiTable, n: u32, d: u32) -> u32 {
    api.call_op(Op::SysDiv, n as usize, d as usize, 0) as u32
}

#[inline(never)]
unsafe fn copy_bytes(dst: *mut u8, src: *const u8, n: usize) {
    let mut i = 0;
    while i < n {
        unsafe { core::ptr::write_volatile(dst.add(i), *src.add(i)) };
        i += 1;
    }
}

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
    let h = |v: u8| if v < 10 { b'0' + v } else { b'A' + v - 10 };
    unsafe {
        *out.add(n + 1) = b'*';
        *out.add(n + 2) = h(sum >> 4);
        *out.add(n + 3) = h(sum & 15);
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
fn parse_num(s: &[u8], scale: u8) -> (u32, bool) {
    let mut v = 0u32;
    let mut digs = 0u8;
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
            if !dot || fd < scale {
                v = v.wrapping_mul(10).wrapping_add((c - b'0') as u32);
                digs += 1;
                if dot {
                    fd += 1;
                }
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
    (v, digs > 0)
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
    let neg = hemi == b'S' || hemi == b'W';
    if !neg && hemi != b'N' && hemi != b'E' {
        return (0, false);
    }
    let (deg, ok_d) = parse_num(subslice(coord, 0, dot - 2), 0);
    let (min_e5, ok_m) = parse_num(subslice(coord, dot - 2, coord.len()), 5);
    if !ok_d || !ok_m || min_e5 >= 6_000_000 {
        return (0, false);
    }
    let total = deg
        .wrapping_mul(10_000_000)
        .wrapping_add(udiv(api, min_e5 * 10, 6));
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
fn fnum(body: &[u8], idx: usize, scale: u8) -> (u32, bool) {
    parse_num(field(body, idx), scale)
}

#[inline(never)]
fn parse_lat_lon(api: &KrxApiTable, s: &mut GnssDaemon, b: &[u8], f0: usize) -> bool {
    let (lat, ok1) = parse_coord(api, field(b, f0), at(field(b, f0 + 1), 0));
    let (lon, ok2) = parse_coord(api, field(b, f0 + 2), at(field(b, f0 + 3), 0));
    if ok1 && ok2 {
        s.fix.lat_e7 = lat;
        s.fix.lon_e7 = lon;
        s.fix.valid = 1;
        true
    } else {
        false
    }
}

#[inline(never)]
fn parse_sentence(api: &KrxApiTable, s: &mut GnssDaemon) {
    let n = s.line_len as usize;
    if n < 9 || at(&s.line, n - 3) != b'*' {
        return;
    }
    let star = n - 3;
    let nib = |c: u8| {
        if c >= b'0' && c <= b'9' {
            c - b'0'
        } else if (c | 0x20) >= b'a' && (c | 0x20) <= b'f' {
            (c | 0x20) - b'a' + 10
        } else {
            0xFF
        }
    };
    let (hi, lo) = (nib(at(&s.line, star + 1)), nib(at(&s.line, star + 2)));
    let mut sum = 0u8;
    let mut k = 0;
    while k < star {
        sum ^= at(&s.line, k);
        k += 1;
    }
    if hi > 15 || lo > 15 || sum != ((hi << 4) | lo) {
        return;
    }
    let b: &[u8] = unsafe { core::slice::from_raw_parts(s.line.as_ptr(), star) };
    let copy_n = star.min(LAST_CAP - 1);
    unsafe {
        copy_bytes(s.last_line.as_mut_ptr(), b.as_ptr(), copy_n);
        *s.last_line.get_unchecked_mut(copy_n) = 0;
    }
    s.line_seq = s.line_seq.wrapping_add(1);
    let t0 = at(b, 2);
    let t1 = at(b, 3);
    let t2 = at(b, 4);

    if t0 == b'R' && t1 == b'M' && t2 == b'C' {
        let (t, ok) = fnum(b, 1, 0);
        if ok {
            s.fix.utc_hhmmss = t;
        }
        let (d, ok) = fnum(b, 9, 0);
        if ok {
            s.fix.date_ddmmyy = d;
        }
        if at(field(b, 2), 0) == b'A' && parse_lat_lon(api, s, b, 3) {
            let (kn, _) = fnum(b, 7, 2);
            s.fix.speed_cms = udiv(api, kn.wrapping_mul(5144), 10_000) as u16;
            s.fix.course_cdeg = fnum(b, 8, 2).0 as u16;
        } else {
            s.fix.valid = 0;
        }
    } else if t0 == b'G' && t1 == b'G' && t2 == b'A' {
        let q = at(field(b, 6), 0).saturating_sub(b'0');
        s.fix.fix_quality = q;
        s.fix.sats = fnum(b, 7, 0).0.min(99) as u8;
        let hdop = fnum(b, 8, 2).0.min(9999) as u16;
        if hdop != 0 {
            s.fix.hdop_e2 = hdop;
            s.sats.hdop_e2 = hdop;
        }
        if q == 0 {
            s.fix.valid = 0;
        } else {
            let _ = parse_lat_lon(api, s, b, 2);
            let af = field(b, 9);
            let neg = at(af, 0) == b'-';
            let alt = parse_num(if neg { subslice(af, 1, af.len()) } else { af }, 1).0 as i32;
            s.fix.alt_dm = if neg { -alt } else { alt };
        }
    } else if t0 == b'G' && t1 == b'S' && t2 == b'V' {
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
            let (prn, ok_p) = fnum(b, fi, 0);
            let (el, _) = fnum(b, fi + 1, 0);
            let (az, _) = fnum(b, fi + 2, 0);
            let (snr, ok_s) = fnum(b, fi + 3, 0);
            if ok_p && ok_s && snr > 0 {
                let snr_u8 = snr.min(99) as u8;
                let idx = if base_idx == 0 && prn >= 33 && prn <= 51 {
                    5
                } else {
                    base_idx
                };
                let norm_prn = match idx {
                    1 => (140 + prn) as u8,
                    2 if prn <= 32 => (64 + prn) as u8,
                    3 => (100 + prn) as u8,
                    _ => prn as u8,
                };
                let mut dst_i = SKY_CAP;
                let mut wk = 0usize;
                let mut wk_snr = 100u8;
                let mut si = 0usize;
                while si < SKY_CAP {
                    let cur = unsafe { *s.sky.get_unchecked(si) };
                    if cur.prn == norm_prn || cur.prn == 0 {
                        dst_i = si;
                        break;
                    }
                    if cur.snr_db < wk_snr {
                        wk_snr = cur.snr_db;
                        wk = si;
                    }
                    si += 1;
                }
                if dst_i == SKY_CAP && snr_u8 > wk_snr {
                    dst_i = wk;
                }
                if dst_i < SKY_CAP {
                    unsafe {
                        *s.sky.get_unchecked_mut(dst_i) = KrxGnssSat {
                            prn: norm_prn,
                            elev_deg: el.min(90) as u8,
                            azim_2deg: (az >> 1) as u8,
                            snr_db: snr_u8,
                        };
                    }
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
    } else if t0 == b'T' && t1 == b'X' && t2 == b'T' {
        let txt = field(b, 4);
        if txt.len() >= 4 && at(txt, 2) == b'=' {
            let pos = s.info_len as usize;
            let take = txt.len().min(INFO_CAP - 1 - pos);
            unsafe {
                copy_bytes(s.info.as_mut_ptr().add(pos), txt.as_ptr(), take);
                *s.info.get_unchecked_mut(pos + take) = 0;
            }
            s.info_len = (pos + take) as u8;
        }
    }
}

#[inline(never)]
fn send_constellation(api: &KrxApiTable, s: &mut GnssDaemon, mask: u8) {
    let m = mask & 0x0F;
    let cmd = [b'P', b'C', b'A', b'S', b'0', b'4', b',', b'0' + m];
    send_nmea(api, &cmd);
    if (mask & GNSS_CONST_SBAS) != 0 {
        send_nmea(api, b"PCAS15,4,7FFFF");
    }
    s.sats.active_mask = mask;
}

unsafe extern "C" fn service(op: u32, api_ptr: *const KrxApiTable, arg: *const ()) -> u32 {
    if api_ptr.is_null() {
        return 1;
    }
    let api = unsafe { &*api_ptr };
    let s = st();
    let dst = arg as *mut u8;
    if !arg.is_null() {
        let (src, len, ret): (*const u8, usize, u32) = match op {
            GNSS_OP_GET_FIX => (&s.fix as *const _ as *const u8, 32, 0),
            GNSS_OP_GET_SATS => (&s.sats as *const _ as *const u8, 16, 0),
            GNSS_OP_GET_SKY => (s.sky.as_ptr() as *const u8, SKY_CAP * 4, s.sky_cnt as u32),
            GNSS_OP_GET_INFO => (s.info.as_ptr(), INFO_CAP, s.info_len as u32),
            GNSS_OP_GET_LAST_LINE => (s.last_line.as_ptr(), LAST_CAP, s.line_seq),
            _ => (core::ptr::null(), 0, 0),
        };
        if !src.is_null() {
            unsafe { copy_bytes(dst, src, len) };
            return ret;
        }
    }
    match op {
        0 => 1,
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
        _ => 1,
    }
}

#[inline(never)]
fn has_gnss_hw(api: &KrxApiTable) -> bool {
    let mut si = core::mem::MaybeUninit::<KrxSysInfo>::uninit();
    api.sys_info(unsafe { si.assume_init_mut() })
        && (unsafe { si.assume_init_ref().flags } & KRX_SYS_INFO_FLAG_HAS_GNSS) != 0
}

#[inline(never)]
#[inline(never)]
fn poll_rx(api: &KrxApiTable, s: &mut GnssDaemon) {
    let mut rx_raw = core::mem::MaybeUninit::<[u8; 16]>::uninit();
    let rx = rx_raw.as_mut_ptr() as *mut u8;
    let mut loops = 0u8;
    while loops < 6 {
        let n = api.call_op(Op::IoSerial, sub::io_serial::READ as usize, rx as usize, 16);
        if n == 0 {
            break;
        }
        let mut i = 0;
        while i < n.min(16) {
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

fn entry(op: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    let s = st();
    match op {
        KRX_OP_START => {
            s.fix.hdop_e2 = 9999;
            s.sats.hdop_e2 = 9999;
            // Restore last known fix across daemon eviction/resume via `swap.dmn` (0 B cost if absent).
            let fix_len = core::mem::size_of_val(&s.fix);
            let fix_buf = unsafe {
                core::slice::from_raw_parts_mut(&raw mut s.fix as *mut u8, fix_len)
            };
            let _ = kern_sdk::swap::get(api, 0x47, fix_buf);
            if has_gnss_hw(api)
                && api.prop_set(
                    prop::EXT_PORT_MODE,
                    ((ext_port::PORT_K1 << 4) | ext_port::MODE_GNSS_FEED) as u8,
                )
            {
                s.active = 1;
                send_constellation(
                    api,
                    s,
                    GNSS_CONST_GPS | GNSS_CONST_BEIDOU | GNSS_CONST_GLONASS | GNSS_CONST_SBAS,
                );
                // Suppress redundant GLL/GSA/VTG/ZDA chatter so 256 B USART1 DMA ring never laps
                send_nmea(api, b"PCAS03,1,0,0,1,1,0");
                send_nmea(api, b"PCAS06,1");
            }
            let mask = if s.active != 0 {
                sub::wake::TICK as usize
            } else {
                0
            };
            let _ = api.call_op(
                Op::ProcCtl,
                (sub::proc_ctl::WAIT_MASK as usize) | (mask << 8),
                100,
                0,
            );
            u32::from(!api.register_hook(SVC_GNSS, 1, service))
        }
        KRX_OP_EVENT => {
            if s.active != 0
                && !arg.is_null()
                && unsafe { (*(arg as *const KrxEvent)).kind } == KRX_EV_TICK
            {
                poll_rx(api, s);
                if s.fix.valid != 0 && s.fix_swapped == 0 {
                    let fix_len = core::mem::size_of_val(&s.fix);
                    let fix_buf = unsafe {
                        core::slice::from_raw_parts(&raw const s.fix as *const u8, fix_len)
                    };
                    if kern_sdk::swap::put(api, 0x47, fix_buf) {
                        s.fix_swapped = 1;
                    }
                }
            }
            0
        }
        KRX_OP_EXIT => {
            if s.fix.valid != 0 || s.fix.sats != 0 {
                let fix_len = core::mem::size_of_val(&s.fix);
                let fix_buf = unsafe {
                    core::slice::from_raw_parts(&raw const s.fix as *const u8, fix_len)
                };
                let _ = kern_sdk::swap::put(api, 0x47, fix_buf);
            }
            if s.active != 0 {
                let _ = api.prop_set(
                    prop::EXT_PORT_MODE,
                    ((ext_port::PORT_K1 << 4) | ext_port::MODE_RIGWIRE) as u8,
                );
                s.active = 0;
            }
            let _ = api.release_hook(SVC_GNSS);
            0
        }
        _ => 0,
    }
}

krx_entry!(entry);
