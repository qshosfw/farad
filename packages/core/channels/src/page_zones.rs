//! P1 v2 Block 15 (`PAGE_ZONES`): Native Farad 4-Row Zone & Favorites Manager.
//! Uses `api.draw_menu_item` + official `sys_icons.icn` icons (`5`/`#` = New Zone, `7` = Rename).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    COLOR_CLEAR, KRX_WIDGET_MENU_ITEM, KrxApiTable, KrxWidget, Op, div_rem_10, icon, key,
    krx_entry, util::{draw_key_code_badge, draw_key_code_badge_right},
};
use shared::*;

const ROW_SELECTED: u8 = 1 << 0;
const ROW_CHEVRON: u8 = 1 << 1;

#[inline(never)]
fn render_zones(api: &KrxApiTable, st: &mut ChState) {
    let total = 2u8 + st.zone_count;
    let sx = st.slide_q4 >> 4;
    let mut idx = 0u8;
    while idx < total {
        let y = 10 + (idx as i16) * 11 - st.cur_y;
        if y >= 0 && y < 55 {
            let is_sel = idx == st.zone_sel;
            let target_f = if idx < 2 { idx } else { FILTER_ZONE_BASE + (idx - 2) };
            let is_act = target_f == st.filter;
            let flags = if is_sel { ROW_SELECTED | ROW_CHEVRON } else { ROW_CHEVRON };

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

            let mut ztmp = [b' '; 7];
            let lbl: &[u8] = if idx == 0 {
                b"All Memories"
            } else if idx == 1 {
                b"Favorites"
            } else {
                let zi = (idx - 2) as usize;
                let nl = name_len(&st.zone_names[zi]);
                if nl > 0 {
                    &st.zone_names[zi][..nl]
                } else {
                    let (d1, d0) = div_rem_10(idx - 1);
                    ztmp = [b'Z', b'o', b'n', b'e', b' ', if d1 > 0 { b'0' + d1 } else { b' ' }, b'0' + d0];
                    &ztmp
                }
            };
            let w = KrxWidget {
                x: 2 + sx, y, w: 120, h: 11, a: flags, b: ico, extra: 0, _pad: [0; 2],
                p0: lbl.as_ptr(), len0: lbl.len() as u16,
                p1: cbuf[s..].as_ptr(), len1: vlen as u16,
            };
            let _ = api.call_op(Op::UiWidget, KRX_WIDGET_MENU_ITEM as usize, (&w as *const KrxWidget) as usize, 0);
        }
        idx += 1;
    }

    api.fill_rect(0, 0, 128, 9, COLOR_CLEAR);
    api.fill_rect(0, 55, 128, 9, COLOR_CLEAR);
    if total > 4 {
        api.draw_scrollbar(125, 10, 44, st.cur_y.max(0) as u16, (total as u16) * 11, 44);
    }
    draw_key_code_badge(api, 2, 56, key::HASH, b"+Zone");
    draw_key_code_badge(api, 52, 56, key::KEY7, b"Ren");
    draw_key_code_badge_right(api, 126, 56, key::MENU, b"Open");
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
            st.sel = 0; st.top = 0; st.cur_y = 0; st.target_y = 0;
            st.search_len = 0;
            st.slide_q4 = 20 << 4;
            st.view = VIEW_LIST;
            queue_blk(st, PAGE_IO, CMD_IO_SCAN, 0);
            queue_blk(st, PAGE_LIST_HUD, CMD_KEY, 0);
        }
        key::EXIT => {
            st.view = VIEW_HUB;
            st.cur_y = (st.hub_top as i16) * 11;
            st.target_y = st.cur_y;
            st.slide_q4 = -(20 << 4);
            st.exit_swallow = 1;
            api.set_status_title(b"Memories");
        }
        _ => {}
    }
    if st.zone_sel < st.zone_top { st.zone_top = st.zone_sel; }
    else if st.zone_sel >= st.zone_top + 4 { st.zone_top = st.zone_sel - 3; }
    st.target_y = (st.zone_top as i16) * 11;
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
