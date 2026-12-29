//! P1 v2 Block 13 (`PAGE_ZONES`): Native Farad Settings-Exact 4-Row `13 px` Zone Manager.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    COLOR_CLEAR, COLOR_FILL, COLOR_INVERT, HANDOFF_VFO, KrxApiTable, div_rem_10, icon, key,
    krx_entry,
};
use shared::*;

const ROW_SELECTED: u8 = 1 << 0;
const ROW_CHEVRON: u8 = 1 << 1;

#[inline(never)]
fn render_zones(api: &KrxApiTable, st: &mut ChState) {
    let total = 2u8 + st.zone_count;
    let mut idx = 0u8;
    while idx < total {
        let y = 10 + (idx as i16) * 13 - st.cur_y;
        if y >= -2 && y < 64 {
            let is_sel = idx == st.zone_sel;
            let target_f = if idx < 2 { idx } else { FILTER_ZONE_BASE + (idx - 2) };
            let is_act = target_f == st.filter;
            let flags = if is_sel { ROW_SELECTED | ROW_CHEVRON } else { ROW_CHEVRON };
            let ico = match idx { 0 => icon::CH, 1 => icon::CH, _ => icon::FOLDER };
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
            api.draw_menu_item(y, lbl, &cbuf[s..s + vlen], ico, flags);
            if y >= 7 && y + 10 <= 64 {
                if idx == 1 {
                    api.fill_rect(5, y + 2, 8, 8, if is_sel { COLOR_FILL } else { COLOR_CLEAR });
                    api.draw_bitmap_color(5, y + 2, 8, 8, &CUSTOM_ICONS[5], if is_sel { COLOR_INVERT } else { COLOR_FILL });
                } else if idx >= 2 {
                    let mut zb = [0u8; 1];
                    if api.read_file_at(ZONE_PATH, 16u32 + (((idx - 2) as u32) << 5) + 12, &mut zb) == 1 && zb[0] != 0 {
                        let mut bits = [0u8; 8];
                        let bmp: Option<&[u8; 8]> = if (zb[0] & 0x80) != 0 {
                            if api.read_file_at(KIT_PACK_PATH, 16u32 + (((zb[0] & 0x7F) as u32) << 3), &mut bits) == 8 {
                                Some(&bits)
                            } else {
                                None
                            }
                        } else {
                            Some(&CUSTOM_ICONS[(zb[0] as usize) & 15])
                        };
                        if let Some(b) = bmp {
                            api.fill_rect(5, y + 2, 8, 8, if is_sel { COLOR_FILL } else { COLOR_CLEAR });
                            api.draw_bitmap_color(5, y + 2, 8, 8, b, if is_sel { COLOR_INVERT } else { COLOR_FILL });
                        }
                    }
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
    let total = 2u8 + st.zone_count;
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
            key::KEY5 | key::HASH | key::F => queue_blk(st, PAGE_TEXT_IPC, CMD_SUB_ACTION, MODAL_ADD_ZONE),
            key::KEY7 if st.zone_sel >= 2 => queue_blk(st, PAGE_TEXT_IPC, CMD_SUB_ACTION, MODAL_RENAME_ZONE),
            key::STAR if st.zone_sel != 1 => {
                let z = if st.zone_sel == 0 { 0 } else { st.zone_sel - 1 };
                let _ = api.ipc_handoff_put(HANDOFF_VFO, &[0x5A, z]);
                let _ = api.launch_pkg(VFO_PKG);
            }
            key::MENU => {
                st.filter = if st.zone_sel < 2 { st.zone_sel } else { FILTER_ZONE_BASE + (st.zone_sel - 2) };
                st.sel = 0; st.top = 0; st.cur_y = 0; st.target_y = 0;
                st.search_len = 0;
                st.slide_q4 = 12;
                st.view = VIEW_LIST;
                queue_blk(st, PAGE_IO, CMD_IO_SCAN, 0);
                queue_blk(st, PAGE_LIST_HUD, CMD_KEY, 0);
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
