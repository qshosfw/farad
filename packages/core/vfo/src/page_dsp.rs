//! P1 v2 Block 17 (`PAGE_DSP`): Native Farad Channel Audio & RF DSP Configurator
//! (Scrambler 2600..3500 Hz, Compander, 4-Way Bandwidth, STE, Roger Beep, Mic Gain, BCLO, TX Lock)
//! with Settings-Style Outline Edit Mode (`ROW_OUTLINE` + arrows) & Fast Key-Hold Repeat.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KrxApiTable, div_rem_10, key, krx_entry,
    nav::{ROW_ARROW_LEFT, ROW_ARROW_RIGHT, ROW_OUTLINE, ROW_SELECTED, ROW_TOGGLE, ROW_TOGGLE_ON, nav_dir},
    nth_packed_slice, prop,
};
use shared::*;

const ITEM_COUNT: u8 = 8;
const TOGGLE_MASK: u8 = (1 << 6) | (1 << 7);
const LABELS: &[u8] =
    b"Scrambler\0Compander\0Bandwidth\0Tail Elim\0Roger Beep\0Mic Gain\0Busy Lock\0TX Inhibit\0";
const SCRAM_NAMES: &[u8] =
    b"Off\02600Hz\02700Hz\02800Hz\02900Hz\03000Hz\03100Hz\03200Hz\03300Hz\03400Hz\03500Hz\0";
const COMP_NAMES: &[u8] = b"Off\0TX Only\0RX Only\0RX+TX\0";
const STE_NAMES: &[u8] = b"Off\055 Hz\0120 deg\0180 deg\0240 deg\0";
const ROGER_NAMES: &[u8] = b"Off\0Classic\0Chirp\0Dual\0";

