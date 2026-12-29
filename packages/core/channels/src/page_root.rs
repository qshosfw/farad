//! P1 v2 Block 5 (`PAGE_ROOT`): Native Farad Settings-Exact 4-Row `13 px` Memories Root.
//!
//! Full-screen `y = 10..62` `api.draw_menu_item` rows with crisp self-contained 8x8 icons
//! (List, Star, Folder, Spectrum, Bolt, Search, Plus), live counts only on counted buckets,
//! kinetic vertical scroll, hardware `scroll_x` transitions, and zero redundant labels.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    COLOR_CLEAR, COLOR_FILL, COLOR_INVERT, KrxApiTable, icon, key, krx_entry, nth_packed_slice,
};
use shared::*;

const ROOT_COUNT: u8 = 7;
const ROOT_LABELS: &[u8] =
    b"All Memories\0Favorites\0Zones\0Band Presets\0Scan Hits\0Search\0New Channel\0";
const ROOT_GLYPHS: [[u8; 8]; 7] = [
    [0x00, 0xDF, 0x00, 0xDF, 0x00, 0xDF, 0x00, 0x00], // 0: All Memories (list)
    [0x10, 0x10, 0x38, 0xFE, 0x7C, 0x38, 0x6C, 0x44], // 1: Favorites (star)
    [0x70, 0xFF, 0x81, 0x81, 0x81, 0x81, 0xFF, 0x00], // 2: Zones (folder)
    [0x00, 0x10, 0x10, 0x54, 0x54, 0xD6, 0xFE, 0x00], // 3: Band Presets (bars)
    [0x0C, 0x18, 0x30, 0x7E, 0x0C, 0x18, 0x30, 0x20], // 4: Scan Hits (bolt)
    [0x38, 0x44, 0x44, 0x44, 0x38, 0x0C, 0x06, 0x02], // 5: Search (magnifier)
    [0x00, 0x18, 0x18, 0x7E, 0x7E, 0x18, 0x18, 0x00], // 6: New Channel (plus)
];

#[inline(never)]
fn render_root(api: &KrxApiTable, st: &ChState) {
    let mut idx = 0u8;
    while idx < ROOT_COUNT {
        let y = 10 + (idx as i16) * 13 - st.cur_y;
        if y >= -2 && y < 64 {
            let is_sel = idx == st.hub_sel;
            let flags = u8::from(is_sel) | (1 << 1);
            let mut cbuf = [b' '; 4];
            let val: &[u8] = if idx < 3 {
                let cnt = if idx == 0 { st.ch_total } else if idx == 1 { st.fav_count } else { st.zone_count as u16 };
                d3(cnt, &mut cbuf[0..3], false);
                let mut s = 0usize;
                while s < 2 && cbuf[s] == b' ' { s += 1; }
                &cbuf[s..3]
            } else {
                b""
            };
            api.draw_menu_item(y, nth_packed_slice(ROOT_LABELS, idx), val, icon::CH, flags);
            if y >= 7 && y + 10 <= 64 {
                api.fill_rect(5, y + 2, 8, 8, if is_sel { COLOR_FILL } else { COLOR_CLEAR });
                api.draw_bitmap_color(
                    5,
                    y + 2,
                    8,
                    8,
                    &ROOT_GLYPHS[idx as usize],
                    if is_sel { COLOR_INVERT } else { COLOR_FILL },
                );
            }
        }
        idx += 1;
    }

    api.fill_rect(0, 0, 128, 9, COLOR_CLEAR);
    api.draw_scrollbar(126, 9, 53, st.cur_y.max(0) as u16, (ROOT_COUNT as u16) * 13, 52);
}

#[inline(never)]
fn open_root_item(api: &KrxApiTable, st: &mut ChState) {
    st.sel = 0; st.top = 0; st.cur_y = 0; st.target_y = 0;
    st.search_len = 0; st.slide_q4 = 12;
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
        st.slide_q4 = 12;
        st.view = VIEW_LIST;
        queue_blk(st, PAGE_IO, CMD_IO_SCAN, 0);
        queue_blk(st, PAGE_LIST_HUD, CMD_KEY, 0);
        return 1;
    }
    let d = nav_step(api, k);
    if d != 0 {
        let wrap = st.hold_dir == 0;
        st.hub_sel = if d < 0 {
            if st.hub_sel == 0 { if wrap { ROOT_COUNT - 1 } else { 0 } } else { st.hub_sel - 1 }
        } else if st.hub_sel + 1 >= ROOT_COUNT {
            if wrap { 0 } else { ROOT_COUNT - 1 }
        } else {
            st.hub_sel + 1
        };
    } else {
        match k {
            key::MENU => open_root_item(api, st),
            key::STAR => queue_blk(st, PAGE_LIST_CTRL, CMD_KEY, key::STAR | ((key::STATE_PRESSED as u8) << 6)),
            key::HASH | key::F => queue_blk(st, PAGE_STORE, CMD_STO_ADD_VFO, 0),
            key::EXIT => return 0,
            _ => {}
        }
    }
    if st.hub_sel < st.hub_top { st.hub_top = st.hub_sel; }
    else if st.hub_sel >= st.hub_top + 4 { st.hub_top = st.hub_sel - 3; }
    st.target_y = (st.hub_top as i16) * 13;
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
