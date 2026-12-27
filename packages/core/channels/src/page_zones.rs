//! P1 v2 Block 4 (`PAGE_ZONES`): Zone & Favorites Filter Manager with Live Channel Counts,
//! Custom Icons, Create Zone (`[5]`/`[#]`) & Rename Zone (`[7]`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, div_rem_10, key,
    krx_entry,
};
use shared::*;

const Z_ICONS: [[u8; 8]; 3] = [
    [0x08, 0x08, 0x2A, 0x1C, 0x7F, 0x1C, 0x2A, 0x08], // All
    [0x10, 0x10, 0x38, 0xFE, 0x7C, 0x38, 0x6C, 0x44], // Star
    [0x08, 0x14, 0x22, 0x2A, 0x49, 0x55, 0x80, 0xFF], // Zone
];

#[inline(never)]
fn render_zones(api: &KrxApiTable, st: &mut ChState) {
    api.clear();
    let total = FILTER_ZONE_BASE + st.zone_count;
    let mut row = 0u8;
    while row < 3 {
        let idx = st.zone_top + row;
        if idx >= total { break; }
        let y = 19 + (row as i16) * 11;
        let is_sel = idx == st.zone_sel;
        let is_act = idx == st.filter;
        let fg = if is_sel { COLOR_CLEAR } else { COLOR_FILL };
        if is_sel {
            api.fill_rect(1, y, 121, 10, COLOR_FILL);
            api.clear_corners(1, y, 121, 10);
        }

        let ico: usize = match idx {
            FILTER_ALL => 0,
            FILTER_FAVS => 1,
            _ => 2,
        };
        api.draw_bitmap_color(4, y + 1, 8, 8, &Z_ICONS[ico], fg);

        let count: u16 = match idx {
            FILTER_ALL => st.ch_total,
            FILTER_FAVS => st.fav_count,
            _ => st.zone_counts[(idx - FILTER_ZONE_BASE) as usize],
        };

        if idx == FILTER_ALL {
            api.draw_text(15, y + 7, b"All Channels", FONT_TOMTHUMB, fg, ALIGN_LEFT);
        } else if idx == FILTER_FAVS {
            api.draw_text(15, y + 7, b"Favorites", FONT_TOMTHUMB, fg, ALIGN_LEFT);
        } else {
            let zi = (idx - FILTER_ZONE_BASE) as usize;
            let nl = name_len(&st.zone_names[zi]);
            if nl > 0 {
                api.draw_text(15, y + 7, &st.zone_names[zi][..nl], FONT_TOMTHUMB, fg, ALIGN_LEFT);
            } else {
                let (d1, d0) = div_rem_10(idx - FILTER_ZONE_BASE + 1);
                let zb = [b'Z', b'o', b'n', b'e', b' ', if d1 > 0 { b'0' + d1 } else { b' ' }, b'0' + d0];
                api.draw_text(15, y + 7, &zb, FONT_TOMTHUMB, fg, ALIGN_LEFT);
            }
        }

        let mut cbuf = [b' '; 4];
        d3(count, &mut cbuf[0..3], false);
        cbuf[3] = if is_act { b'*' } else { b' ' };
        api.draw_text(119, y + 7, &cbuf, FONT_TOMTHUMB, fg, ALIGN_RIGHT);
        row += 1;
    }

    api.draw_dotted_h(0, 127, 53, 2, COLOR_FILL);
    kb(api, 2, key::KEY5, b"+Zone");
    kb(api, 46, key::KEY7, b"Ren");
    kb(api, 88, key::STAR, b"Bands");
    api.draw_scrollbar(125, 19, 32, st.zone_top as u16, total as u16, 3);
    queue_blk(st, PAGE_LIST_HUD, CMD_SUB_ACTION, 1);
}

#[inline(never)]
fn on_key(api: &KrxApiTable, st: &mut ChState, packed: u8) -> u32 {
    let k = packed & 0x3F;
    if ((packed >> 6) as u32) != key::STATE_PRESSED { return u32::from(k != key::EXIT); }
    let total = FILTER_ZONE_BASE + st.zone_count;
    match k {
        key::UP | key::KEY2 => st.zone_sel = if st.zone_sel == 0 { total - 1 } else { st.zone_sel - 1 },
        key::DOWN | key::KEY8 => st.zone_sel = if st.zone_sel + 1 >= total { 0 } else { st.zone_sel + 1 },
        key::KEY5 | key::HASH => {
            api.prompt_text(MODAL_ADD_ZONE, b"New Zone", b"", 12);
        }
        key::KEY7 if st.zone_sel >= FILTER_ZONE_BASE => {
            let zi = (st.zone_sel - FILTER_ZONE_BASE) as usize;
            let nl = name_len(&st.zone_names[zi]);
            api.prompt_text(MODAL_RENAME_ZONE, b"Rename Zone", &st.zone_names[zi][..nl], 12);
        }
        key::STAR => {
            st.view = VIEW_BANDS;
            api.set_status_title(b"Band Presets");
        }
        key::MENU => {
            st.filter = st.zone_sel;
            st.sel = 0;
            st.top = 0;
            st.view = VIEW_LIST;
            queue_blk(st, PAGE_IO, CMD_IO_SCAN, 0);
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
    else if st.zone_sel >= st.zone_top + 3 { st.zone_top = st.zone_sel - 2; }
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
