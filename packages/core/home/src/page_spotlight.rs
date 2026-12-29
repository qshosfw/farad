//! Block 3: Farad Focus Carousel View (`view_mode == VIEW_CARDS`).
//!
//! Balanced 3-slot monochrome carousel:
//! - Peeking previous & next 16x16 neighbor icons flanking the center hero so spatial context
//!   is immediately obvious without boxed clutter.
//! - Centered 36x30 rounded hero squircle with 1 px knockout halo, crisp 16x16 icon,
//!   breathing bob, and corner notification/status badge pill.
//! - Full-weight MuMatrix app title and Farad pagination pill strip.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, KrxApiTable, icon, krx_entry, prop,
};
use shared::*;

fn block_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &*(param as *const State) };
    let total = total_len(st);
    if total == 0 {
        return 0;
    }
    let torch_on = api.prop_get(prop::FLASHLIGHT) != 0;
    let slide_x = st.page_slide_q4 >> 4;
    let anim = effective_anim(st);
    let bob = i16::from(
        anim != 0 && st.cfg.icon_bob != 0 && st.pressed == 0 && ((st.tick >> 3) & 1) == 1,
    );

    // 1. Peeking neighbor icons (clean 16x16 silhouettes flanking the hero)
    if total > 1 {
        let prev_idx = if st.sel == 0 { total - 1 } else { st.sel - 1 };
        let next_idx = if st.sel + 1 >= total { 0 } else { st.sel + 1 };
        let px = 16 + slide_x;
        if px > 6 && px < 110 {
            api.draw_bitmap_color(px, 19, 16, 16, item_icon_16(st, prev_idx), COLOR_FILL);
            let pb = item_badge(st, prev_idx, torch_on);
            if pb != 0 {
                draw_corner_badge(api, px + 17, 17, pb, false, st.tick, true);
            }
        }
        if total > 2 || next_idx != prev_idx {
            let nx = 96 + slide_x;
            if nx > 6 && nx < 112 {
                api.draw_bitmap_color(nx, 19, 16, 16, item_icon_16(st, next_idx), COLOR_FILL);
                let nb = item_badge(st, next_idx, torch_on);
                if nb != 0 {
                    draw_corner_badge(api, nx + 17, 17, nb, false, st.tick, true);
                }
            }
        }
        // Subtle flanking chevrons at outer edges
        api.draw_icon(2, 23, icon::ARROW_LEFT, COLOR_FILL);
        api.draw_icon(118, 23, icon::ARROW_RIGHT, COLOR_FILL);
    }

    // 2. Centered 36x30 rounded hero squircle with 1px knockout halo
    let sx = 46 + slide_x;
    let sy = 11i16;
    api.fill_rect(sx - 1, sy - 1, 38, 32, COLOR_CLEAR);
    if st.pressed != 0 {
        api.draw_rect(sx, sy, 36, 30, COLOR_FILL);
    } else {
        api.fill_rect(sx, sy, 36, 30, COLOR_FILL);
    }
    api.clear_corners(sx, sy, 36, 30);

    let icon_col = if st.pressed != 0 {
        COLOR_FILL
    } else {
        COLOR_CLEAR
    };
    api.draw_bitmap_color(
        sx + 10,
        sy + 7 - bob,
        16,
        16,
        item_icon_16(st, st.sel),
        icon_col,
    );

    // 3. Corner notification badge or live status pill perched on hero squircle
    let is_torch = st.sel == st.total_apps;
    let badge = item_badge(st, st.sel, torch_on);
    if badge != 0 {
        if st.cfg.live_badges != 0 && ((is_torch && torch_on) || (is_radio_item(st, st.sel) && st.rf_active != 0)) && badge >= BADGE_DOT_PULSE {
            let tag: &[u8] = if is_torch { b"ON" } else { b"RX" };
            api.draw_tag_badge(sx + 30, sy - 1, tag, true);
        } else {
            draw_corner_badge(api, sx + 37, sy - 1, badge, false, st.tick, false);
        }
    }

    // 4. Crisp centered full-weight app title
    api.draw_text(
        64 + slide_x,
        51,
        item_title(st, st.sel),
        FONT_MUMATRIX,
        COLOR_FILL,
        ALIGN_CENTER,
    );

    // 5. Pagination pill strip
    if total > 1 {
        let vis = total.min(9);
        let first = st.sel.saturating_sub(4).min(total - vis);
        let mut dx = 64i16 - (((vis as i16 - 1) * 5 + 10) >> 1);
        let mut i = 0u16;
        while i < vis {
            let w: u8 = if first + i == st.sel { 10 } else { 2 };
            api.fill_rect(dx, 60, w, 2, COLOR_FILL);
            dx += (w as i16) + 3;
            i += 1;
        }
    }
    0
}

krx_entry!(block_entry);
