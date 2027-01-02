//! P1 v2 Block 16 (`PAGE_TONE_DCS`): Full 50-Tone CTCSS (`67.0..254.1 Hz`) +
//! Full 104-Code DCS Normal/Inverted (`023N..754I`) with `Both`/`RX`/`TX` Split & Live Sniffer.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    div_rem_10_u16, key, krx_entry, nav::nav_dir, nth_packed_slice,
};
use shared::*;

/// All 50 EIA/TIA standard CTCSS tones in 0.1 Hz units (`100 B`).
const CTCSS_50: [u16; 50] = [
    670, 693, 719, 744, 770, 797, 825, 854, 885, 915,
    948, 974, 1000, 1035, 1072, 1109, 1148, 1188, 1230, 1273,
    1318, 1365, 1413, 1462, 1514, 1567, 1598, 1622, 1655, 1679,
    1713, 1738, 1773, 1799, 1835, 1862, 1899, 1928, 1966, 1995,
    2035, 2065, 2107, 2181, 2257, 2291, 2336, 2418, 2503, 2541,
];

/// All 104 standard DCS octal codes (`208 B`).
const DCS_104: [u16; 104] = [
    0o023, 0o025, 0o026, 0o031, 0o032, 0o036, 0o043, 0o047, 0o051, 0o053, 0o054, 0o065, 0o071,
    0o072, 0o073, 0o074, 0o114, 0o115, 0o116, 0o122, 0o125, 0o131, 0o132, 0o134, 0o143, 0o145,
    0o152, 0o155, 0o156, 0o162, 0o165, 0o172, 0o174, 0o205, 0o212, 0o223, 0o225, 0o226, 0o243,
    0o244, 0o245, 0o246, 0o251, 0o252, 0o255, 0o261, 0o263, 0o265, 0o266, 0o271, 0o274, 0o306,
    0o311, 0o315, 0o325, 0o331, 0o332, 0o343, 0o346, 0o351, 0o356, 0o364, 0o365, 0o371, 0o411,
    0o412, 0o413, 0o423, 0o431, 0o432, 0o445, 0o446, 0o452, 0o454, 0o455, 0o462, 0o464, 0o465,
    0o466, 0o503, 0o506, 0o516, 0o523, 0o526, 0o532, 0o546, 0o565, 0o606, 0o612, 0o624, 0o627,
    0o631, 0o632, 0o654, 0o662, 0o664, 0o703, 0o712, 0o723, 0o731, 0o732, 0o734, 0o743, 0o754,
];

const TARGET_NAMES: &[u8] = b"RX+TX\0RX ONLY\0TX ONLY\0";

#[inline(never)]
fn rect(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, c: u8) {
    api.fill_rect(x, y, w, h, c);
}

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], col: u8, align: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, col, align);
}

#[inline(never)]
fn badge(api: &KrxApiTable, x: i16, y: i16, k: u8, lbl: &[u8]) {
    let kw = if k == b'M' { 9u8 } else { 7u8 };
    rect(api, x, y, kw, 7, COLOR_FILL);
    txt(api, x + 2, y + 5, &[k], COLOR_CLEAR, ALIGN_LEFT);
    txt(api, x + kw as i16 + 2, y + 5, lbl, COLOR_FILL, ALIGN_LEFT);
}

#[inline(never)]
fn find_u16(tbl: &[u16], val: u16, fallback: u8) -> u8 {
    let mut i = 0usize;
    while i < tbl.len() && tbl[i] != val { i += 1; }
    if i < tbl.len() { i as u8 } else { fallback }
}

#[inline(never)]
fn load_from_ch(st: &mut VfoState) {
    let ch = active_ch(st);
    let raw = match st.tone_target {
        1 => ch.rx_subaudible,
        2 => ch.tx_subaudible,
        _ => if ch.rx_subaudible != 0 { ch.rx_subaudible } else { ch.tx_subaudible },
    };
    if raw == 0 {
        st.tone_kind = 0;
        st.tone_idx = 0;
    } else if (raw & SUBAUDIBLE_DCS_FLAG) != 0 {
        st.tone_kind = if (raw & SUBAUDIBLE_DCS_INV_FLAG) != 0 { 3 } else { 2 };
        st.tone_idx = find_u16(&DCS_104, raw & 0x03FF, 0);
    } else {
        st.tone_kind = 1;
        st.tone_idx = find_u16(&CTCSS_50, raw & 0x3FFF, 8);
    }
}

fn encode_current(st: &VfoState) -> u16 {
    if st.tone_kind == 0 {
        0
    } else if st.tone_kind == 1 {
        CTCSS_50[(st.tone_idx as usize).min(49)]
    } else {
        let inv = if st.tone_kind == 3 { SUBAUDIBLE_DCS_INV_FLAG } else { 0 };
        SUBAUDIBLE_DCS_FLAG | inv | DCS_104[(st.tone_idx as usize).min(103)]
    }
}

#[inline(never)]
fn dots(api: &KrxApiTable, mut x: i16, end: i16, y: i16, step: i16, col: u8) {
    while x <= end { rect(api, x, y, 1, 1, col); x += step; }
}

