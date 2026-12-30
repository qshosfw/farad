//! P1 Block 3 (`page_list.rs`): Clean Full-Viewport 4-Row Package List with Real 8x8 Icons.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, icon, krx_entry, nth_packed_slice,
};
use shared::*;

fn cap_path<'a>(st: &State, buf: &'a mut [u8; 32]) -> &'a [u8] {
    let mut p = copy_bytes(buf, 0, b"/pref/app/");
    let fnm = cstr(&st.detail.file);
    p = copy_bytes(buf, p, subslice(fnm, 0, fnm.len().min(16)));
    p = copy_bytes(buf, p, b".cap");
    subslice(buf, 0, p)
}

fn page_entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    if op == 1 || op == 2 {
        let st = unsafe { &mut *(param as *mut State) };
        if st.btn < 2 {
            return 0;
        }
        let ci = ((st.btn - 2) as usize).min(CAP_COUNT - 1);
        let bit = unsafe { *CAP_BITS.get_unchecked(ci) };
        let mask = 1u32 << bit;
        if op == 1 {
            let will_grant = (st.detail.caps & mask) == 0;
            api.show_confirm(
                2,
                if will_grant {
                    b"Grant Permission?"
                } else {
                    b"Revoke Permission?"
                },
                if will_grant {
                    b"Allow this package to use\nthis hardware capability?"
                } else {
                    b"Block this package from\nusing this capability?"
                },
                if will_grant { b"Grant" } else { b"Revoke" },
                b"Cancel",
                0,
            );
        } else {
            st.detail.caps ^= mask;
            let granted = (st.detail.caps & mask) != 0;
            let mut pbuf = [0u8; 32];
            let _ = api.write_file(cap_path(st, &mut pbuf), &st.detail.caps.to_le_bytes());
            api.show_toast(
                if granted {
                    b"Permission granted"
                } else {
                    b"Permission revoked"
                },
                900,
            );
        }
        return 0;
    }
    let st = unsafe { &*(param as *const State) };
    let n = (st.dir_total as usize).min(CACHE_CAP);
    let show_sep = st.filter == 0;
    let mut y_acc = 0i16;
    let mut prev_grp = 0xFFu8;
    let mut vis_idx = 0u16;
    let mut i = 0usize;
    while i < n {
        let it = unsafe { st.items.get_unchecked(i) };
        if matches_filter(it.exec_type, st.filter) {
            if show_sep {
                let g = pkg_group(it.exec_type);
                if g != prev_grp {
                    let sy = LIST_TOP_Y + y_acc - st.cur_y;
                    if sy > -SEP_STEP_Y && sy < 64 {
                        api.draw_text(
                            4,
                            sy + 6,
                            nth_packed_slice(b"APPS\0MODULES\0DRIVERS\0DAEMONS\0", g),
                            FONT_TOMTHUMB,
                            COLOR_FILL,
                            0,
                        );
                        api.draw_line(4, sy + 8, 121, sy + 8, COLOR_FILL);
                    }
                    y_acc += SEP_STEP_Y;
                    prev_grp = g;
                }
            }
            let y = LIST_TOP_Y + y_acc - st.cur_y;
            if y > -ROW_STEP_Y && y < 64 {
                let mut sz = [0u8; 10];
                let sp = push_size_short(&mut sz, 0, it.size);
                let lbl = cstr(&it.name);
                let is_sel = vis_idx == st.sel;
                let has8 = it.icon_id == 0xFE;
                let ic = if has8 {
                    0xFE
                } else if it.icon_id != 0 {
                    it.icon_id
                } else if it.exec_type >= 2 {
                    icon::GEAR
                } else {
                    icon::APPS
                };
                api.draw_menu_item(y, lbl, subslice(&sz, 0, sp), ic, u8::from(is_sel));
                if has8 && y >= 7 && y + 10 <= 64 {
                    api.draw_bitmap_color(
                        5,
                        y + 2,
                        8,
                        8,
                        &it.icon_8,
                        if is_sel { COLOR_CLEAR } else { COLOR_FILL },
                    );
                }
            }
            y_acc += ROW_STEP_Y;
            vis_idx += 1;
        }
        i += 1;
    }
    if vis_idx == 0 {
        let msg: &[u8] = if st.scan_done == 0 { b"Scanning /apps..." } else { b"No packages" };
        api.draw_text(64, 36, msg, FONT_TOMTHUMB, COLOR_FILL, 1);
        return 0;
    }
    api.fill_rect(0, 0, 128, 9, COLOR_CLEAR);
    api.fill_rect(0, 62, 128, 2, COLOR_CLEAR);
    let view_h = (WINDOW_ROWS as i16) * ROW_STEP_Y;
    if y_acc > view_h {
        api.draw_scrollbar(125, 10, 52, st.cur_y.max(0) as u16, y_acc as u16, view_h as u16);
    }
    0
}

krx_entry!(page_entry);
