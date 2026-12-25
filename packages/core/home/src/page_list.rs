//! Block 2: Animated Kinetic List View renderer (`view_mode == VIEW_LIST`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{COLOR_CLEAR, COLOR_FILL, COLOR_INVERT, KrxApiTable, icon, krx_entry, prop};
use shared::*;

fn block_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if (cmd & 0xFF) == 0x23 {
        let st = unsafe { &mut *(param as *mut State) };
        let (tx, ty, tw) = if st.active_view == VIEW_LIST {
            let row = st.sel.saturating_sub(st.top).min(3) as i16;
            (2 << 4, (9 + row * 13) << 4, 122 << 4)
        } else {
            let (gx, gy, gw) = grid_tile_rect(st, st.sel);
            (gx << 4, gy << 4, gw << 4)
        };
        st.sel_x_q4 = tx;
        st.sel_y_q4 = ty;
        st.sel_w_q4 = tw;
        st.list_target_y = (st.top as i16) * 13;
        st.list_scroll_y = st.list_target_y;
        st.page_slide_q4 = 0;
        st.drawer_y_q4 = if st.drawer_open != 0 { DRAWER_OPEN_Y } else { DRAWER_HIDDEN_Y };
        st.drawer_pill_q4 = ((st.drawer_sel.saturating_sub(st.drawer_top) as i16) * 10) << 4;
        return 0;
    }
    let st = unsafe { &*(param as *const State) };
    let total = total_len(st);
    if total == 0 {
        return 0;
    }
    let torch_on = api.prop_get(prop::FLASHLIGHT) != 0;
    let scroll_y = st.list_scroll_y;
    let first_vis = (scroll_y / 13).max(0) as u16;
    let start = first_vis.saturating_sub(1);
    let end = (first_vis + 5).min(total);

    let mut i = start;
    while i < end {
        let y = 9 + (i as i16) * 13 - scroll_y;
        if y > -12 && y < 64 {
            let is_sel = i == st.sel;
            let title = item_title(st, i);
            let val: &[u8] = if i + 1 == total && torch_on {
                b"ON"
            } else if i == 0 && st.rf_active != 0 {
                b"RX"
            } else {
                b""
            };
            let mut custom_i8: Option<&[u8; 8]> = None;
            let ic = if i == 0 {
                icon::APP_RADIO
            } else if i == 1 {
                icon::APP_SETTINGS
            } else if i + 1 == total {
                icon::APP_TORCH
            } else {
                let app_i = i - 2;
                if app_i >= st.win_start
                    && ((app_i - st.win_start) as usize) < (st.win_len as usize)
                {
                    let it = &st.items[(app_i - st.win_start) as usize];
                    if it.has_i8 != 0 {
                        custom_i8 = Some(&it.icon_8);
                        // Pass a Tier-0 ROM icon ID so `draw_menu_item` always reserves the 11px icon
                        // column (`tx = 16`) before we paint the custom 8x8 bitmap at `x = 5`.
                        icon::APPS
                    } else if it.icon_id != 0 {
                        it.icon_id
                    } else {
                        icon::APPS
                    }
                } else {
                    icon::APPS
                }
            };
            let mut flags = if is_sel { 0x03u8 } else { 0u8 };
            if is_sel && st.pressed != 0 {
                flags |= 0x04;
            }
            api.draw_menu_item(y, title, val, ic, flags);
            if let Some(bmp) = custom_i8
                && y >= 7
                && y + 10 <= 64
            {
                let filled = is_sel && st.pressed == 0;
                api.fill_rect(
                    5,
                    y + 2,
                    8,
                    8,
                    if filled { COLOR_FILL } else { COLOR_CLEAR },
                );
                api.draw_bitmap_color(
                    5,
                    y + 2,
                    8,
                    8,
                    bmp,
                    if filled { COLOR_INVERT } else { COLOR_FILL },
                );
            }
        }
        i += 1;
    }

    // Keep top 8px status bar clean when rows scroll smoothly under it.
    api.fill_rect(0, 0, 128, 8, COLOR_CLEAR);

    if total > 4 {
        api.draw_scrollbar(126, 9, 52, st.top, total, 4);
    }

    if st.intro_prog < 12 {
        let cover = 16u8.saturating_sub(st.intro_prog);
        api.fill_rect_dither(0, 8, 128, 56, cover << 4);
    }
    0
}

krx_entry!(block_entry);
