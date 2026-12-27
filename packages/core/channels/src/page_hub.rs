//! P1 v2 Block 4 (`PAGE_HUB`): Calm, Spacious Root Hub for Channels, Favorites, Zones,
//! Band Presets, Scan Hits, New Channel Wizard & Live Search.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, icon, key, krx_entry, nth_packed_slice};
use shared::*;

const ROW_SELECTED: u8 = 1 << 0;
const ROW_CHEVRON: u8 = 1 << 1;

const HUB_COUNT: u8 = 7;
const HUB_LABELS: &[u8] =
    b"All Channels\0Favorites\0Zones\0Band Presets\0Scan Hits\0New Channel\0Search\0";
const HUB_ICONS: [u8; 7] = [
    icon::CH, icon::STAR, icon::APPS, icon::VFO, icon::SCAN, icon::EDIT, icon::SEARCH,
];

#[inline(never)]
fn render_hub(api: &KrxApiTable, st: &ChState) {
    api.clear();
    let mut row = 0u8;
    while row < 4 {
        let idx = st.hub_top + row;
        if idx >= HUB_COUNT { break; }
        let y = 10 + (row as i16) * 13;
        let is_sel = idx == st.hub_sel;
        let flags = ROW_CHEVRON | if is_sel { ROW_SELECTED } else { 0 };
        let mut cbuf = [b' '; 3];
        let val: &[u8] = match idx {
            0 => { d3(st.ch_total, &mut cbuf, false); &cbuf }
            1 => { d3(st.fav_count, &mut cbuf, false); &cbuf }
            2 => { d3(st.zone_count as u16, &mut cbuf, false); &cbuf }
            3 => b"Band",
            4 => b"Log",
            5 => b"New",
            _ => b"Find",
        };
        let ico = unsafe { *HUB_ICONS.get_unchecked(idx as usize) };
        api.draw_menu_item(y, nth_packed_slice(HUB_LABELS, idx), val, ico, flags);
        row += 1;
    }
    api.draw_scrollbar(125, 10, 52, st.hub_top as u16, HUB_COUNT as u16, 4);
    api.commit();
}

#[inline(never)]
fn on_key(api: &KrxApiTable, st: &mut ChState, packed: u8) -> u32 {
    let k = packed & 0x3F;
    if ((packed >> 6) as u32) != key::STATE_PRESSED { return 1; }
    match k {
        key::UP | key::KEY2 => st.hub_sel = if st.hub_sel == 0 { HUB_COUNT - 1 } else { st.hub_sel - 1 },
        key::DOWN | key::KEY8 => st.hub_sel = if st.hub_sel + 1 >= HUB_COUNT { 0 } else { st.hub_sel + 1 },
        key::MENU => {
            st.slide_q4 = 24 << 4;
            match st.hub_sel {
                0 => {
                    st.filter = FILTER_ALL; st.search_len = 0; st.sel = 0; st.top = 0;
                    st.view = VIEW_LIST;
                    queue_blk(st, PAGE_IO, CMD_IO_SCAN, 0);
                    api.set_status_title(b"Channels");
                }
                1 => {
                    st.filter = FILTER_FAVS; st.search_len = 0; st.sel = 0; st.top = 0;
                    st.view = VIEW_LIST;
                    queue_blk(st, PAGE_IO, CMD_IO_SCAN, 0);
                    api.set_status_title(b"Favorites");
                }
                2 => {
                    st.view = VIEW_ZONES; st.zone_sel = st.filter;
                    api.set_status_title(b"Zones");
                }
                3 => {
                    st.view = VIEW_BANDS;
                    api.set_status_title(b"Band Presets");
                }
                4 => {
                    st.view = VIEW_HITS;
                    api.set_status_title(b"Scan Hits");
                }
                5 => {
                    st.view = VIEW_WIZARD; st.wiz_step = 0; st.wiz_sub = 0;
                    queue_blk(st, PAGE_WIZARD_CTRL, CMD_SUB_ACTION, 0);
                    api.set_status_title(b"New Channel");
                }
                _ => {
                    st.filter = FILTER_ALL; st.view = VIEW_LIST;
                    api.prompt_text(MODAL_SEARCH, b"Search Ch", &st.search_buf[..st.search_len as usize], 12);
                }
            }
        }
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
        CMD_RENDER => { render_hub(api, st); 1 }
        CMD_KEY => on_key(api, st, st.op_arg),
        _ => 0,
    }
}

krx_entry!(entry);
