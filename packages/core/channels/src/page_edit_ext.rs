//! P1 v2 Block 21 (`PAGE_EDIT_EXT`): Channel Editor Rows `12..=23`
//! (Squelch, Zone, Scrambler, Compander, Roger, STE, Mic Gain, Skip, TX Lock, BCLO, Reverse, Delete).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry, nth_packed_slice};
use shared::*;

const ROW_CHEVRON: u8 = 1 << 1;
const ROW_OUTLINE: u8 = 1 << 2;
const ROW_TOGGLE: u8 = 1 << 3;
const ROW_TOGGLE_ON: u8 = 1 << 4;
const ROW_ARROW_LEFT: u8 = 1 << 5;
const ROW_ARROW_RIGHT: u8 = 1 << 6;

const LABELS: &[u8] = b"Squelch\0Zone\0Scrambler\0Compander\0Roger\0STE\0Mic Gain\0Scan Skip\0TX Lock\0BCLO\0Reverse\0Delete\0";
const TOGGLE_BITS: [u16; 4] = [CH_FLAG_SKIP, CH_FLAG_TX_INHIBIT, CH_FLAG_BCLO, CH_FLAG_REVERSE];

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    if cmd as u8 == CMD_SUB_ACTION {
        if st.op_arg != 0 {
            st.filter = FILTER_ALL;
            st.sel = st.sel.min(st.ch_total.saturating_sub(1));
            st.cur_phys = st.sel;
            st.view = VIEW_EDIT;
            st.edit_sel = 0;
            st.edit_top = 0;
            api.set_status_title(b"Edit Channel");
            queue_blk(st, PAGE_IO, CMD_IO_LOAD_CUR, 0);
        } else if st.sel == 2 {
            st.sel = 0;
            st.view = VIEW_WIZARD;
            st.slide_q4 = 12;
            api.set_status_title(b"New Channel");
            queue_blk(st, PAGE_WIZARD_CTRL, CMD_SUB_ACTION, 0);
        } else {
            st.sel = 0;
            api.set_status_title(b"Memories");
        }
        return 1;
    }
    let ch = &st.cur;

    let zi = ch_zone_idx(ch);
    let zn_len = if zi < st.zone_count { name_len(&st.zone_names[zi as usize]) } else { 0 };
    let z1 = zi + 1;
    let zfallback = [b'Z', if z1 >= 10 { b'1' } else { b'0' }, b'0' + if z1 >= 10 { z1 - 10 } else { z1 }];
    let zone_lbl: &[u8] = if zn_len > 0 { &st.zone_names[zi as usize][..zn_len.min(8)] } else { &zfallback };

    let mut nb_u = core::mem::MaybeUninit::<[u8; 2]>::uninit();
    let mut row = 0u8;
    while row < 4 {
        let idx = st.edit_top + row;
        if idx >= 24 { break; }
        if idx < 12 {
            row += 1;
            continue;
        }
        let sub = idx - 12;
        let y = 10 + (row as i16) * 13;
        let is_sel = idx == st.edit_sel;
        let mut flags = u8::from(is_sel);
        if matches!(sub, 1 | 3 | 4 | 5) {
            flags |= ROW_CHEVRON;
        } else if is_sel && matches!(sub, 0 | 2 | 6) {
            flags |= ROW_OUTLINE;
            let (cur_v, max_v) = match sub {
                0 => (ch.squelch_level, 9u8),
                2 => (ch.scram_mode, 10u8),
                _ => (ch.mic_gain, 5u8),
            };
            if cur_v > 0 { flags |= ROW_ARROW_LEFT; }
            if cur_v < max_v { flags |= ROW_ARROW_RIGHT; }
        }
        let nb = unsafe { &mut *nb_u.as_mut_ptr() };
        let val: &[u8] = match sub {
            0 => { nb[0] = b'0' + ch.squelch_level.min(9); &nb[..1] }
            1 => zone_lbl,
            2 => if ch.scram_mode == 0 {
                b"Off"
            } else if ch.scram_mode >= 10 {
                b"10"
            } else {
                nb[0] = b'0' + ch.scram_mode; &nb[..1]
            },
            3 => nth_packed_slice(COMP_NAMES, ch.compand.min(3)),
            4 => nth_packed_slice(ROGER_NAMES, ch.roger.min(3)),
            5 => nth_packed_slice(STE_NAMES, ch.ste.min(4)),
            6 => if ch.mic_gain == 0 { b"Auto" } else { nb[0] = b'+'; nb[1] = b'0' + ch.mic_gain.min(5); &nb[..2] }
            7..=10 => {
                let bit = unsafe { *TOGGLE_BITS.get_unchecked((sub - 7) as usize) };
                flags |= ROW_TOGGLE | if (ch.flags & bit) != 0 { ROW_TOGGLE_ON } else { 0 };
                b""
            }
            _ => b"Delete",
        };
        api.draw_menu_item(y, nth_packed_slice(LABELS, sub), val, 0xFF, flags);
        row += 1;
    }
    1
}

krx_entry!(entry);