#[inline(never)]
fn render_sheet(api: &KrxApiTable, st: &VfoState) {
    let y0 = 34 + (st.menu_x_q4 >> 4);
    rect(api, 0, y0, 128, 1, COLOR_FILL);
    rect(api, 0, y0 + 1, 128, 30, COLOR_CLEAR);
    // Unified symmetric flared inverted tab (4 px L/R, 1 px T/B padding, concave top + rounded bottom)
    rect(api, 4, y0 + 1, 46, 1, COLOR_FILL);
    rect(api, 5, y0 + 2, 44, 6, COLOR_FILL);
    dots(api, 5, 48, y0 + 7, 43, COLOR_CLEAR);
    txt(api, 28, y0 + 6, b"TONE / DCS", COLOR_CLEAR, ALIGN_CENTER);
    txt(api, 124, y0 + 7, nth_packed_slice(TARGET_NAMES, st.tone_target.min(2)), COLOR_FILL, ALIGN_RIGHT);
    let n = ((st.tick_div >> 4) & 1) as i16;
    let mut i = 0i16;
    while i < 5 {
        let d = if i <= 2 { 2 - i } else { i - 2 };
        rect(api, 9 - n + d, y0 + 12 + i, 2, 1, COLOR_FILL);
        rect(api, 117 + n - d, y0 + 12 + i, 2, 1, COLOR_FILL);
        i += 1;
    }

    let mut tb = [0u8; 10];
    let s: &[u8] = if st.tone_kind == 0 {
        b"OFF (Carrier)"
    } else if st.tone_kind == 1 {
        let hz = CTCSS_50[(st.tone_idx as usize).min(49)];
        let (q, r) = div_rem_10_u16(hz);
        let (q2, d1) = div_rem_10_u16(q);
        let (d3, d2) = div_rem_10_u16(q2);
        tb = [
            b'C', b'T', b' ',
            if d3 > 0 { b'0' + d3 as u8 } else { b' ' },
            b'0' + d2, b'0' + d1, b'.', b'0' + r, b'H', b'z',
        ];
        &tb
    } else {
        let code = DCS_104[(st.tone_idx as usize).min(103)];
        let o2 = ((code >> 6) & 7) as u8;
        let o1 = ((code >> 3) & 7) as u8;
        let o0 = (code & 7) as u8;
        let pol = if st.tone_kind == 3 { b'I' } else { b'N' };
        tb[..8].copy_from_slice(&[b'D', b'C', b'S', b' ', b'0' + o2, b'0' + o1, b'0' + o0, pol]);
        &tb[..8]
    };
    txt(api, 64, y0 + 17, s, COLOR_FILL, ALIGN_CENTER);
    dots(api, 0, 127, y0 + 20, 2, COLOR_FILL);
    const B_X: [i16; 4] = [2, 34, 64, 102];
    const B_K: [u8; 4] = [b'*', b'#', b'0', b'M'];
    const B_L: &[u8] = b"Type\0Dir\0Snif\0Set\0";
    let mut i = 0u8;
    while i < 4 {
        badge(api, B_X[i as usize], y0 + 22, B_K[i as usize], nth_packed_slice(B_L, i));
        i += 1;
    }
}

#[inline(never)]
fn on_key(api: &KrxApiTable, st: &mut VfoState, packed: u8) -> u32 {
    let k = packed & 0x3F;
    let state = (packed >> 6) as u32;
    if state != key::STATE_PRESSED {
        return u32::from(state != key::STATE_HELD || k != key::EXIT);
    }
    let d = nav_dir(k, st.nav_layout, true);
    if d != 0 {
        if st.tone_kind == 0 {
            st.tone_kind = 1;
            st.tone_idx = if d > 0 { 0 } else { 49 };
        } else {
            let lim = if st.tone_kind == 1 { 50u8 } else { 104u8 };
            st.tone_idx = if d > 0 {
                if st.tone_idx + 1 >= lim { 0 } else { st.tone_idx + 1 }
            } else if st.tone_idx == 0 {
                lim - 1
            } else {
                st.tone_idx - 1
            };
        }
        return 1;
    }
    match k {
        key::STAR => {
            st.tone_kind = (st.tone_kind + 1) & 3;
            st.tone_idx = 0;
        }
        key::HASH => {
            st.tone_target = if st.tone_target >= 2 { 0 } else { st.tone_target + 1 };
            load_from_ch(st);
        }
        key::SIDE1 | key::KEY0 => {
            st.sniffing_tone |= 1;
            st.sniffed_ctcss = 0;
            st.ui_mode = UI_VFO;
        }
        key::MENU => {
            let enc = encode_current(st);
            let tgt = st.tone_target;
            let ch = active_ch_mut(st);
            if tgt != 2 { ch.rx_subaudible = enc; }
            if tgt != 1 { ch.tx_subaudible = enc; }
            push_channel_to_radio(api, st, st.active_slot);
            st.dirty_vfo_ticks = 60;
            st.ui_mode = st.nav_prev;
        }
        key::EXIT => {
            st.ui_mode = st.nav_prev;
            st.exit_swallow = 1;
        }
        _ => {}
    }
    1
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    match cmd as u8 {
        CMD_MENU_OPEN => {
            st.tone_target = 0;
            load_from_ch(st);
        }
        CMD_MENU_RENDER => render_sheet(api, st),
        CMD_MENU_KEY => return on_key(api, st, st.op_arg),
        _ => {}
    }
    1
}

krx_entry!(entry);
