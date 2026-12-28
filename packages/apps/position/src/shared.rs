//! Shared state, formatting helpers, and view IDs for Farad Position (`position.pkg`).
#![allow(dead_code)]

use kern_sdk::{
    KrxApiTable, KrxGnssFix, KrxGnssSat, KrxGnssSatSummary, Op,
    util::{set_status_title, subslice},
};

pub const VIEW_POS: u8 = 0;
pub const VIEW_SKY: u8 = 1;
pub const VIEW_BARS: u8 = 2;
pub const VIEW_COMPASS: u8 = 3;
pub const VIEW_SHELL: u8 = 4;
pub const VIEW_DIAG: u8 = 5;
pub const VIEW_COUNT: u8 = 6;

pub const BLK_POS: usize = 0;
pub const BLK_SKY: usize = 1;
pub const BLK_BARS: usize = 2;
pub const BLK_COMPASS: usize = 3;
pub const BLK_SHELL: usize = 4;
pub const BLK_DIAG: usize = 5;

pub const TERM_ROWS: usize = 5;
pub const TERM_COLS: usize = 30;

#[repr(C)]
pub struct State {
    pub view: u8,
    pub coord_fmt: u8, // 0 = DD.DDDDD°, 1 = DD°MM.MMM'
    pub gnss_avail: u8,
    pub sky_cnt: u8,
    pub wp_valid: u8,
    pub diag_sel: u8,
    pub shell_sel: u8,
    pub shell_paused: u8,
    pub rate_hz: u8,
    pub tick_ctr: u8,
    pub anim_phase: u8, // kinetic 30 Hz animation phase (radar sweep, flowing dither, lock pulse)
    pub term_head: u8,
    pub term_cnt: u8,
    pub _pad0: [u8; 3],
    pub last_line_seq: u32,
    pub wp_lat_e7: i32,
    pub wp_lon_e7: i32,
    pub wp_dist_m: u32,
    pub wp_brg_sec: u8,
    pub _pad1: [u8; 3],
    pub fix: KrxGnssFix,
    pub sats: KrxGnssSatSummary,
    pub sky: [KrxGnssSat; 12],
    pub info: [u8; 64],
    pub info_len: u8,
    pub grid: [u8; 6],
    pub _pad: u8,
    pub term: [[u8; TERM_COLS]; TERM_ROWS],
    pub fmt_buf: [u8; 32],
}

#[inline(always)]
pub fn set_title(api: &KrxApiTable, title: &[u8]) {
    set_status_title(api, title);
}

#[inline(always)]
pub fn udiv(api: &KrxApiTable, n: u32, d: u32) -> u32 {
    api.call_op(Op::SysDiv, n as usize, d as usize, 0) as u32
}

#[inline(always)]
pub fn put_b(buf: &mut [u8], pos: usize, b: u8) -> usize {
    if pos < buf.len() {
        unsafe { *buf.get_unchecked_mut(pos) = b };
        pos + 1
    } else {
        pos
    }
}

#[inline(never)]
pub fn put_str(buf: &mut [u8], mut pos: usize, s: &[u8]) -> usize {
    let mut i = 0;
    while i < s.len() && pos < buf.len() {
        unsafe { *buf.get_unchecked_mut(pos) = *s.get_unchecked(i) };
        pos += 1;
        i += 1;
    }
    pos
}

#[inline(never)]
pub fn put_u32(api: &KrxApiTable, buf: &mut [u8], pos: usize, mut v: u32, min_digits: u8) -> usize {
    let mut tmp = [0u8; 10];
    let mut n = 0usize;
    while v > 0 || n < min_digits as usize {
        let q = udiv(api, v, 10);
        let r = (v - q * 10) as u8;
        if n < 10 {
            unsafe { *tmp.get_unchecked_mut(n) = b'0' + r };
            n += 1;
        }
        v = q;
        if v == 0 && n >= min_digits as usize {
            break;
        }
    }
    let mut p = pos;
    while n > 0 {
        n -= 1;
        p = put_b(buf, p, unsafe { *tmp.get_unchecked(n) });
    }
    p
}

#[inline(never)]
pub fn put_i32(api: &KrxApiTable, buf: &mut [u8], mut pos: usize, v: i32) -> usize {
    if v < 0 {
        pos = put_b(buf, pos, b'-');
    }
    put_u32(api, buf, pos, v.unsigned_abs(), 1)
}

/// Format signed `deg * 1e7` as either `DD.DDDDD H` (`fmt=0`) or `DDdMM.MMM H` (`fmt=1`).
#[inline(never)]
pub fn fmt_coord(
    api: &KrxApiTable,
    buf: &mut [u8],
    val_e7: i32,
    pos_h: u8,
    neg_h: u8,
    fmt: u8,
) -> usize {
    let h = if val_e7 < 0 { neg_h } else { pos_h };
    let abs = val_e7.unsigned_abs();
    let deg = udiv(api, abs, 10_000_000);
    let rem = abs - deg * 10_000_000;
    let mut p = put_u32(api, buf, 0, deg, 2);
    if fmt == 0 {
        p = put_b(buf, p, b'.');
        let frac5 = udiv(api, rem, 100);
        p = put_u32(api, buf, p, frac5, 5);
    } else {
        p = put_b(buf, p, b'd');
        // minutes * 1000 = (rem * 60) / 10_000 = (rem / 10 * 6) / 100
        let min_e3 = udiv(api, udiv(api, rem, 10) * 6, 100);
        let m_int = udiv(api, min_e3, 1000);
        let m_frac = min_e3 - m_int * 1000;
        p = put_u32(api, buf, p, m_int, 2);
        p = put_b(buf, p, b'.');
        p = put_u32(api, buf, p, m_frac, 3);
    }
    p = put_b(buf, p, b' ');
    put_b(buf, p, h)
}

#[inline(always)]
pub fn fmt_slice<'a>(buf: &'a [u8], len: usize) -> &'a [u8] {
    subslice(buf, 0, len)
}

/// Draw crisp 6-dot Garmin/Farad page indicator centered at `(cx, y)`.
#[inline(never)]
pub fn draw_page_dots(api: &KrxApiTable, active: u8, cx: i16, y: i16) {
    let x0 = cx - 15;
    let mut i = 0u8;
    while i < VIEW_COUNT {
        let x = x0 + (i as i16) * 5;
        if i == active {
            api.fill_rect(x, y, 4, 2, kern_sdk::COLOR_FILL);
        } else {
            api.fill_rect(x + 1, y, 2, 2, kern_sdk::COLOR_LIGHT_GRAY);
        }
        i += 1;
    }
}

#[inline(never)]
pub fn push_term_line(st: &mut State, prefix: u8, line: &[u8]) {
    let row = (st.term_head as usize) % TERM_ROWS;
    let dst = unsafe { st.term.get_unchecked_mut(row) };
    dst[0] = prefix;
    let mut i = 0;
    while i < TERM_COLS - 2 && i < line.len() {
        let c = unsafe { *line.get_unchecked(i) };
        if c == 0 {
            break;
        }
        unsafe { *dst.get_unchecked_mut(i + 1) = c };
        i += 1;
    }
    unsafe { *dst.get_unchecked_mut(i + 1) = 0 };
    st.term_head = ((row + 1) % TERM_ROWS) as u8;
    if (st.term_cnt as usize) < TERM_ROWS {
        st.term_cnt += 1;
    }
}
