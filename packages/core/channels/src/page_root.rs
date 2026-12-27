//! P1 v2 Block 5 (`PAGE_ROOT`): Explorer-Surpassing Native Farad Memories Root UI.
//!
//! Smooth kinetic-scrolling 4-row `KRX_WIDGET_MENU_ITEM` list (`h = 11`, `y = 10..54`) with
//! official `sys_icons.icn` icons, live counts, horizontal `slide_q4` transitions, and clean
//! bottom keycap softbar (`[*] Filter · [#] +VFO · [M] Open`). Zero `api.commit()` flicker.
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
    b"All Memories\0Favorites\0Zones\0Band Presets\0Scan Hits\0Search\0New Channel\0";
const ROOT_ICONS: [u8; 7] = [
    icon::VFO,
    icon::STAR,
    icon::APPS,
    icon::SPECTRUM,
    icon::SIGNAL,
    icon::SCAN,
    icon::EDIT,
];
const ROOT_VALS: &[u8] = b"Bands\0Log\0Find\0+Add\0";

#[inline(never)]
fn render_root(api: &KrxApiTable, st: &ChState) {
    let sx = st.slide_q4 >> 4;
    let mut idx = 0u8;
    while idx < ROOT_COUNT {
        let y = 10 + (idx as i16) * 11 - st.cur_y;
        if y >= 0 && y < 55 {
            let flags = u8::from(idx == st.hub_sel) | (1 << 1);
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
                x: 2 + sx, y, w: 120, h: 11, a: flags,
                b: unsafe { *ROOT_ICONS.get_unchecked(idx as usize) },
                extra: 0, _pad: [0; 2],
                p0: lbl.as_ptr(), len0: lbl.len() as u16,
                p1: val.as_ptr(), len1: val.len() as u16,
            };
            let _ = api.call_op(Op::UiWidget, KRX_WIDGET_MENU_ITEM as usize, (&w as *const KrxWidget) as usize, 0);
        }
        idx += 1;
    }

    api.fill_rect(0, 0, 128, 9, COLOR_CLEAR);
    api.fill_rect(0, 55, 128, 9, COLOR_CLEAR);
    api.draw_scrollbar(125, 10, 44, st.cur_y.max(0) as u16, (ROOT_COUNT as u16) * 11, 44);
    draw_key_code_badge(api, 2, 56, key::STAR, b"Filter");
    draw_key_code_badge(api, 48, 56, key::HASH, b"+VFO");
    draw_key_code_badge_right(api, 126, 56, key::MENU, b"Open");
}

#[inline(never)]
fn open_root_item(api: &KrxApiTable, st: &mut ChState) {
    st.sel = 0; st.top = 0; st.cur_y = 0; st.target_y = 0;
    st.search_len = 0; st.slide_q4 = 20 << 4;
    match st.hub_sel {
        0 | 1 => {
            st.filter = st.hub_sel;
            st.view = VIEW_LIST;
            queue_blk(st, PAGE_IO, CMD_IO_SCAN, 0);
            queue_blk(st, PAGE_LIST_HUD, CMD_KEY, 0);
        }
        2 => { st.view = VIEW_ZONES; st.zone_sel = 0; st.zone_top = 0; api.set_status_title(b"Zones"); }
        3 => { st.view = VIEW_BANDS; st.band_sel = 0; st.band_top = 0; api.set_status_title(b"Band Presets"); }
        4 => { st.view = VIEW_HITS; st.hit_sel = 0; st.hit_top = 0; api.set_status_title(b"Scan Hits"); }
        5 => { st.filter = FILTER_ALL; st.view = VIEW_LIST; queue_blk(st, PAGE_TEXT_IPC, CMD_SUB_ACTION, MODAL_SEARCH); }
        _ => {
            st.view = VIEW_WIZARD; st.wiz_step = 0; st.wiz_sub = 0;
            queue_blk(st, PAGE_WIZARD_CTRL, CMD_SUB_ACTION, 0);
            api.set_status_title(b"New Channel");
        }
    }
}

fn on_key(api: &KrxApiTable, st: &mut ChState, packed: u8) -> u32 {
    let k = packed & 0x3F;
    if ((packed >> 6) as u32) != key::STATE_PRESSED { return u32::from(k != key::EXIT); }
    if k >= key::KEY0 && k <= key::KEY9 {
        st.filter = FILTER_ALL;
        st.search_buf[0] = b'0' + (k - key::KEY0);
        st.search_len = 1;
        st.sel = 0; st.top = 0; st.cur_y = 0; st.target_y = 0;
        st.slide_q4 = 20 << 4;
        st.view = VIEW_LIST;
        queue_blk(st, PAGE_IO, CMD_IO_SCAN, 0);
        queue_blk(st, PAGE_LIST_HUD, CMD_KEY, 0);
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
    st.target_y = (st.hub_top as i16) * 11;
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
