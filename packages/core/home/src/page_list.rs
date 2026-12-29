//! Block 2: Animated Kinetic List View renderer (`view_mode == VIEW_LIST`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{COLOR_CLEAR, COLOR_FILL, KrxApiTable, krx_entry, prop};
use shared::*;

fn block_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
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
            let badge = item_badge(st, i, torch_on);
            let mut bbuf = [0u8; 2];
            let val: &[u8] = if i == st.total_apps && torch_on {
                b"ON"
            } else if is_radio_item(st, i) && st.rf_active != 0 {
                b"RX"
            } else if badge > 0 && badge < BADGE_DOT_PULSE {
                let n = fmt_badge_num(badge, false, &mut bbuf);
                subslice(&bbuf, 0, n)
            } else {
                b""
            };
            let custom_i8: Option<&[u8; 8]> = if i == st.total_apps {
                Some(&ICON_8_TORCH)
            } else if let Some(it) = item_at(st, i) {
                if it.has_i8 != 0 {
                    Some(&it.icon_8)
                } else {
                    Some(&ICON_8_APPS)
                }
            } else {
                Some(&ICON_8_APPS)
            };
            // Always pass 0xFE placeholder so `draw_menu_item` reserves the 11px icon column
            // (`tx = 16`, 3px padding after the 8x8 glyph at `x = 5`) with zero `/sys/icons.icn` dependency.
            let mut flags = if is_sel { 0x03u8 } else { 0u8 };
            if is_sel && st.pressed != 0 {
                flags |= 0x04;
            }
            api.draw_menu_item(y, title, val, 0xFE, flags);
            if let Some(bmp) = custom_i8 {
                let filled = is_sel && st.pressed == 0;
                api.draw_bitmap_color(
                    5,
                    y + 2,
                    8,
                    8,
                    bmp,
                    if filled { COLOR_CLEAR } else { COLOR_FILL },
                );
                if badge >= BADGE_DOT_PULSE && val.is_empty() {
                    let rx = if is_sel { 110 } else { 118 };
                    draw_corner_badge(api, rx, y + 4, badge, filled, st.tick, false);
                }
            }
        }
        i += 1;
    }

    // Keep top 8px status bar clean when rows scroll smoothly under it.
    api.fill_rect(0, 0, 128, 8, COLOR_CLEAR);

    if total > 4 {
        api.draw_scrollbar(126, 9, 52, st.top, total, 4);
    }

    0
}

krx_entry!(block_entry);
