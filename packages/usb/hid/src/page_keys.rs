//! P1 v2 Block 3 (`PAGE_KEYS`): Universal Keycap, Chord, QMK/VIA & Key Macro Step Parser
//! + Full Printable ASCII-to-HID Encoder.
//!
//! Supported notation inside `st.type_buf` (backward compatible with plain text):
//! - Plain ASCII: types characters verbatim via `ascii_to_hid`.
//! - Escaped braces: `{{` -> `{`, `}}` -> `}`.
//! - Delays: `{W}` / `{D}` (`100 ms`), `{D<ms>}` (`1..=5000 ms`, non-blocking).
//! - Chord notation: `{[C-|S-|A-|G-|CTRL-|SHIFT-|ALT-|GUI-|WIN-|CMD-]*<char|KEYCAP>}`
//! - QMK/VIA notation: `{KC_<NAME>}`, `{KC_<CHAR>}`, `{LCTL(KC_C)}`, `{LCTL(LSFT(KC_Z))}`,
//!   `{LALT(KC_TAB)}`, `{LGUI(KC_L)}`, `{C(S(m))}` (nested wrappers supported).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry};
use shared::*;

/// Packed keycap name -> HID usage ID table: `<UPPERCASE_ASCII>\0<usage_byte>` repeated.
const KEYCAPS: &[u8] = b"\
RET\0\x28ENT\0\x28ENTER\0\x28\
ESC\0\x29ESCAPE\0\x29BS\0\x2ABKSP\0\x2ABSPC\0\x2ATAB\0\x2B\
SP\0\x2CSPC\0\x2CSPACE\0\x2C\
INS\0\x49HOME\0\x4APGUP\0\x4BDEL\0\x4CDELETE\0\x4CEND\0\x4DPGDN\0\x4E\
RIGHT\0\x4FLEFT\0\x50DOWN\0\x51DN\0\x51UP\0\x52\
CAPS\0\x39PRSC\0\x46SCRL\0\x47PAUS\0\x48MENU\0\x65";

#[inline(always)]
fn upper(b: u8) -> u8 {
    if b >= b'a' && b <= b'z' { b - 32 } else { b }
}

/// Packed modifier name -> HID modifier bit table: `<UPPERCASE>\0<mask>` repeated.
const MODS: &[u8] = b"\
CTRL\0\x01CTL\0\x01LCTL\0\x01SHIFT\0\x02SFT\0\x02LSFT\0\x02\
ALT\0\x04LALT\0\x04GUI\0\x08LGUI\0\x08WIN\0\x08CMD\0\x08\
RCTL\0\x10RSFT\0\x20RALT\0\x40RGUI\0\x80";

#[inline(never)]
fn lookup_tbl(tbl: &[u8], buf: &[u8], s: usize, e: usize) -> u8 {
    let n = e - s;
    let mut p = 0usize;
    while p < tbl.len() {
        let qs = p;
        while p < tbl.len() && byte_at(tbl, p) != 0 {
            p += 1;
        }
        if p + 1 >= tbl.len() {
            break;
        }
        let code = byte_at(tbl, p + 1);
        if p - qs == n {
            let mut m = true;
            let mut i = 0usize;
            while i < n {
                if upper(byte_at(buf, s + i)) != byte_at(tbl, qs + i) {
                    m = false;
                    break;
                }
                i += 1;
            }
            if m {
                return code;
            }
        }
        p += 2;
    }
    0
}

#[inline(never)]
fn mod_bits(buf: &[u8], s: usize, e: usize) -> u8 {
    let t = lookup_tbl(MODS, buf, s, e);
    if t != 0 {
        return t;
    }
    let mut m = 0u8;
    let mut i = s;
    while i < e {
        match upper(byte_at(buf, i)) {
            b'C' => m |= 0x01,
            b'S' => m |= 0x02,
            b'A' => m |= 0x04,
            b'G' => m |= 0x08,
            _ => return 0,
        }
        i += 1;
    }
    m
}

#[inline(never)]
fn lookup_keycap(buf: &[u8], mut s: usize, e: usize) -> u8 {
    // Strip optional QMK/VIA `KC_` prefix.
    if e - s > 3
        && upper(byte_at(buf, s)) == b'K'
        && upper(byte_at(buf, s + 1)) == b'C'
        && byte_at(buf, s + 2) == b'_'
    {
        s += 3;
    }
    let n = e - s;
    if n == 1 {
        let c = byte_at(buf, s);
        let lc = if c >= b'A' && c <= b'Z' { c + 32 } else { c };
        return (ascii_to_hid(lc) & 0xFF) as u8;
    }
    // Handle F1..=F12 (0x3A..=0x45) and F13..=F24 (0x68..=0x73).
    if (n == 2 || n == 3) && upper(byte_at(buf, s)) == b'F' {
        let mut v = 0u8;
        let mut i = s + 1;
        let mut ok = true;
        while i < e {
            let c = byte_at(buf, i);
            if c >= b'0' && c <= b'9' {
                v = v.saturating_mul(10).saturating_add(c - b'0');
            } else {
                ok = false;
                break;
            }
            i += 1;
        }
        if ok && v >= 1 && v <= 12 {
            return 0x39 + v;
        }
        if ok && v >= 13 && v <= 24 {
            return 0x67 + (v - 12);
        }
    }

    lookup_tbl(KEYCAPS, buf, s, e)
}

