//! P1 v2 Block 15 (`PAGE_ZONES`): Native Farad 4-Row Zone & Favorites Manager.
//! Uses `api.draw_menu_item` + official `sys_icons.icn` icons (`5`/`#` = New Zone, `7` = Rename).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, div_rem_10, icon, key, krx_entry};
use shared::*;

const ROW_SELECTED: u8 = 1 << 0;
const ROW_CHEVRON: u8 = 1 << 1;

#[inline(never)]
fn render_zones(api: &KrxApiTable, st: &mut ChState) {
    api.clear();
    let total = 2u8 + st.zone_count;
    let mut row = 0u8;
    while row < 4 {
        let idx = st.zone_top + row;
        if idx >= total { break; }
        let y = 10 + (row as i16) * 13;
        let is_sel = idx == st.zone_sel;
        let target_f = if idx < 2 { idx } else { FILTER_ZONE_BASE + (idx - 2) };
        let is_act = target_f == st.filter;
        let flags = if is_sel { ROW_SELECTED | ROW_CHEVRON } else { 0 };

        let ico = match idx {
            0 => icon::VFO,
            1 => icon::STAR,
            _ => icon::APPS,
        };
        let count: u16 = match idx {
            0 => st.ch_total,
            1 => st.fav_count,
            _ => st.zone_counts[(idx - 2) as usize],
        };

        let mut cbuf = [b' '; 4];
        d3(count, &mut cbuf[0..3], false);
        let mut s = 0usize;
        while s < 2 && cbuf[s] == b' ' { s += 1; }
        let vlen = if is_act { cbuf[3] = b'*'; 4 - s } else { 3 - s };

        if idx == 0 {
            api.draw_menu_item(y, b"All Memories", &cbuf[s..s + vlen], ico, flags);
        } else if idx == 1 {
            api.draw_menu_item(y, b"Favorites", &cbuf[s..s + vlen], ico, flags);
        } else {
            let zi = (idx - 2) as usize;
            let nl = name_len(&st.zone_names[zi]);
            if nl > 0 {
                api.draw_menu_item(y, &st.zone_names[zi][..nl], &cbuf[s..s + vlen], ico, flags);
            } else {
                let (d1, d0) = div_rem_10(idx - 1);
                let zb = [b'Z', b'o', b'n', b'e', b' ', if d1 > 0 { b'0' + d1 } else { b' ' }, b'0' + d0];
                api.draw_menu_item(y, &zb, &cbuf[s..s + vlen], ico, flags);
            }
        }
        row += 1;
    }

    if total > 4 {
        api.draw_scrollbar(126, 9, 53, st.zone_top as u16, total as u16, 4);
    }
    api.commit();
}

#[inline(never)]
fn on_key(api: &KrxApiTable, st: &mut ChState, packed: u8) -> u32 {
    let k = packed & 0x3F;
    if ((packed >> 6) as u32) != key::STATE_PRESSED { return u32::from(k != key::EXIT); }
    let total = 2u8 + st.zone_count;
    match k {
        key::UP | key::KEY2 => st.zone_sel = if st.zone_sel == 0 { total - 1 } else { st.zone_sel - 1 },
        key::DOWN | key::KEY8 => st.zone_sel = if st.zone_sel + 1 >= total { 0 } else { st.zone_sel + 1 },
        key::KEY5 | key::HASH => queue_blk(st, PAGE_TEXT_IPC, CMD_SUB_ACTION, MODAL_ADD_ZONE),
        key::KEY7 if st.zone_sel >= 2 => queue_blk(st, PAGE_TEXT_IPC, CMD_SUB_ACTION, MODAL_RENAME_ZONE),
        key::MENU => {
            st.filter = if st.zone_sel < 2 { st.zone_sel } else { FILTER_ZONE_BASE + (st.zone_sel - 2) };
            st.sel = 0;
            st.top = 0;
            st.search_len = 0;
            st.view = VIEW_LIST;
            queue_blk(st, PAGE_IO, CMD_IO_SCAN, 0);
        }
        key::EXIT => {
            st.view = VIEW_LIST;
            st.exit_swallow = 1;
            queue_blk(st, PAGE_IO, CMD_IO_SCAN, 0);
        }
        _ => {}
    }
    if st.zone_sel < st.zone_top { st.zone_top = st.zone_sel; }
    else if st.zone_sel >= st.zone_top + 4 { st.zone_top = st.zone_sel - 3; }
    1
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    match cmd as u8 {
        CMD_RENDER => { render_zones(api, st); 1 }
        CMD_KEY => on_key(api, st, st.op_arg),
        _ => 0,
    }
}

krx_entry!(entry);
