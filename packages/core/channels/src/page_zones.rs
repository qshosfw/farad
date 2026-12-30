//! P1 v2 Block 13 (`PAGE_ZONES`): Clean Streamlined Farad Zone Manager (`13 px` rows).
//!
//! Lists user Zones with live channel counts + an explicit `New Zone` action row at the bottom.
//! - `MENU`: Open Zone channels (or create a new Zone on the `New Zone` row)
//! - `*`: Tune Zone directly in VFO
//! - `#` / `KEY7`: Rename selected Zone
//! - `EXIT`: Return to Memories Root
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    COLOR_CLEAR, COLOR_FILL, COLOR_INVERT, HANDOFF_VFO, KrxApiTable, div_rem_10, key, krx_entry,
};
use shared::*;

const ROW_SELECTED: u8 = 1 << 0;
const ROW_CHEVRON: u8 = 1 << 1;

const PLUS_GLYPH: [u8; 8] = [0x00, 0x18, 0x18, 0x7E, 0x7E, 0x18, 0x18, 0x00];
const FOLDER_GLYPH: [u8; 8] = [0x60, 0x9E, 0x81, 0xFF, 0x81, 0x81, 0x7E, 0x00];

fn render_zones(api: &KrxApiTable, st: &mut ChState) {
    let zcnt = st.zone_count;
    let total = zcnt + u8::from(zcnt < 16);
    if st.zone_sel >= total { st.zone_sel = total.saturating_sub(1); }
    let mut idx = 0u8;
    while idx < total {
        let y = 10 + (idx as i16) * 13 - st.cur_y;
        if y >= -2 && y < 64 {
            let is_sel = idx == st.zone_sel;
            let flags = if is_sel { ROW_SELECTED | ROW_CHEVRON } else { ROW_CHEVRON };
            if idx == zcnt {
                api.draw_menu_item(y, b"New Zone", b"", 0xFE, flags);
                if y >= 7 && y + 10 <= 64 {
                    api.draw_bitmap_color(
                        5,
                        y + 2,
                        8,
                        8,
                        &PLUS_GLYPH,
                        if is_sel { COLOR_INVERT } else { COLOR_FILL },
                    );
                }
            } else {
                let zi = idx as usize;
                let is_act = st.filter == FILTER_ZONE_BASE + idx;
                let count = st.zone_counts[zi];
                let mut cbuf = [b' '; 4];
                d3(count, &mut cbuf[0..3], false);
                let mut s = 0usize;
                while s < 2 && cbuf[s] == b' ' { s += 1; }
                let vlen = 3 - s;

                let mut ztmp = [b' '; 7];
                let nl = name_len(&st.zone_names[zi]);
                let lbl: &[u8] = if nl > 0 {
                    &st.zone_names[zi][..nl]
                } else {
                    let (d1, d0) = div_rem_10(idx + 1);
                    ztmp = [b'Z', b'o', b'n', b'e', b' ', if d1 > 0 { b'0' + d1 } else { b' ' }, b'0' + d0];
                    &ztmp
                };
                let mut zb = [0u8; 1];
                let has_custom = y >= 7
                    && y + 10 <= 64
                    && api.read_file_at(ZONE_PATH, 16u32 + ((idx as u32) << 5) + 12, &mut zb) == 1
                    && zb[0] != 0
                    && (zb[0] & 0x80) == 0;
                api.draw_menu_item(y, lbl, &cbuf[s..s + vlen], 0xFE, flags);
                if is_act && y >= 7 && y + 10 <= 64 {
                    // Clean 3x3 active-filter dot indicator next to the right-aligned count (no `*`)
                    api.fill_rect(96, y + 5, 3, 3, if is_sel { COLOR_INVERT } else { COLOR_FILL });
                }
                if y >= 7 && y + 10 <= 64 {
                    let glyph = if has_custom {
                        &CUSTOM_ICONS[(zb[0] as usize) & 15]
                    } else {
                        &FOLDER_GLYPH
                    };
                    api.draw_bitmap_color(
                        5,
                        y + 2,
                        8,
                        8,
                        glyph,
                        if is_sel { COLOR_INVERT } else { COLOR_FILL },
                    );
                }
            }
        }
        idx += 1;
    }

    api.fill_rect(0, 0, 128, 9, COLOR_CLEAR);
    if total > 4 {
        api.draw_scrollbar(126, 9, 53, st.cur_y.max(0) as u16, (total as u16) * 13, 52);
    }
}

#[inline(never)]
fn on_key(api: &KrxApiTable, st: &mut ChState, packed: u8) -> u32 {
    let k = packed & 0x3F;
    if ((packed >> 6) as u32) != key::STATE_PRESSED { return u32::from(k != key::EXIT); }
    let zcnt = st.zone_count;
    let total = (zcnt + u8::from(zcnt < 16)).max(1);
    let d = match k {
        key::KEY2 => -1,
        key::KEY8 => 1,
        _ => nav_step(api, k),
    };
    if d != 0 {
        let wrap = st.hold_dir == 0;
        st.zone_sel = if d < 0 {
            if st.zone_sel == 0 { if wrap { total - 1 } else { 0 } } else { st.zone_sel - 1 }
        } else if st.zone_sel + 1 >= total {
            if wrap { 0 } else { total - 1 }
        } else {
            st.zone_sel + 1
        };
    } else {
        match k {
            key::KEY5 | key::F => queue_blk(st, PAGE_TEXT_IPC, CMD_SUB_ACTION, MODAL_ADD_ZONE),
            key::KEY7 | key::HASH if st.zone_sel < zcnt => {
                queue_blk(st, PAGE_TEXT_IPC, CMD_SUB_ACTION, MODAL_RENAME_ZONE);
            }
            key::STAR if st.zone_sel < zcnt => {
                let _ = api.ipc_handoff_put(HANDOFF_VFO, &[0x5A, st.zone_sel + 1]);
                let _ = api.launch_pkg(VFO_PKG);
            }
            key::MENU => {
                if st.zone_sel >= zcnt {
                    queue_blk(st, PAGE_TEXT_IPC, CMD_SUB_ACTION, MODAL_ADD_ZONE);
                } else {
                    st.filter = FILTER_ZONE_BASE + st.zone_sel;
                    st.sel = 0; st.top = 0; st.cur_y = 0; st.target_y = 0;
                    st.search_len = 0;
                    st.slide_q4 = 12;
                    st.view = VIEW_LIST;
                    queue_blk(st, PAGE_IO, CMD_IO_SCAN, 0);
                    queue_blk(st, PAGE_LIST_HUD, CMD_KEY, 0);
                }
            }
            key::EXIT => {
                st.view = VIEW_HUB;
                st.cur_y = (st.hub_top as i16) * 13;
                st.target_y = st.cur_y;
                st.slide_q4 = -16;
                st.exit_swallow = 1;
                api.set_status_title(b"Memories");
            }
            _ => {}
        }
    }
    if st.zone_sel < st.zone_top { st.zone_top = st.zone_sel; }
    else if st.zone_sel >= st.zone_top + 4 { st.zone_top = st.zone_sel - 3; }
    st.target_y = (st.zone_top as i16) * 13;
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