#[inline(never)]
fn ascii_to_hid(c: u8) -> u32 {
    if c >= b'a' && c <= b'z' {
        return (4 + (c - b'a')) as u32;
    }
    if c >= b'A' && c <= b'Z' {
        return (0x02 << 8) | (4 + (c - b'A')) as u32;
    }
    if c >= b'1' && c <= b'9' {
        return (0x1E + (c - b'1')) as u32;
    }
    match c {
        b'0' => 0x27,
        b'\n' => 0x28,
        b'\t' => 0x2B,
        b' ' => 0x2C,
        b'-' => 0x2D,
        b'_' => (0x02 << 8) | 0x2D,
        b'=' => 0x2E,
        b'+' => (0x02 << 8) | 0x2E,
        b'[' => 0x2F,
        b'{' => (0x02 << 8) | 0x2F,
        b']' => 0x30,
        b'}' => (0x02 << 8) | 0x30,
        b'\\' => 0x31,
        b'|' => (0x02 << 8) | 0x31,
        b';' => 0x33,
        b':' => (0x02 << 8) | 0x33,
        b'\'' => 0x34,
        b'"' => (0x02 << 8) | 0x34,
        b'`' => 0x35,
        b'~' => (0x02 << 8) | 0x35,
        b',' => 0x36,
        b'<' => (0x02 << 8) | 0x36,
        b'.' => 0x37,
        b'>' => (0x02 << 8) | 0x37,
        b'/' => 0x38,
        b'?' => (0x02 << 8) | 0x38,
        b'!' => (0x02 << 8) | 0x1E,
        b'@' => (0x02 << 8) | 0x1F,
        b'#' => (0x02 << 8) | 0x20,
        b'$' => (0x02 << 8) | 0x21,
        b'%' => (0x02 << 8) | 0x22,
        b'^' => (0x02 << 8) | 0x23,
        b'&' => (0x02 << 8) | 0x24,
        b'*' => (0x02 << 8) | 0x25,
        b'(' => (0x02 << 8) | 0x26,
        b')' => (0x02 << 8) | 0x27,
        _ => 0,
    }
}

#[inline(never)]
fn parse_chord(buf: &[u8], mut s: usize, mut e: usize) -> u32 {
    if s >= e {
        return 0;
    }
    let first = upper(byte_at(buf, s));
    // Delay token: {W} or {D} (100 ms) or {D<ms>} (clamped 1..=5000 ms).
    if (first == b'W' || first == b'D') && (e - s == 1 || (first == b'D' && e - s > 1)) {
        if e - s == 1 {
            return STEP_DELAY_FLAG | 100;
        }
        let mut ms = 0u32;
        let mut i = s + 1;
        let mut ok = true;
        while i < e {
            let c = byte_at(buf, i);
            if c >= b'0' && c <= b'9' {
                ms = (ms * 10 + (c - b'0') as u32).min(5000);
            } else {
                ok = false;
                break;
            }
            i += 1;
        }
        if ok {
            return STEP_DELAY_FLAG | ms.max(1);
        }
    }

    let mut mods = 0u8;
    // Strip nested QMK/VIA modifier wrappers: `LCTL(LSFT(KC_Z))`, `C(c)`, etc.
    loop {
        if e <= s + 2 || byte_at(buf, e - 1) != b')' {
            break;
        }
        let mut lp = s;
        while lp < e - 1 && byte_at(buf, lp) != b'(' {
            lp += 1;
        }
        if lp >= e - 1 || lp == s {
            break;
        }
        let m = mod_bits(buf, s, lp);
        if m == 0 {
            break;
        }
        mods |= m;
        s = lp + 1;
        e -= 1;
    }

    // Parse optional dash-separated modifier prefixes: `C-`, `CS-`, `CTRL-SHIFT-`.
    let mut p = s;
    loop {
        let mut dash = p;
        while dash < e && byte_at(buf, dash) != b'-' {
            dash += 1;
        }
        if dash >= e || dash == p {
            break;
        }
        let m = mod_bits(buf, p, dash);
        if m == 0 {
            break;
        }
        mods |= m;
        p = dash + 1;
    }

    if p >= e {
        return (mods as u32) << 8;
    }
    if e - p == 1 {
        let code = ascii_to_hid(byte_at(buf, p));
        return (((mods as u32) << 8) | code) & 0xFFFF;
    }
    let kc = lookup_keycap(buf, p, e);
    if kc != 0 {
        ((mods as u32) << 8) | (kc as u32)
    } else {
        0
    }
}

#[inline(never)]
fn next_macro_step(st: &mut HidState) -> u32 {
    let mut p = st.type_pos as usize;
    if p >= MACRO_LEN {
        st.typing = 0;
        return 0;
    }
    let c = byte_at(&st.type_buf, p);
    if c == 0 {
        st.typing = 0;
        return 0;
    }
    if c == b'{' {
        if p + 1 < MACRO_LEN && byte_at(&st.type_buf, p + 1) == b'{' {
            st.type_pos = (p + 2) as u8;
            return ascii_to_hid(b'{');
        }
        let s = p + 1;
        let mut e = s;
        while e < MACRO_LEN && byte_at(&st.type_buf, e) != b'}' && byte_at(&st.type_buf, e) != 0 {
            e += 1;
        }
        if e < MACRO_LEN && byte_at(&st.type_buf, e) == b'}' {
            st.type_pos = (e + 1) as u8;
            return parse_chord(&st.type_buf, s, e);
        }
    } else if c == b'}' && p + 1 < MACRO_LEN && byte_at(&st.type_buf, p + 1) == b'}' {
        st.type_pos = (p + 2) as u8;
        return ascii_to_hid(b'}');
    }
    p += 1;
    st.type_pos = p as u8;
    ascii_to_hid(c)
}

fn page_entry(_cmd: u32, _api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut HidState) };
    next_macro_step(st)
}

krx_entry!(page_entry);
