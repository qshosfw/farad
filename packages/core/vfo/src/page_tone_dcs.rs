//! P1 v2 Block 16 (`PAGE_TONE_DCS`): Full 50-Tone CTCSS (`67.0..254.1 Hz`) +
//! Full 104-Code DCS Normal/Inverted (`023N..754I`) with `Both`/`RX`/`TX` Split & Live Sniffer.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    div_rem_10, div_rem_10_u16, key, krx_entry, nth_packed_slice,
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
        let code = raw & 0x03FF;
        let mut i = 0usize;
        while i < 104 && DCS_104[i] != code { i += 1; }
        st.tone_idx = if i < 104 { i as u8 } else { 0 };
    } else {
        st.tone_kind = 1;
        let hz = raw & 0x3FFF;
        let mut i = 0usize;
        while i < 50 && CTCSS_50[i] != hz { i += 1; }
        st.tone_idx = if i < 50 { i as u8 } else { 8 };
    }
}

#[inline(never)]
fn encode_current(st: &VfoState) -> u16 {
    match st.tone_kind {
        1 => CTCSS_50[(st.tone_idx as usize).min(49)],
        2 => SUBAUDIBLE_DCS_FLAG | DCS_104[(st.tone_idx as usize).min(103)],
        3 => SUBAUDIBLE_DCS_FLAG | SUBAUDIBLE_DCS_INV_FLAG | DCS_104[(st.tone_idx as usize).min(103)],
        _ => 0,
    }
}

#[inline(never)]
fn render_sheet(api: &KrxApiTable, st: &VfoState) {
    let dy = (st.menu_x_q4 >> 4).clamp(0, 30);
    let y0 = 34 + dy;
    rect(api, 0, y0, 128, 1, COLOR_FILL);
    rect(api, 0, y0 + 1, 128, 30, COLOR_CLEAR);
    // Flared upside-down hanging tab fused organically into y0 divider.
    rect(api, 5, y0 + 1, 44, 8, COLOR_FILL);
    rect(api, 4, y0 + 1, 1, 1, COLOR_FILL);
    rect(api, 49, y0 + 1, 1, 1, COLOR_FILL);
    rect(api, 5, y0 + 8, 1, 1, COLOR_CLEAR);
    rect(api, 48, y0 + 8, 1, 1, COLOR_CLEAR);
    txt(api, 27, y0 + 6, b"TONE / DCS", COLOR_CLEAR, ALIGN_CENTER);
    txt(api, 124, y0 + 7, nth_packed_slice(TARGET_NAMES, st.tone_target.min(2)), COLOR_FILL, ALIGN_RIGHT);
    let n = ((st.tick_div >> 4) & 1) as i16;
    let mut i = 0i16;
    while i < 5 {
        let d = (i - 2).abs();
        rect(api, 9 - n + d, y0 + 12 + i, 2, 1, COLOR_FILL);
        rect(api, 117 + n - d, y0 + 12 + i, 2, 1, COLOR_FILL);
        i += 1;
    }

    if st.tone_kind == 0 {
        txt(api, 64, y0 + 17, b"OFF (Carrier)", COLOR_FILL, ALIGN_CENTER);
    } else if st.tone_kind == 1 {
        let hz = CTCSS_50[(st.tone_idx as usize).min(49)];
        let (q, r) = div_rem_10_u16(hz);
        let (q2, d1) = div_rem_10_u16(q);
        let (d3, d2) = div_rem_10(q2 as u8);
        let tb = [
            b'C', b'T', b' ',
            if d3 > 0 { b'0' + d3 } else { b' ' },
            b'0' + d2, b'0' + d1, b'.', b'0' + r, b'H', b'z',
        ];
        txt(api, 64, y0 + 17, &tb, COLOR_FILL, ALIGN_CENTER);
    } else {
        let code = DCS_104[(st.tone_idx as usize).min(103)];
        let o2 = ((code >> 6) & 7) as u8;
        let o1 = ((code >> 3) & 7) as u8;
        let o0 = (code & 7) as u8;
        let pol = if st.tone_kind == 3 { b'I' } else { b'N' };
        let tb = [b'D', b'C', b'S', b' ', b'0' + o2, b'0' + o1, b'0' + o0, pol];
        txt(api, 64, y0 + 17, &tb, COLOR_FILL, ALIGN_CENTER);
    }
    let mut dx = 0i16;
    while dx < 128 {
        rect(api, dx, y0 + 20, 1, 1, COLOR_FILL);
        dx += 2;
    }
    badge(api, 3, y0 + 22, b'*', b"Type");
    badge(api, 40, y0 + 22, b'#', b"RX/TX");
    badge(api, 102, y0 + 22, b'M', b"Set");
}

#[inline(never)]
fn on_key(api: &KrxApiTable, st: &mut VfoState, packed: u8) -> u32 {
    let k = packed & 0x3F;
    let state = (packed >> 6) as u32;
    if state == key::STATE_RELEASED { return 1; }
    if state == key::STATE_HELD {
        if k == key::EXIT { return 0; }
        if k == key::UP || k == key::DOWN || k == key::KEY4 || k == key::KEY6 {
            st.hold_dir = if k == key::UP || k == key::KEY6 { 1 } else { -1 };
            st.hold_key = k;
        }
        return 1;
    }
    if state != key::STATE_PRESSED { return 1; }
    match k {
        key::UP | key::KEY6 => {
            if st.tone_kind == 0 { st.tone_kind = 1; st.tone_idx = 0; }
            else {
                let lim = if st.tone_kind == 1 { 50u8 } else { 104u8 };
                st.tone_idx = if st.tone_idx + 1 >= lim { 0 } else { st.tone_idx + 1 };
            }
        }
        key::DOWN | key::KEY4 => {
            if st.tone_kind == 0 { st.tone_kind = 1; st.tone_idx = 49; }
            else {
                let lim = if st.tone_kind == 1 { 50u8 } else { 104u8 };
                st.tone_idx = if st.tone_idx == 0 { lim - 1 } else { st.tone_idx - 1 };
            }
        }
        key::STAR => {
            st.tone_kind = (st.tone_kind + 1) & 3;
            st.tone_idx = 0;
        }
        key::HASH => {
            st.tone_target = if st.tone_target >= 2 { 0 } else { st.tone_target + 1 };
            load_from_ch(st);
        }
        key::SIDE1 => {
            st.sniffing_tone = 1;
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