#[inline(never)]
fn nth(tbl: &'static [u8], i: u8) -> &'static [u8] {
    nth_packed_slice(tbl, i)
}

#[inline(never)]
fn wrap(cur: u8, dir: i8, max: u8) -> u8 {
    if dir < 0 {
        if cur == 0 { max - 1 } else { cur - 1 }
    } else if cur + 1 >= max {
        0
    } else {
        cur + 1
    }
}

#[inline(never)]
fn bw_idx(ch: &ChannelRec) -> u8 {
    if ch.bandwidth_50hz >= 700 { 3 }
    else if ch.bandwidth_50hz >= 400 || (ch.flags & CH_FLAG_WIDE) != 0 { 0 }
    else if ch.bandwidth_50hz > 0 && ch.bandwidth_50hz <= 150 { 2 }
    else { 1 }
}

#[inline(never)]
fn render_dsp(api: &KrxApiTable, st: &VfoState) {
    api.clear();
    let ch = active_ch(st);
    let mut mg_buf = [b' ', b'0', b'd', b'B'];
    let mut row = 0u8;
    while row < 4 {
        let idx = st.dsp_top + row;
        if idx >= ITEM_COUNT {
            break;
        }
        let y = 10 + (row as i16) * 13;
        let is_sel = idx == st.dsp_sel;
        let mut flags = if is_sel { ROW_SELECTED } else { 0 };
        if is_sel && st.menu_editing != 0 {
            flags |= ROW_OUTLINE | ROW_ARROW_LEFT | ROW_ARROW_RIGHT;
        }
        let val: &[u8] = match idx {
            0 => nth(SCRAM_NAMES, if ch.scram_mode == 0 { 0 } else { ch.scram_param.clamp(1, 10) }),
            1 => nth(COMP_NAMES, ch.compand & 3),
            2 => nth(BW_NAMES, bw_idx(ch)),
            3 => nth(STE_NAMES, ch.ste.min(4)),
            4 => nth(ROGER_NAMES, ch.roger & 3),
            5 => {
                let mg = (api.prop_get32(prop::MIC_GAIN) as u8).min(31);
                let (d1, d0) = div_rem_10(mg);
                mg_buf[0] = if d1 > 0 { b'0' + d1 } else { b' ' };
                mg_buf[1] = b'0' + d0;
                &mg_buf
            }
            6 => {
                flags |= ROW_TOGGLE | if (ch.flags & CH_FLAG_BCLO) != 0 { ROW_TOGGLE_ON } else { 0 };
                b""
            }
            _ => {
                flags |= ROW_TOGGLE | if (ch.flags & CH_FLAG_TX_INHIBIT) != 0 { ROW_TOGGLE_ON } else { 0 };
                b""
            }
        };
        api.draw_menu_item(y, nth(LABELS, idx), val, 0xFF, flags);
        row += 1;
    }
    api.draw_scrollbar(125, 10, 52, st.dsp_top as u16, ITEM_COUNT as u16, 4);
    api.commit();
}

#[inline(never)]
fn adjust_dsp(api: &KrxApiTable, st: &mut VfoState, dir: i8) {
    let sel = st.dsp_sel;
    let ch = active_ch_mut(st);
    match sel {
        0 => {
            let cur = if ch.scram_mode == 0 { 0 } else { ch.scram_param.clamp(1, 10) };
            let next = wrap(cur, dir, 11);
            ch.scram_mode = u8::from(next != 0);
            ch.scram_hop = 0;
            ch.scram_param = next;
        }
        1 => ch.compand = wrap(ch.compand & 3, dir, 4),
        2 => {
            const BW_50: [u16; 4] = [500, 250, 125, 800];
            let next = wrap(bw_idx(ch), dir, 4);
            ch.bandwidth_50hz = BW_50[next as usize];
            if next == 0 || next == 3 { ch.flags |= CH_FLAG_WIDE; } else { ch.flags &= !CH_FLAG_WIDE; }
        }
        3 => ch.ste = wrap(ch.ste.min(4), dir, 5),
        4 => ch.roger = wrap(ch.roger & 3, dir, 4),
        5 => {
            ch.mic_gain = wrap(ch.mic_gain.min(31), dir, 32);
            let _ = api.prop_set(prop::MIC_GAIN, ch.mic_gain);
        }
        6 => ch.flags ^= CH_FLAG_BCLO,
        7 => ch.flags ^= CH_FLAG_TX_INHIBIT,
        _ => {}
    }
    push_channel_to_radio(api, st, st.active_slot);
    st.dirty_vfo_ticks = 60;
}

#[inline(never)]
fn on_key(api: &KrxApiTable, st: &mut VfoState, packed: u8) -> u32 {
    let k = packed & 0x3F;
    let state = (packed >> 6) as u32;
    if state == key::STATE_RELEASED {
        return 1;
    }
    if state == key::STATE_HELD {
        return u32::from(k != key::EXIT);
    }
    if state != key::STATE_PRESSED {
        return 1;
    }
    let d = nav_dir(k, st.nav_layout, st.menu_editing != 0);
    if d != 0 {
        if st.menu_editing != 0 || k == key::KEY4 || k == key::KEY6 {
            adjust_dsp(api, st, d);
        } else {
            st.dsp_sel = wrap(st.dsp_sel, d, ITEM_COUNT);
            if st.dsp_sel < st.dsp_top {
                st.dsp_top = st.dsp_sel;
            } else if st.dsp_sel >= st.dsp_top + 4 {
                st.dsp_top = st.dsp_sel - 3;
            }
        }
        return 1;
    }
    match k {
        key::STAR => adjust_dsp(api, st, -1),
        key::MENU | key::KEY5 => {
            if ((TOGGLE_MASK >> st.dsp_sel) & 1) != 0 {
                adjust_dsp(api, st, 1);
            } else {
                st.menu_editing ^= 1;
            }
        }
        key::EXIT => {
            if st.menu_editing != 0 {
                st.menu_editing = 0;
            } else {
                st.ui_mode = st.nav_prev;
                st.exit_swallow = 1;
                queue_blk(st, PAGE_OPS, CMD_OPS_SYNC_SB, 0);
            }
        }
        _ => {}
    }
    1
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    match cmd as u8 {
        CMD_SET_OPEN => {
            st.dsp_sel = 0;
            st.dsp_top = 0;
            st.menu_editing = 0;
            api.set_status_title(b"Audio & DSP");
        }
        CMD_SET_RENDER => render_dsp(api, st),
        CMD_SET_KEY => return on_key(api, st, st.op_arg),
        _ => {}
    }
    1
}

krx_entry!(entry);
