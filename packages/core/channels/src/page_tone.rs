//! P1 v2 Block 20 (`PAGE_TONE`): Full 50-Tone CTCSS (`67.0..254.1 Hz`) +
//! 104-Code DCS Normal/Inverted (`023N..754I`) Picker for Channel Editor (`TX` / `RX` Tone).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB,
    KrxApiTable, div_rem_10_u16, key, krx_entry, nth_packed_slice,
};
use shared::*;

const CTCSS_50: [u16; 50] = [
    670, 693, 719, 744, 770, 797, 825, 854, 885, 915,
    948, 974, 1000, 1035, 1072, 1109, 1148, 1188, 1230, 1273,
    1318, 1365, 1413, 1462, 1514, 1567, 1598, 1622, 1655, 1679,
    1713, 1738, 1773, 1799, 1835, 1862, 1899, 1928, 1966, 1995,
    2035, 2065, 2107, 2181, 2257, 2291, 2336, 2418, 2503, 2541,
];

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

const KIND_NAMES: &[u8] = b"OFF\0CTCSS\0DCS-N\0DCS-I\0";

#[inline(never)]
fn find_u16(tbl: &[u16], val: u16, fallback: u8) -> u8 {
    let mut i = 0usize;
    while i < tbl.len() && tbl[i] != val { i += 1; }
    if i < tbl.len() { i as u8 } else { fallback }
}

#[inline(always)]
fn pack_state(is_tx: u8, kind: u8, idx: u8) -> u32 {
    (is_tx as u32 & 1) | ((kind as u32 & 3) << 8) | ((idx as u32) << 16)
}

#[inline(never)]
fn open_tone(api: &KrxApiTable, st: &mut ChState, is_tx: u8) {
    let raw = if is_tx != 0 { st.cur.tx_subaudible } else { st.cur.rx_subaudible };
    let (kind, idx) = if raw == 0 {
        (0u8, 0u8)
    } else if (raw & 0x8000) != 0 {
        (if (raw & 0x4000) != 0 { 3 } else { 2 }, find_u16(&DCS_104, raw & 0x03FF, 0))
    } else {
        (1, find_u16(&CTCSS_50, raw & 0x3FFF, 8))
    };
    st.modal_val = pack_state(is_tx, kind, idx);
    st.view = VIEW_TONE;
    st.slide_q4 = 12;
    api.set_status_title(if is_tx != 0 { b"TX Tone" } else { b"RX Tone" });
}

#[inline(never)]
fn encode_tone(kind: u8, idx: u8) -> u16 {
    match kind {
        1 => CTCSS_50[(idx as usize).min(49)],
        2 => 0x8000 | DCS_104[(idx as usize).min(103)],
        3 => 0xC000 | DCS_104[(idx as usize).min(103)],
        _ => 0,
    }
}

#[inline(never)]
fn on_key(api: &KrxApiTable, st: &mut ChState, packed: u8) -> u32 {
    let k = packed & 0x3F;
    if ((packed >> 6) as u32) != key::STATE_PRESSED {
        return u32::from(k != key::EXIT);
    }
    let is_tx = (st.modal_val & 1) as u8;
    let mut kind = ((st.modal_val >> 8) & 3) as u8;
    let mut idx = ((st.modal_val >> 16) & 0xFF) as u8;

    let d = match k {
        key::KEY2 => -1,
        key::KEY8 => 1,
        _ => nav_step(api, k),
    };
    if d != 0 && kind != 0 {
        let lim: u8 = if kind == 1 { 50 } else { 104 };
        idx = if d < 0 {
            if idx == 0 { lim - 1 } else { idx - 1 }
        } else if idx + 1 >= lim {
            0
        } else {
            idx + 1
        };
        st.modal_val = pack_state(is_tx, kind, idx);
        return 1;
    }

    match k {
        key::KEY4 | key::STAR | key::KEY6 | key::HASH => {
            let step = if k == key::KEY4 || k == key::STAR { 3 } else { 1 };
            kind = (kind + step) & 3;
            if kind == 1 && idx >= 50 { idx = 8; }
            if (kind == 2 || kind == 3) && idx >= 104 { idx = 0; }
            st.modal_val = pack_state(is_tx, kind, idx);
        }
        key::MENU | key::EXIT => {
            if k == key::MENU {
                let val = encode_tone(kind, idx);
                if is_tx != 0 { st.cur.tx_subaudible = val; } else { st.cur.rx_subaudible = val; }
                st.edit_dirty = 1;
            } else {
                st.exit_swallow = 1;
            }
            st.view = VIEW_EDIT;
            st.slide_q4 = -12;
            api.set_status_title(b"Edit Channel");
        }
        _ => {}
    }
    1
}

#[inline(never)]
fn render_tone(api: &KrxApiTable, st: &ChState) {
    let is_tx = (st.modal_val & 1) != 0;
    let kind = ((st.modal_val >> 8) & 3) as u8;
    let idx = ((st.modal_val >> 16) & 0xFF) as u8;

    api.draw_rect(5, 11, 118, 50, COLOR_FILL);
    api.fill_rect(5, 11, 118, 9, COLOR_FILL);
    api.draw_text(9, 17, if is_tx { b"TX SUBTONE" } else { b"RX SUBTONE" }, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
    api.draw_text(119, 17, nth_packed_slice(KIND_NAMES, kind), FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_RIGHT);

    let mut vbuf_u = core::mem::MaybeUninit::<[u8; 8]>::uninit();
    let vbuf = unsafe { &mut *vbuf_u.as_mut_ptr() };
    let vslice: &[u8] = match kind {
        0 => b"NONE (OFF)",
        1 => {
            let t = CTCSS_50[(idx as usize).min(49)];
            let (whole, dec) = div_rem_10_u16(t);
            d3(whole, &mut vbuf[0..3], false);
            vbuf[3] = b'.';
            vbuf[4] = b'0' + dec;
            vbuf[5] = b' ';
            vbuf[6] = b'H';
            vbuf[7] = b'z';
            let mut s = 0usize;
            while s < 2 && vbuf[s] == b' ' { s += 1; }
            &vbuf[s..8]
        }
        _ => {
            let c = DCS_104[(idx as usize).min(103)];
            vbuf[0] = b'D';
            vbuf[1] = b'0' + (((c >> 6) & 7) as u8);
            vbuf[2] = b'0' + (((c >> 3) & 7) as u8);
            vbuf[3] = b'0' + ((c & 7) as u8);
            vbuf[4] = if kind == 3 { b'I' } else { b'N' };
            &vbuf[0..5]
        }
    };
    api.draw_text(64, 35, vslice, FONT_MUMATRIX, COLOR_FILL, ALIGN_CENTER);

    api.fill_rect(7, 46, 114, 1, COLOR_FILL);
    api.draw_text(64, 55, b"*:Type  M:Save  EX:Back", FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    match cmd as u8 {
        CMD_RENDER => { render_tone(api, st); 1 }
        CMD_KEY => on_key(api, st, st.op_arg),
        CMD_SUB_ACTION => { open_tone(api, st, st.op_arg); 1 }
        _ => 0,
    }
}

krx_entry!(entry);
