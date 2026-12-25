//! P1 v2 Block 3 (`PAGE_ZONES`): Native Farad Zone Filter Picker (`draw_menu_item`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, div_rem_10, icon, key, krx_entry};
use shared::*;

const ROW_SELECTED: u8 = 1 << 0;

#[inline(never)]
fn render_zones(api: &KrxApiTable, st: &ChState) {
    api.clear();
    let total = 1u8 + st.zone_count.max(1);
    let mut row = 0u8;
    while row < 4 {
        let idx = st.zone_top + row;
        if idx >= total { break; }
        let y = 10 + (row as i16) * 13;
        let flags = if idx == st.zone_sel { ROW_SELECTED } else { 0 };
        let val: &[u8] = if idx == st.active_zone { b"*" } else { b"" };
        if idx == 0 {
            api.draw_menu_item(y, b"All Channels", val, icon::APPS, flags);
        } else {
            let zi = (idx - 1) as usize;
            let mut nlen = 0usize;
            while nlen < 12 && st.zone_names[zi][nlen] != 0 { nlen += 1; }
            if nlen > 0 {
                api.draw_menu_item(y, &st.zone_names[zi][..nlen], val, icon::VFO, flags);
            } else {
                let (d1, d0) = div_rem_10(idx);
                let zb = [b'Z', b'o', b'n', b'e', b' ', if d1 > 0 { b'0' + d1 } else { b' ' }, b'0' + d0];
                api.draw_menu_item(y, &zb, val, icon::VFO, flags);
            }
        }
        row += 1;
    }
    api.draw_scrollbar(125, 10, 52, st.zone_top as u16, total as u16, 4);
    api.commit();
}

#[inline(never)]
fn on_key(api: &KrxApiTable, st: &mut ChState, packed: u8) -> u32 {
    let k = packed & 0x3F;
    let state = (packed >> 6) as u32;
    if state == key::STATE_HELD {
        if k == key::UP || k == key::DOWN {
            st.hold_dir = if k == key::UP { -1 } else { 1 };
            st.hold_key = k;
        }
        return 1;
    }
    if state != key::STATE_PRESSED { return 1; }
    let total = 1u8 + st.zone_count.max(1);
    match k {
        key::UP | key::KEY2 => st.zone_sel = if st.zone_sel == 0 { total - 1 } else { st.zone_sel - 1 },
        key::DOWN | key::KEY8 => st.zone_sel = if st.zone_sel + 1 >= total { 0 } else { st.zone_sel + 1 },
        key::MENU => {
            st.active_zone = st.zone_sel;
            st.view = VIEW_LIST;
            api.set_status_title(b"Channels");
        }
        key::EXIT => {
            st.view = VIEW_LIST;
            st.exit_swallow = 1;
            api.set_status_title(b"Channels");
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
