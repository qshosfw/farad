//! P1 v2 Block 5 (`PAGE_ROOT`): Explorer-Surpassing Native Farad Memories Root UI.
//!
//! 4 crisp `KRX_WIDGET_MENU_ITEM` rows (11 px pitch, `y = 10..54`) with official `sys_icons.icn`
//! icons, live memory/favorite/zone counts, chevrons, scrollbar (`x = 125`), and clean Explorer-style
//! bottom keycap softbar (`y = 56`: `[*]` Filter · `[#]` +VFO · `[M]` Open).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    COLOR_CLEAR, KRX_WIDGET_MENU_ITEM, KrxApiTable, KrxWidget, Op, icon, key, krx_entry,
    nth_packed_slice, util::{draw_key_code_badge, draw_key_code_badge_right},
};
use shared::*;

const ROOT_COUNT: u8 = 7;
const ROOT_LABELS: &[u8] =
    b"All Memories\0Favorites\0Zones\0Repeaters\0Band Presets\0Scan Hits\0New Channel\0";
const ROOT_ICONS: [u8; 7] = [
    icon::VFO,
    icon::STAR,
    icon::APPS,
    icon::SIGNAL,
    icon::SPECTRUM,
    icon::SCAN,
    icon::EDIT,
];
const ROOT_VALS: &[u8] = b"+/-\0Bands\0Log\0+Add\0";

#[inline(never)]
fn render_root(api: &KrxApiTable, st: &ChState) {
    api.set_status_title(b"Memories");
    api.clear();

    let mut row = 0u8;
    while row < 4 {
        let idx = st.hub_top + row;
        if idx >= ROOT_COUNT { break; }
        let y = 10 + (row as i16) * 11;
        let is_sel = idx == st.hub_sel;
        let flags = u8::from(is_sel) | (1 << 1); // selected + chevron

        let mut cbuf = [b' '; 4];
        let val: &[u8] = if idx < 3 {
            let cnt = if idx == 0 { st.ch_total } else if idx == 1 { st.fav_count } else { st.zone_count as u16 };
            d3(cnt, &mut cbuf[0..3], false);
            let mut s = 0usize;
            while s < 2 && cbuf[s] == b' ' { s += 1; }
            &cbuf[s..3]
        } else {
            nth_packed_slice(ROOT_VALS, idx - 3)
        };
        let lbl = nth_packed_slice(ROOT_LABELS, idx);
        let w = KrxWidget {
            x: 2,
            y,
            w: 120,
            h: 11,
            a: flags,
            b: unsafe { *ROOT_ICONS.get_unchecked(idx as usize) },
            extra: 0,
            _pad: [0; 2],
            p0: lbl.as_ptr(),
            len0: lbl.len() as u16,
            p1: val.as_ptr(),
            len1: val.len() as u16,
        };
        let _ = api.call_op(Op::UiWidget, KRX_WIDGET_MENU_ITEM as usize, (&w as *const KrxWidget) as usize, 0);
        row += 1;
    }

    api.fill_rect(0, 55, 128, 9, COLOR_CLEAR);
    api.draw_scrollbar(125, 10, 44, st.hub_top as u16, ROOT_COUNT as u16, 4);
    draw_key_code_badge(api, 2, 56, key::STAR, b"Filter");
    draw_key_code_badge(api, 48, 56, key::HASH, b"+VFO");
    draw_key_code_badge_right(api, 126, 56, key::MENU, b"Open");
    api.commit();
}

#[inline(never)]
fn open_root_item(api: &KrxApiTable, st: &mut ChState) {
    st.sel = 0;
    st.top = 0;
    st.search_len = 0;
    match st.hub_sel {
        0 => {
            st.filter = FILTER_ALL;
            st.view = VIEW_LIST;
            queue_blk(st, PAGE_IO, CMD_IO_SCAN, 0);
        }
        1 => {
            st.filter = FILTER_FAVS;
            st.view = VIEW_LIST;
            queue_blk(st, PAGE_IO, CMD_IO_SCAN, 0);
        }
        2 => {
            st.view = VIEW_ZONES;
            st.zone_sel = 0;
            st.zone_top = 0;
            api.set_status_title(b"Zones");
        }
        3 => {
            st.filter = FILTER_SPLIT;
            st.view = VIEW_LIST;
            queue_blk(st, PAGE_IO, CMD_IO_SCAN, 0);
        }
        4 => {
            st.view = VIEW_BANDS;
            api.set_status_title(b"Band Presets");
        }
        5 => {
            st.view = VIEW_HITS;
            api.set_status_title(b"Scan Hits");
        }
        _ => {
            st.view = VIEW_WIZARD;
            st.wiz_step = 0;
            st.wiz_sub = 0;
            st.slide_q4 = 24 << 4;
            queue_blk(st, PAGE_WIZARD_CTRL, CMD_SUB_ACTION, 0);
            api.set_status_title(b"New Channel");
        }
    }
}

#[inline(always)]
fn digit_of(k: u8) -> u8 {
    match k {
        key::KEY0 => b'0', key::KEY1 => b'1', key::KEY2 => b'2', key::KEY3 => b'3', key::KEY4 => b'4',
        key::KEY5 => b'5', key::KEY6 => b'6', key::KEY7 => b'7', key::KEY8 => b'8', key::KEY9 => b'9',
        _ => 0,
    }
}

fn on_key(api: &KrxApiTable, st: &mut ChState, packed: u8) -> u32 {
    let k = packed & 0x3F;
    if ((packed >> 6) as u32) != key::STATE_PRESSED { return u32::from(k != key::EXIT); }
    let dig = digit_of(k);
    if dig != 0 {
        st.filter = FILTER_ALL;
        st.search_buf[0] = dig;
        st.search_len = 1;
        st.sel = 0;
        st.top = 0;
        st.view = VIEW_LIST;
        queue_blk(st, PAGE_IO, CMD_IO_SCAN, 0);
        return 1;
    }
    match k {
        key::UP => st.hub_sel = if st.hub_sel == 0 { ROOT_COUNT - 1 } else { st.hub_sel - 1 },
        key::DOWN => st.hub_sel = if st.hub_sel + 1 >= ROOT_COUNT { 0 } else { st.hub_sel + 1 },
        key::MENU => open_root_item(api, st),
        key::STAR => queue_blk(st, PAGE_LIST_CTRL, CMD_KEY, key::STAR | ((key::STATE_PRESSED as u8) << 6)),
        key::HASH => queue_blk(st, PAGE_STORE, CMD_STO_ADD_VFO, 0),
        key::EXIT => return 0,
        _ => {}
    }
    if st.hub_sel < st.hub_top { st.hub_top = st.hub_sel; }
    else if st.hub_sel >= st.hub_top + 4 { st.hub_top = st.hub_sel - 3; }
    1
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    match cmd as u8 {
        CMD_RENDER => { render_root(api, st); 1 }
        CMD_KEY => on_key(api, st, st.op_arg),
        _ => 0,
    }
}

krx_entry!(entry);
