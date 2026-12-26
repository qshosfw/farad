//! Block 4: VFO-Style Clean Slide-In Quick Controls Drawer (`x=46..126`) + `home.quick` Hooks.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, icon, krx_entry,
    nth_packed_slice, prop,
};
use shared::*;

const ROW_LABELS: &[u8] =
    b"Torch\0Bright\0Layout\0Key Beep\0Invert\0Settings\0Lock Keys\0";

fn handle_action(api: &KrxApiTable, st: &mut State, dir: u32) -> u32 {
    let dec = dir == 2;
    match st.drawer_sel {
        0 => {
            let _ = api.prop_set(prop::FLASHLIGHT, 2);
        }
        1 => {
            let cur = api.prop_get(prop::BACKLIGHT_MAX).clamp(1, 10);
            let next = if dec {
                if cur <= 1 { 10 } else { cur - 1 }
            } else if cur >= 10 {
                1
            } else {
                cur + 1
            };
            let _ = api.pref_set(prop::BACKLIGHT_MAX, next);
        }
        2 => {
            st.active_view = if dec {
                if st.active_view == 0 {
                    VIEW_CARDS
                } else {
                    st.active_view - 1
                }
            } else if st.active_view >= VIEW_CARDS {
                VIEW_GRID
            } else {
                st.active_view + 1
            };
            st.cfg.view_mode = st.active_view;
            let _ = api.pref_set(prop::LAUNCHER_STYLE, st.active_view);
        }
        3 => {
            let cur = api.prop_get(prop::KEY_BEEP);
            let _ = api.pref_set(prop::KEY_BEEP, u8::from(cur == 0));
        }
        4 => {
            let cur = api.prop_get(prop::INVERT_PIXELS);
            let _ = api.pref_set(prop::INVERT_PIXELS, u8::from(cur == 0));
        }
        5 => return 2, // Open full-screen Home Settings
        6 => {
            st.drawer_open = 0;
            let _ = api.prop_set(prop::KEY_LOCKED, 1);
        }
        idx => {
            let hi = (idx - BASE_DRAWER_ITEMS) as usize;
            if hi < (st.quick_hook_cnt as usize) {
                st.drawer_open = 0;
                let _ = st.quick_hooks[hi].invoke(api);
            }
        }
    }
    0
}

fn render_drawer(api: &KrxApiTable, st: &State) {
    let sx = (st.drawer_y_q4 >> 4).clamp(46, 128);
    if sx >= 126 {
        return;
    }
    let sw = (126 - sx) as u8;
    api.fill_rect(sx, 9, sw, 55, COLOR_CLEAR);
    api.draw_rect(sx, 9, sw, 55, COLOR_FILL);
    api.clear_corners(sx, 9, sw, 55);

    let torch_on = api.prop_get(prop::FLASHLIGHT) != 0;
    let bl_lvl = api.prop_get(prop::BACKLIGHT_MAX).clamp(1, 10);
    let beep_on = api.prop_get(prop::KEY_BEEP) != 0;
    let inv_on = api.prop_get(prop::INVERT_PIXELS) != 0;
    let total = BASE_DRAWER_ITEMS + st.quick_hook_cnt;
    let scroll_y = st.drawer_pill_q4;

    let mut idx = 0u8;
    while idx < total {
        let ry = 11 + (idx as i16) * 10 - scroll_y;
        if ry >= 10 && ry <= 54 {
            let sel = idx == st.drawer_sel;
            if sel {
                api.fill_rect(sx + 3, ry, sw.saturating_sub(9), 9, COLOR_FILL);
                api.clear_corners(sx + 3, ry, sw.saturating_sub(9), 9);
            }
            let col = if sel { COLOR_CLEAR } else { COLOR_FILL };
            let lbl: &[u8] = if idx < BASE_DRAWER_ITEMS {
                nth_packed_slice(ROW_LABELS, idx)
            } else {
                cstr(&st.quick_hooks[(idx - BASE_DRAWER_ITEMS) as usize].label)
            };
            api.draw_text(sx + 6, ry + 6, lbl, FONT_TOMTHUMB, col, ALIGN_LEFT);

            let mut vbuf = [0u8; 4];
            let val: &[u8] = match idx {
                0 => if torch_on { b"ON" } else { b"Off" },
                1 => {
                    if bl_lvl >= 10 {
                        b"10"
                    } else {
                        vbuf[0] = b'0' + bl_lvl;
                        &vbuf[..1]
                    }
                }
                2 => nth_packed_slice(b"Grid\0List\0Card\0", st.active_view.min(2)),
                3 => if beep_on { b"ON" } else { b"Off" },
                4 => if inv_on { b"ON" } else { b"Off" },
                _ => b"",
            };
            if val.is_empty() {
                api.draw_icon(112, ry + 1, icon::ARROW_RIGHT, col);
            } else {
                api.draw_text(117, ry + 6, val, FONT_TOMTHUMB, col, ALIGN_RIGHT);
            }
        }
        idx += 1;
    }

    api.draw_scrollbar(122, 11, 49, st.drawer_top as u16, total as u16, 5);
}

fn block_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    if (cmd & 0xFF) == CMD_DRAWER_ACT {
        let st = unsafe { &mut *(param as *mut State) };
        handle_action(api, st, cmd >> 8)
    } else {
        let st = unsafe { &*(param as *const State) };
        render_drawer(api, st);
        0
    }
}

krx_entry!(block_entry);
